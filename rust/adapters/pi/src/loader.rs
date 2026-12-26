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
    let mut header_only = HashMap::new();
    let read = |file: &Path, root: &Path| {
        parser::read_session_file_data_for_store_with_diagnostics(
            file,
            root,
            cx.window.timezone(),
            shared.mode,
            pricing,
            store_name,
            cx.diagnostics,
        )
    };
    for path in paths {
        let mut files = Vec::new();
        collect_files_with_extension(path, "jsonl", &mut files, cx.diagnostics);
        // NOTE(2026-09-15, #1714): pi-subagents writes debug transcripts under `subagent-artifacts/` that copy calls without their session header or entry IDs. Skip that directory and retain the primary `run-*/` child sessions.
        files.retain(|file| !is_subagent_artifact_transcript(file));
        let loaded = read_typed_units(&files, shared.single_thread, cx.diagnostics, |file| {
            // NOTE(2026-12-26, #2635): A stale session's header keeps the lineage of live descendants intact. Defer its records until a live artifact needs them to verify a copy.
            if stale(file) {
                return parser::read_session_header(file, cx.diagnostics).map(|data| (data, true));
            }
            read(file, path).map(|data| (data, false))
        });
        discovered_files.extend(files);
        for data in loaded {
            loaded_files.push(data.map(|(data, pruned)| {
                if pruned {
                    header_only.insert(loaded_files.len(), path);
                }
                data
            }));
        }
    }

    let replay_plan = PiReplayPlan::new(&discovered_files, &mut loaded_files, |index| {
        let root = header_only.remove(&index)?;
        let file = &discovered_files[index];
        read(file, root)
            .map_err(|error| error.record(file, cx.diagnostics))
            .ok()
    });
    let mut records = loaded_files
        .into_iter()
        .enumerate()
        .flat_map(|(file, data)| {
            data.into_iter()
                .flat_map(|data| data.entries)
                .skip(replay_plan.skip_prefix(file))
                .map(move |entry| JournalCall {
                    file,
                    entry,
                    keep: true,
                })
        })
        .collect::<Vec<_>>();
    records.sort_by(|left, right| {
        left.entry
            .timestamp
            .cmp(&right.entry.timestamp)
            .then_with(|| left.id().cmp(&right.id()))
    });
    for calls in records
        .chunk_by_mut(|a, b| a.entry.timestamp == b.entry.timestamp && a.id().usage == b.id().usage)
    {
        if calls.len() > 1 {
            select_distinct_calls(calls);
        }
    }
    Ok(records
        .into_iter()
        .filter(|call| call.keep)
        .map(|call| call.entry.entry)
        .collect())
}

struct JournalCall {
    file: usize,
    entry: parser::PiLoadedEntry,
    keep: bool,
}

impl JournalCall {
    fn id(&self) -> parser::PiEntryId<'_> {
        parser::entry_id(&self.entry)
    }
}

fn select_distinct_calls(calls: &mut [JournalCall]) {
    let first_id = calls.partition_point(|call| call.id().source_entry_id.is_none());
    let (anonymous, identified) = calls.split_at_mut(first_id);
    let mut ids_per_file = HashMap::<usize, usize>::new();
    let mut distinct_ids = 0;
    for copies in identified.chunk_by_mut(|a, b| a.id().source_entry_id == b.id().source_entry_id) {
        if !anonymous.is_empty() {
            distinct_ids += 1;
            // NOTE(2026-12-21): The stable sort preserves file order within an ID. This makes repeated copies from the same file adjacent.
            for file in copies.chunk_by(|a, b| a.file == b.file) {
                *ids_per_file.entry(file[0].file).or_default() += 1;
            }
        }
        for duplicate in &mut copies[1..] {
            duplicate.keep = false;
        }
    }
    // NOTE(2026-12-17, omp 19.4.1, #2728): Migration assigns IDs to older calls. An anonymous call is distinct only if its own file already contains every ID with the same usage.
    let mut kept = false;
    for call in anonymous {
        call.keep =
            !kept && ids_per_file.get(&call.file).copied().unwrap_or_default() == distinct_ids;
        kept |= call.keep;
    }
}

#[derive(Clone, Copy)]
struct ParentReplay {
    parent_index: usize,
    fork_timestamp: crate::TimestampMs,
}

struct PiReplayPlan {
    skip_by_file: HashMap<usize, usize>,
}

