use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
};

use ccusage_adapter_common::{
    collect_files_with_extension, source::LoadContext, units::read_typed_units,
};

use crate::{LoadedEntry, Result};

use super::{
    parser::{self, ParentSession},
    paths,
};

pub(crate) fn load_entries_with_context(cx: &LoadContext<'_>) -> Result<Vec<LoadedEntry>> {
    load_entries_for_context(
        cx,
        &paths::paths(cx.options.pi_path, cx.options.pi_agent_dir)?,
        "pi",
    )
}

pub(crate) fn load_named_store_entries(
    cx: &LoadContext<'_>,
    store_paths: &[PathBuf],
    store_name: &str,
) -> Result<Vec<LoadedEntry>> {
    load_entries_for_context(cx, store_paths, store_name)
}

fn load_entries_for_context(
    cx: &LoadContext<'_>,
    paths: &[PathBuf],
    store_name: &str,
) -> Result<Vec<LoadedEntry>> {
    let pricing = cx.pricing.table(cx.shared.mode);
    let shared = cx.shared;
    let stale = cx.stale_files();
    let mut discovered_files = Vec::new();
    let mut loaded_files = Vec::new();
    for path in paths {
        let mut files = Vec::new();
        collect_files_with_extension(path, "jsonl", &mut files, cx.diagnostics);
        // NOTE(2026-09-15, #1714): pi-subagents writes debug transcripts under `subagent-artifacts/` that copy calls without their session header or entry IDs. Skip that directory and retain the primary `run-*/` child sessions.
        files.retain(|file| !is_subagent_artifact_transcript(file));
        let loaded = read_typed_units(&files, shared.single_thread, cx.diagnostics, |file| {
            // NOTE(2026-11-23, #2531): A stale session's header keeps its forks' lineage valid, so a live grandchild still suppresses what it replays from its live parent. Only the header is read, and the records a child replays from that session predate the window.
            if stale(file) {
                return parser::read_session_header(file, cx.diagnostics);
            }
            parser::read_session_file_data_for_store_with_diagnostics(
                file,
                path,
                cx.window.timezone(),
                shared.mode,
                pricing,
                store_name,
                cx.diagnostics,
            )
        });
        discovered_files.extend(files);
        loaded_files.extend(loaded);
    }

    let replay_plan = PiReplayPlan::new(&discovered_files, &loaded_files);
    let records = loaded_files
        .into_iter()
        .enumerate()
        .flat_map(|(index, data)| {
            data.into_iter()
                .flat_map(|data| data.entries)
                .skip(replay_plan.skip_prefix(index))
                .map(move |entry| (index, parser::entry_id(&entry), entry))
        })
        .collect::<Vec<_>>();
    // NOTE(2026-12-17, omp 19.4.1, #2728): omp assigns entry IDs when it migrates a version 1 session, so an older file of the same session can hold the same call without one. A call without an ID is taken for a copy only when another file holds an identified call with the same usage whose ID its own file lacks, so a distinct call beside an identified one stays counted.
    let mut identified_ids = HashMap::<&parser::PiUsageKey, HashMap<usize, HashSet<&str>>>::new();
    for (file, id, _) in &records {
        if let Some(entry_id) = id.source_entry_id.as_deref() {
            identified_ids
                .entry(&id.usage)
                .or_default()
                .entry(*file)
                .or_default()
                .insert(entry_id);
        }
    }
    let copied_elsewhere = records
        .iter()
        .map(|(file, id, _)| {
            id.source_entry_id.is_none()
                && identified_ids.get(&id.usage).is_some_and(|files| {
                    let own = files.get(file);
                    files.iter().any(|(other, ids)| {
                        other != file
                            && ids
                                .iter()
                                .any(|entry_id| !own.is_some_and(|own| own.contains(entry_id)))
                    })
                })
        })
        .collect::<Vec<_>>();
    let mut seen = HashSet::new();
    let mut entries = records
        .into_iter()
        .zip(copied_elsewhere)
        .filter_map(|((_, id, entry), copied_elsewhere)| {
            (!copied_elsewhere && seen.insert(id)).then_some(entry)
        })
        .collect::<Vec<_>>();
    entries.sort_by_cached_key(|entry| (entry.timestamp, parser::entry_id(entry)));
    Ok(entries.into_iter().map(|entry| entry.entry).collect())
}

struct ParentReplay {
    parent_index: usize,
    fork_timestamp: crate::TimestampMs,
}

struct PiReplayPlan {
    skip_by_file: HashMap<usize, usize>,
}

