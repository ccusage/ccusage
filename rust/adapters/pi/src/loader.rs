use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::{Component, Path, PathBuf},
};

use ccusage_adapter_common::{source::LoadContext, units::read_typed_units};

use crate::{LoadedEntry, Result};

use super::{
    parser::{self, ParentSession},
    paths,
};

pub(crate) fn load_entries_with_context(cx: &LoadContext<'_>) -> Result<Vec<LoadedEntry>> {
    let roots = paths::paths(cx.options.pi_path, cx.options.pi_agent_dir)?;
    let store = StoreFiles::discover(roots, cx.diagnostics);
    load_store_entries(cx, &store, "pi")
}

pub(crate) struct StoreFiles {
    files: Vec<PathBuf>,
    pub(crate) identities: crate::fast::FxHashMap<paths::TranscriptId, usize>,
    roots: Vec<(PathBuf, Range<usize>)>,
    routes: HashMap<PathBuf, PathBuf>,
}

impl StoreFiles {
    pub(crate) fn discover(
        mut roots: Vec<PathBuf>,
        diagnostics: &ccusage_core::Diagnostics,
    ) -> Self {
        let mut files = Vec::new();
        let mut identities = crate::fast::FxHashMap::default();
        let mut ranges = Vec::with_capacity(roots.len());
        let mut routes = HashMap::new();
        if roots.len() > 1 {
            let mut seen = HashSet::new();
            roots.retain(|root| {
                let target = crate::cli::home::path_identity(root);
                if *root != target {
                    routes.insert(normalize_path(root), target.clone());
                }
                seen.insert(target)
            });
        }
        // NOTE(2026-09-15, #1714): pi-subagents writes debug transcripts under `subagent-artifacts/` that copy calls without their session header or entry IDs. Skip that directory and retain the primary `run-*/` child sessions.
        let groups = ccusage_adapter_common::collect_files_with_links(
            &roots,
            &|_, file| file.extension().is_some_and(|ext| ext == "jsonl"),
            &is_subagent_artifact_transcript,
            &mut |link, target| {
                routes.insert(normalize_path(link), target.to_path_buf());
                if let Ok(raw) = link.read_link() {
                    if let (Some(dir), Some(name)) = (link.parent(), link.file_name()) {
                        routes.insert(
                            crate::cli::home::path_identity(dir).join(name),
                            target.to_path_buf(),
                        );
                    }
                    let spelling = normalize_path(&link.with_file_name(raw));
                    if spelling != target
                        && spelling.canonicalize().is_ok_and(|path| path == target)
                    {
                        routes
                            .entry(spelling)
                            .or_insert_with(|| target.to_path_buf());
                    }
                }
            },
            diagnostics,
        );
        for (root, group) in roots.into_iter().zip(groups) {
            let start = files.len();
            for path in group {
                match identities.entry(paths::transcript(&path)) {
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        slot.insert(files.len());
                        files.push(path);
                    }
                    std::collections::hash_map::Entry::Occupied(owner) => {
                        let retained = &files[*owner.get()];
                        routes.insert(
                            crate::cli::home::path_identity(&path),
                            crate::cli::home::path_identity(retained),
                        );
                    }
                }
            }
            ranges.push((root, start..files.len()));
        }
        Self {
            files,
            identities,
            roots: ranges,
            routes,
        }
    }

    // NOTE(2026-12-24, #2800): A fork can name a route discarded during discovery. Reuse discovered links so a header cannot trigger new filesystem lookups.
    fn replay_path(&self, path: &Path) -> PathBuf {
        let path = normalize_path(path);
        if self.routes.is_empty() {
            return path;
        }
        let mut resolved = PathBuf::new();
        for component in path.components() {
            resolved.push(component);
            if let Some(target) = self.routes.get(&resolved) {
                resolved.clone_from(target);
            }
        }
        self.routes.get(&resolved).cloned().unwrap_or(resolved)
    }
}

pub(crate) fn load_store_entries(
    cx: &LoadContext<'_>,
    store: &StoreFiles,
    store_name: &str,
) -> Result<Vec<LoadedEntry>> {
    let pricing = cx.pricing.table(cx.shared.mode);
    let shared = cx.shared;
    let stale = cx.stale_files();
    let mut loaded_files = Vec::with_capacity(store.files.len());
    for (path, range) in &store.roots {
        let loaded = read_typed_units(
            &store.files[range.clone()],
            shared.single_thread,
            cx.diagnostics,
            |file| {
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
            },
        );
        loaded_files.extend(loaded);
    }

    let replay_plan = PiReplayPlan::new(store, &loaded_files);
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

struct ParentReplay {
    parent_index: usize,
    fork_timestamp: crate::TimestampMs,
}

struct PiReplayPlan {
    skip_by_file: HashMap<usize, usize>,
}

impl PiReplayPlan {
    fn new(store: &StoreFiles, loaded: &[Option<parser::PiSessionData>]) -> Self {
        let files = &store.files;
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
            .map(|file| store.replay_path(file))
            .collect::<Vec<_>>();
        let mut files_by_path = HashMap::new();
        for (index, file) in normalized_files.iter().enumerate() {
            files_by_path.entry(file.clone()).or_insert(index);
        }
        let mut locations: HashMap<usize, Vec<&Path>> = HashMap::new();
        for route in store.routes.keys() {
            if let Some(&index) = files_by_path.get(&store.replay_path(route)) {
                locations.entry(index).or_default().push(route);
            }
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
            let Some(parent_index) = resolve_parent_index(
                store,
                parent_ref,
                [
                    files[child_index].as_path(),
                    normalized_files[child_index].as_path(),
                ]
                .into_iter()
                .chain(locations.get(&child_index).into_iter().flatten().copied()),
                &files_by_path,
                &files_by_session_id,
            ) else {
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

fn resolve_parent_index<'a>(
    store: &StoreFiles,
    parent_path: &Path,
    child_paths: impl Iterator<Item = &'a Path>,
    files_by_path: &HashMap<PathBuf, usize>,
    files_by_session_id: &HashMap<&str, Option<usize>>,
) -> Option<usize> {
    let direct = files_by_path.get(&store.replay_path(parent_path)).copied();
    if parent_path.is_absolute() || direct.is_some() {
        return direct;
    }
    let mut found = None;
    for dir in child_paths.filter_map(Path::parent) {
        let path = store.replay_path(&dir.join(parent_path));
        if let Some(&index) = files_by_path.get(&path) {
            if found.is_some_and(|other| other != index) {
                return None;
            }
            found = Some(index);
        }
    }
    found.or_else(|| resolve_session_id(parent_path, files_by_session_id))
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
        .any(|component| component.as_os_str() == "subagent-artifacts")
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