impl PiReplayPlan {
    fn new(
        files: &[PathBuf],
        loaded: &mut [Option<parser::PiSessionData>],
        mut read_pruned: impl FnMut(usize) -> Option<parser::PiSessionData>,
    ) -> Self {
        if !loaded.iter().flatten().any(|data| {
            data.header
                .as_ref()
                .is_some_and(|header| matches!(header.parent_session, ParentSession::Path(_)))
        }) {
            return Self {
                skip_by_file: HashMap::new(),
            };
        }
        let normalized_files = files
            .iter()
            .map(|file| normalize_path(file))
            .collect::<Vec<_>>();
        let mut files_by_path = HashMap::new();
        for (index, file) in normalized_files.iter().enumerate() {
            files_by_path.entry(file.clone()).or_insert(index);
        }
        let files_by_session_id = index_session_ids(loaded, files_by_path.values().copied());
        let mut ambiguous = Vec::new();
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
                // NOTE(2026-12-05, #2634): An unresolvable parent only costs this child its own replay suppression. Marking the child invalid would also stop its descendants from suppressing the copies they replay from it, which needs only the child's records.
                if parent_ref
                    .to_str()
                    .is_some_and(|id| files_by_session_id.get(id) == Some(&None))
                {
                    ambiguous.push((child_index, fork_timestamp, parent_ref.clone()));
                }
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

        let mut inferred = HashMap::<usize, PathBuf>::new();
        let (forks, artifacts) = loop {
            let valid =
                |index| lineage_conflict(index, &parent_by_child, &invalid_lineage).is_none();
            let forks = parent_by_child
                .iter()
                .filter_map(|(&child, &replay)| valid(child).then_some((child, replay)))
                .collect::<Vec<_>>();
            let artifacts =
                artifact_replays(&forks, &normalized_files, &files_by_path, loaded, valid);
            if artifacts.is_empty() && inferred.is_empty() {
                break (forks, artifacts);
            }
            let needed_ids =
                needed_parent_ids(&ambiguous, &parent_by_child, &normalized_files, loaded);
            let restored = load_pruned_replays(
                &artifacts,
                &parent_by_child,
                &needed_ids,
                loaded,
                &mut read_pruned,
            );
            if ambiguous.is_empty() && inferred.is_empty() {
                break (forks, artifacts);
            }
            // NOTE(2026-12-26, #2635): A copied directory repeats nested parent IDs. Only a verified full replay can stop a file from making its ID ambiguous. Resolving one owner can expose copies another level down.
            let copies = artifacts
                .iter()
                .filter_map(|&(copy, replay)| {
                    let child = loaded[copy].as_ref()?;
                    let parent = loaded[replay.parent_index].as_ref()?;
                    parent
                        .matching_replay_prefix(child, replay.fork_timestamp)?
                        .complete
                        .then_some(copy)
                })
                .collect::<HashSet<_>>();
            let originals = index_session_ids(
                loaded,
                files_by_path
                    .values()
                    .copied()
                    .filter(|i| !copies.contains(i)),
            );
            // NOTE(2026-12-26, #2635): A new fork can change which nested artifacts form a cycle. Withdraw an inference if its supporting copies no longer establish a unique parent.
            let previous = inferred.len();
            inferred.retain(|child, reference| {
                if resolve_session_id(reference, &originals)
                    == Some(parent_by_child[child].parent_index)
                {
                    return true;
                }
                parent_by_child.remove(child);
                false
            });
            if inferred.len() != previous {
                continue;
            }
            let before = ambiguous.len();
            ambiguous.retain(|&(child, fork_timestamp, ref reference)| {
                let Some(parent_index) = resolve_session_id(reference, &originals) else {
                    return true;
                };
                inferred.insert(child, reference.clone());
                parent_by_child.insert(
                    child,
                    ParentReplay {
                        parent_index,
                        fork_timestamp,
                    },
                );
                false
            });
            // NOTE(2026-12-26, #2635): Restoring an ancestor can expose another ambiguous parent after we collect the needed IDs. Recompute them before concluding that no more copies can be resolved.
            if !restored && ambiguous.len() == before {
                break (forks, artifacts);
            }
            // NOTE(2026-12-26, #2635): Several inferred links can close a cycle together. Remove its members as a group so independent descendants keep their verified parents regardless of file order.
            let circular = inferred
                .keys()
                .copied()
                .filter(|&child| {
                    lineage_conflict(child, &parent_by_child, &invalid_lineage) == Some(child)
                })
                .collect::<Vec<_>>();
            for child in circular {
                inferred.remove(&child);
                parent_by_child.remove(&child);
            }
        };

        let mut skip_by_file = HashMap::<usize, usize>::new();
        for (child_index, replay) in forks.into_iter().chain(artifacts) {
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
            if matched.reported > 0 {
                let skip = skip_by_file.entry(child_index).or_default();
                *skip = (*skip).max(matched.reported);
            }
        }

        Self { skip_by_file }
    }