impl PiReplayPlan {
    fn new(files: &[PathBuf], loaded: &[Option<parser::PiSessionData>]) -> Self {
        let normalized_files = files
            .iter()
            .map(|file| normalize_path(file))
            .collect::<Vec<_>>();
        let mut files_by_path = HashMap::new();
        for (index, file) in normalized_files.iter().enumerate() {
            files_by_path.entry(file.clone()).or_insert(index);
        }
        // NOTE(2026-12-03, #2629): omp names a fork's parent by session ID rather than file path. Index headers by ID and keep only IDs that identify a single file.
        let mut files_by_session_id = HashMap::new();
        for (index, data) in loaded.iter().enumerate() {
            let Some(session_id) = data
                .as_ref()
                .and_then(|data| data.header.as_ref())
                .and_then(|header| header.session_id.as_deref())
            else {
                continue;
            };
            let file_index = files_by_path[&normalized_files[index]];
            files_by_session_id
                .entry(session_id)
                .and_modify(|parent_index| {
                    if *parent_index != Some(file_index) {
                        *parent_index = None;
                    }
                })
                .or_insert(Some(file_index));
        }

        let mut invalid_lineage = HashSet::new();
        for (index, data) in loaded.iter().enumerate() {
            let Some(header) = data.as_ref().and_then(|data| data.header.as_ref()) else {
                invalid_lineage.insert(index);
                continue;
            };
            if header.timestamp.is_none() || header.parent_session == ParentSession::Malformed {
                invalid_lineage.insert(index);
            }
        }

        let mut parent_by_child = HashMap::new();
        for (child_index, data) in loaded.iter().enumerate() {
            let Some(header) = data.as_ref().and_then(|data| data.header.as_ref()) else {
                continue;
            };
            let ParentSession::Path(parent_ref) = &header.parent_session else {
                continue;
            };
            let Some(fork_timestamp) = header.timestamp else {
                continue;
            };
            let Some(parent_index) =
                resolve_parent_index(parent_ref, &files[child_index], &files_by_path)
                    .or_else(|| resolve_session_id(parent_ref, &files_by_session_id))
            else {
                invalid_lineage.insert(child_index);
                continue;
            };
            if parent_index == child_index {
                invalid_lineage.insert(child_index);
                continue;
            }
            parent_by_child.insert(
                child_index,
                ParentReplay {
                    parent_index,
                    fork_timestamp,
                },
            );
        }

        let mut skip_by_file = HashMap::new();
        for (&child_index, replay) in &parent_by_child {
            if !has_valid_lineage(child_index, &parent_by_child, &invalid_lineage) {
                continue;
            }
            let Some(parent) = loaded
                .get(replay.parent_index)
                .and_then(|data| data.as_ref())
            else {
                continue;
            };
            let Some(child) = loaded.get(child_index).and_then(|data| data.as_ref()) else {
                continue;
            };
            let Some(matched) = parent.matching_replay_prefix(child, replay.fork_timestamp) else {
                continue;
            };
            if matched > 0 {
                skip_by_file.insert(child_index, matched);
            }
        }

        Self { skip_by_file }
    }

    fn skip_prefix(&self, file_index: usize) -> usize {
        self.skip_by_file.get(&file_index).copied().unwrap_or(0)
    }
}

fn has_valid_lineage(
    child_index: usize,
    parent_by_child: &HashMap<usize, ParentReplay>,
    invalid_lineage: &HashSet<usize>,
) -> bool {
    let mut visited = HashSet::new();
    let mut current = child_index;
    while let Some(replay) = parent_by_child.get(&current) {
        if invalid_lineage.contains(&current) {
            return false;
        }
        if !visited.insert(current) {
            return false;
        }
        current = replay.parent_index;
    }
    !invalid_lineage.contains(&current)
}

fn resolve_parent_index(
    parent_path: &Path,
    child_path: &Path,
    files_by_path: &HashMap<PathBuf, usize>,
) -> Option<usize> {
    let normalized_parent = normalize_path(parent_path);
    if let Some(parent_index) = files_by_path.get(&normalized_parent).copied() {
        return Some(parent_index);
    }
    if parent_path.is_relative()
        && let Some(parent) = child_path.parent()
    {
        return files_by_path
            .get(&normalize_path(&parent.join(parent_path)))
            .copied();
    }
    None
}

fn resolve_session_id(
    parent_ref: &Path,
    files_by_session_id: &HashMap<&str, Option<usize>>,
) -> Option<usize> {
    if parent_ref.is_absolute() || parent_ref.components().count() != 1 {
        return None;
    }
    files_by_session_id
        .get(parent_ref.to_str()?)
        .copied()
        .flatten()
}

fn is_subagent_artifact_transcript(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str().to_string_lossy() == "subagent-artifacts")
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = if path.is_absolute() {
        PathBuf::new()
    } else {
        std::env::current_dir().unwrap_or_default()
    };
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(part) => normalized.push(part),
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
        }
    }
    normalized
}

#[cfg(test)]
mod tests;
