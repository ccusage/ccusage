use std::{
    borrow::Cow,
    collections::HashMap,
    ops::Range,
    path::{Component, Path, PathBuf},
};

use super::{is_subagent_artifact_transcript, paths};

pub(crate) struct StoreFiles {
    pub(super) files: Vec<PathBuf>,
    pub(crate) identities: crate::fast::FxHashMap<paths::TranscriptId, usize>,
    pub(super) roots: Vec<(PathBuf, Range<usize>)>,
    routes: HashMap<PathBuf, PathBuf>,
}

impl StoreFiles {
    pub(crate) fn discover(roots: Vec<PathBuf>, diagnostics: &ccusage_core::Diagnostics) -> Self {
        let mut files = Vec::new();
        let mut identities = crate::fast::FxHashMap::default();
        let mut ranges = Vec::with_capacity(roots.len());
        let mut routes = HashMap::new();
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
    pub(super) fn replay_path(&self, path: &Path) -> PathBuf {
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

pub(super) struct ReplayPaths<'a> {
    store: &'a StoreFiles,
    files: Vec<PathBuf>,
    pub(super) by_path: HashMap<PathBuf, usize>,
    aliases: HashMap<PathBuf, Vec<&'a Path>>,
}

impl<'a> ReplayPaths<'a> {
    pub(super) fn new(store: &'a StoreFiles) -> Self {
        let files = store
            .files
            .iter()
            .map(|file| store.replay_path(file))
            .collect::<Vec<_>>();
        let mut by_path = HashMap::new();
        for (index, file) in files.iter().enumerate() {
            by_path.entry(file.clone()).or_insert(index);
        }
        let mut aliases = HashMap::<PathBuf, Vec<&Path>>::new();
        for name in store.routes.keys() {
            let target = store.replay_path(name);
            if target != *name {
                aliases.entry(target).or_default().push(name);
            }
        }
        Self {
            store,
            files,
            by_path,
            aliases,
        }
    }

    pub(super) fn lookup(&self, path: &Path) -> Option<usize> {
        self.by_path.get(&self.store.replay_path(path)).copied()
    }

    // NOTE(2026-12-26, #2800): Both a fork's artifact and its enclosing directory can be links. Expand the directory prefixes of each discovered file name without feeding the results back into a cycle.
    pub(super) fn names(&self, index: usize) -> impl Iterator<Item = Cow<'_, Path>> {
        let path = self.files[index].as_path();
        let discovered = self.store.files[index].as_path();
        let original = (path != discovered).then(|| Cow::Owned(normalize_path(discovered)));
        std::iter::once(path)
            .chain(self.aliases.get(path).into_iter().flatten().copied())
            .flat_map(|name| {
                let parents = name
                    .ancestors()
                    .skip(1)
                    .take_while(|_| !self.aliases.is_empty())
                    .filter_map(|dir| Some((self.aliases.get(dir)?, name.strip_prefix(dir).ok()?)))
                    .flat_map(|(dirs, suffix)| {
                        dirs.iter().map(move |alias| Cow::Owned(alias.join(suffix)))
                    });
                std::iter::once(Cow::Borrowed(name)).chain(parents)
            })
            .chain(original)
    }

    pub(super) fn owner_directories<T: Copy>(
        &self,
        owners: impl Iterator<Item = (usize, T)>,
    ) -> HashMap<PathBuf, T> {
        let mut dirs = HashMap::new();
        for (index, value) in owners {
            for name in self.names(index) {
                if name.extension().is_some_and(|ext| ext == "jsonl") {
                    dirs.insert(name.with_extension(""), value);
                }
            }
        }
        dirs
    }

    pub(super) fn visit_owners<T: Copy>(
        &self,
        index: usize,
        dirs: &HashMap<PathBuf, T>,
        mut visit: impl FnMut(T, &Path),
    ) {
        for name in self.names(index) {
            for dir in name.ancestors().skip(1) {
                if let Some(&owner) = dirs.get(dir)
                    && let Ok(relative) = name.strip_prefix(dir)
                {
                    visit(owner, relative);
                }
            }
        }
    }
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