    fn skip_prefix(&self, file_index: usize) -> usize {
        self.skip_by_file.get(&file_index).copied().unwrap_or(0)
    }
}

fn index_session_ids(
    loaded: &[Option<parser::PiSessionData>],
    files: impl Iterator<Item = usize>,
) -> HashMap<&str, Option<usize>> {
    let mut ids = HashMap::new();
    for index in files {
        if let Some(id) = loaded[index]
            .as_ref()
            .and_then(|data| data.header.as_ref())
            .and_then(|header| header.session_id.as_deref())
        {
            ids.entry(id)
                .and_modify(|candidate| *candidate = None)
                .or_insert(Some(index));
        }
    }
    ids
}

fn artifact_replays(
    forks: &[(usize, ParentReplay)],
    files: &[PathBuf],
    files_by_path: &HashMap<PathBuf, usize>,
    loaded: &[Option<parser::PiSessionData>],
    valid: impl Fn(usize) -> bool,
) -> Vec<(usize, ParentReplay)> {
    if forks.is_empty() {
        return Vec::new();
    }
    let mut artifacts = HashMap::<usize, Vec<ParentReplay>>::new();
    // NOTE(2026-12-26, omp 19.4.1, #2635): A fork copies its owner's whole artifact directory. A matching session ID alone does not establish that two projects share a transcript.
    let directories = forks
        .iter()
        .map(|&(child, fork)| (files[child].with_extension(""), fork))
        .collect::<HashMap<_, _>>();
    let header = |index: usize| loaded[index].as_ref()?.header.as_ref();
    for (copy, file) in files.iter().enumerate() {
        let Some(session) = header(copy).filter(|header| {
            header
                .session_id
                .as_deref()
                .is_some_and(|id| !id.is_empty())
        }) else {
            continue;
        };
        for dir in file.ancestors().skip(1) {
            let Some(fork) = directories.get(dir) else {
                continue;
            };
            let Ok(relative) = file.strip_prefix(dir) else {
                continue;
            };
            let original = files[fork.parent_index].with_extension("").join(relative);
            let Some(&index) = files_by_path.get(&original) else {
                continue;
            };
            if index != copy
                && header(index) == Some(session)
                && session
                    .timestamp
                    .is_some_and(|time| time <= fork.fork_timestamp)
                && valid(index)
                && valid(copy)
            {
                artifacts.entry(copy).or_default().push(ParentReplay {
                    parent_index: index,
                    fork_timestamp: fork.fork_timestamp,
                });
            }
        }
    }
    order_artifact_replays(files.len(), forks, artifacts)
}

fn order_artifact_replays(
    file_count: usize,
    forks: &[(usize, ParentReplay)],
    mut artifacts: HashMap<usize, Vec<ParentReplay>>,
) -> Vec<(usize, ParentReplay)> {
    if artifacts.is_empty() {
        return Vec::new();
    }
    // NOTE(2026-12-26, #2635): Nested owners can point to each other's artifacts even when the session parents are acyclic. Only suppress a copy once every route to its originals reaches a root.
    let mut pending = vec![0_usize; file_count];
    let mut children = HashMap::<usize, Vec<usize>>::new();
    for &(child, replay) in forks {
        pending[child] += 1;
        children.entry(replay.parent_index).or_default().push(child);
    }
    for (&copy, originals) in &artifacts {
        pending[copy] += originals.len();
        for original in originals {
            children
                .entry(original.parent_index)
                .or_default()
                .push(copy);
        }
    }
    let mut ready = children
        .keys()
        .copied()
        .filter(|&index| pending[index] == 0)
        .collect::<Vec<_>>();
    let mut ordered = Vec::with_capacity(artifacts.len());
    while let Some(parent) = ready.pop() {
        if let Some(originals) = artifacts.remove(&parent) {
            ordered.extend(originals.into_iter().map(|original| (parent, original)));
        }
        for child in children.remove(&parent).unwrap_or_default() {
            pending[child] -= 1;
            if pending[child] == 0 {
                ready.push(child);
            }
        }
    }
    ordered
}

