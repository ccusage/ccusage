use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ffi::OsString,
    ops::Range,
    path::{Component, Path, PathBuf},
};

use super::{ParentMatch, is_subagent_artifact_transcript, paths};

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
    entries: HashMap<PathBuf, BTreeSet<OsString>>,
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
        let mut entries = HashMap::<PathBuf, BTreeSet<OsString>>::new();
        for path in files.iter().chain(store.routes.keys()) {
            for entry in path.ancestors() {
                let (Some(dir), Some(name)) = (entry.parent(), entry.file_name()) else {
                    break;
                };
                if !entries
                    .entry(dir.to_owned())
                    .or_default()
                    .insert(name.to_owned())
                {
                    break;
                }
            }
        }
        Self {
            store,
            files,
            by_path,
            aliases,
            entries,
        }
    }

    fn lookup(&self, path: &Path) -> Option<usize> {
        self.by_path.get(&self.store.replay_path(path)).copied()
    }

    fn spellings<'p>(&'p self, path: &'p Path) -> impl Iterator<Item = &'p Path> {
        std::iter::once(path).chain(self.aliases.get(path).into_iter().flatten().copied())
    }

    pub(super) fn names(&self, index: usize) -> impl Iterator<Item = &Path> {
        self.spellings(&self.files[index])
    }

    fn parents<'p>(&'p self, path: &'p Path) -> impl Iterator<Item = PathBuf> + 'p {
        self.spellings(path)
            .map(|name| self.store.replay_path(name.parent().unwrap_or(name)))
    }

    pub(super) fn resolve_parent(
        &self,
        reference: &Path,
        children: impl Iterator<Item = impl AsRef<Path>>,
    ) -> ParentMatch {
        let mut found = self
            .lookup(reference)
            .map_or(ParentMatch::Missing, ParentMatch::Unique);
        if reference.is_absolute() {
            return found;
        }
        let mut suffix = PathBuf::new();
        let mut levels = 0;
        for part in reference.components() {
            match part {
                Component::CurDir => {}
                Component::ParentDir => levels += usize::from(!suffix.pop()),
                Component::Normal(_) | Component::Prefix(_) | Component::RootDir => {
                    suffix.push(part)
                }
            }
        }
        let mut pending = children
            .filter_map(|child| Some((self.store.replay_path(child.as_ref().parent()?), 0)))
            .collect::<Vec<_>>();
        // NOTE(2026-12-26, #2800): Two links to the same directory can have different parents. Follow each parent step through those names without using a cycle as an extra level.
        let mut ancestors = Vec::new();
        while let Some((dir, depth)) = pending.pop() {
            ancestors.truncate(depth);
            if ancestors.contains(&dir) {
                continue;
            }
            if depth == levels || dir.parent().is_none() {
                if let Some(index) = self.lookup(&dir.join(&suffix)) {
                    found = found.include(index);
                    if found == ParentMatch::Ambiguous {
                        break;
                    }
                }
                continue;
            }
            let parents = self.parents(&dir).collect::<HashSet<_>>();
            pending.extend(parents.into_iter().map(|parent| (parent, depth + 1)));
            ancestors.push(dir);
        }
        found
    }

    pub(super) fn artifact_dirs(&self, index: usize) -> impl Iterator<Item = PathBuf> {
        self.names(index)
            .filter(|name| name.extension().is_some_and(|ext| ext == "jsonl"))
            .map(|name| self.store.replay_path(&name.with_extension("")))
            .filter(|dir| self.entries.contains_key(dir))
    }

    // NOTE(2026-12-26, #2800): A loop on just one side can invent a matching relative path even when the pair of directories is new. Check both ancestor chains before pairing the next level.
    pub(super) fn visit_pairs(
        &self,
        child: usize,
        parent: usize,
        mut visit: impl FnMut(usize, usize),
    ) {
        let mut pending = Vec::new();
        for dir in self.artifact_dirs(child) {
            for original in self.artifact_dirs(parent) {
                pending.push((dir.clone(), original, 0));
            }
        }
        pending.sort_unstable();
        let mut seen = HashSet::new();
        let mut ancestors = Vec::<(PathBuf, PathBuf)>::new();
        while let Some((copy, original, depth)) = pending.pop() {
            ancestors.truncate(depth);
            if copy == original
                || ancestors
                    .iter()
                    .any(|(left, right)| *left == copy || *right == original)
                || !seen.insert((copy.clone(), original.clone()))
            {
                continue;
            }
            let (Some(left), Some(right)) = (self.entries.get(&copy), self.entries.get(&original))
            else {
                continue;
            };
            for name in left.intersection(right) {
                let a = self.store.replay_path(&copy.join(name));
                let b = self.store.replay_path(&original.join(name));
                match (self.by_path.get(&a), self.by_path.get(&b)) {
                    (Some(&i), Some(&j)) if i != j => visit(i, j),
                    (None, None) => pending.push((a, b, depth + 1)),
                    _ => {}
                }
            }
            ancestors.push((copy, original));
        }
    }

    pub(super) fn visit_owners(
        &self,
        index: usize,
        owners: &HashMap<PathBuf, Vec<usize>>,
        seen: &mut HashSet<PathBuf>,
        mut visit: impl FnMut(usize),
    ) {
        let mut pending = self.parents(&self.files[index]).collect::<Vec<_>>();
        while let Some(dir) = pending.pop() {
            if !seen.insert(dir.clone()) {
                continue;
            }
            if let Some(indices) = owners.get(&dir) {
                for &owner in indices {
                    visit(owner);
                }
            }
            pending.extend(self.parents(&dir));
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