fn needed_parent_ids<'a>(
    ambiguous: &'a [(usize, crate::TimestampMs, PathBuf)],
    parent_by_child: &HashMap<usize, ParentReplay>,
    files: &[PathBuf],
    loaded: &[Option<parser::PiSessionData>],
) -> HashSet<&'a str> {
    let mut needed = HashSet::new();
    if ambiguous.is_empty() {
        return needed;
    }
    let references = ambiguous
        .iter()
        .filter_map(|(child, _, reference)| Some((*child, reference.to_str()?)))
        .collect::<HashMap<_, _>>();
    let directories = references
        .keys()
        .chain(parent_by_child.keys())
        .map(|&index| (files[index].with_extension(""), index))
        .collect::<HashMap<_, _>>();
    let mut candidates = references
        .values()
        .map(|&id| (id, Vec::new()))
        .collect::<HashMap<_, _>>();
    let mut pending = Vec::new();
    for (index, data) in loaded.iter().enumerate() {
        let Some(data) = data else { continue };
        if data.has_replay_history() {
            pending.push(index);
        }
        if let Some(id) = data.header.as_ref().and_then(|h| h.session_id.as_deref())
            && let Some(matches) = candidates.get_mut(id)
        {
            matches.push(index);
        }
    }
    // NOTE(2026-12-26, #2635): A live fork can depend on a stale copy whose enclosing fork also names an ambiguous parent. Follow those header dependencies before deciding which old transcripts need reading.
    let mut visited = vec![false; files.len()];
    while let Some(index) = pending.pop() {
        if std::mem::replace(&mut visited[index], true) {
            continue;
        }
        if let Some(parent) = parent_by_child.get(&index) {
            pending.push(parent.parent_index);
        }
        if let Some(&id) = references.get(&index)
            && let Some(matches) = candidates.remove(id)
        {
            needed.insert(id);
            pending.extend(matches);
        }
        pending.extend(
            files[index]
                .ancestors()
                .skip(1)
                .filter_map(|dir| directories.get(dir).copied()),
        );
    }
    needed
}

fn load_pruned_replays(
    artifacts: &[(usize, ParentReplay)],
    parent_by_child: &HashMap<usize, ParentReplay>,
    needed_ids: &HashSet<&str>,
    loaded: &mut [Option<parser::PiSessionData>],
    mut read_pruned: impl FnMut(usize) -> Option<parser::PiSessionData>,
) -> bool {
    let mut gained_history = false;
    let mut restore = |index: usize, slot: &mut Option<parser::PiSessionData>| {
        if let Some(previous) = slot.as_mut()
            && !previous.has_replay_history()
            && let Some(data) = read_pruned(index)
            && previous.header == data.header
            && data.has_replay_history()
        {
            *previous = data;
            gained_history = true;
        }
    };
    // NOTE(2026-12-26, #2635): A fresh copy can expose calls from a restored original with an old file time. A restored /tan transcript also needs its session parent to exclude the calls it inherited.
    let mut visited = HashSet::new();
    for &(copy, original) in artifacts.iter().rev() {
        if !needed_ids.is_empty()
            && loaded[copy]
                .as_ref()
                .and_then(|data| data.header.as_ref())
                .and_then(|header| header.session_id.as_deref())
                .is_some_and(|id| needed_ids.contains(id))
        {
            restore(copy, &mut loaded[copy]);
        }
        if loaded[copy]
            .as_ref()
            .is_none_or(|data| !data.has_replay_history())
        {
            continue;
        }
        let mut index = original.parent_index;
        while visited.insert(index) {
            restore(index, &mut loaded[index]);
            let Some(parent) = parent_by_child.get(&index) else {
                break;
            };
            if loaded[index]
                .as_ref()
                .is_none_or(|data| !data.has_replay_history())
            {
                break;
            }
            index = parent.parent_index;
        }
    }
    gained_history
}

fn lineage_conflict(
    child_index: usize,
    parent_by_child: &HashMap<usize, ParentReplay>,
    invalid_lineage: &HashSet<usize>,
) -> Option<usize> {
    let mut visited = HashSet::new();
    let mut current = child_index;
    while let Some(replay) = parent_by_child.get(&current) {
        if invalid_lineage.contains(&current) || !visited.insert(current) {
            return Some(current);
        }
        current = replay.parent_index;
    }
    invalid_lineage.contains(&current).then_some(current)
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
