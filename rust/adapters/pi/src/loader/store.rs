use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ffi::OsString,
    ops::Range,
    path::{Component, Path, PathBuf},
};

use super::{ParentMatch, is_subagent_artifact_transcript, paths};

pub(crate) struct StoreFiles {
    pub(super) files: Vec<PathBuf>,
    pub(crate) identities: crate::fast::FxHashMap<paths::TranscriptId, (usize, usize)>,
    pub(super) roots: Vec<(PathBuf, Range<usize>)>,
    routes: HashMap<PathBuf, PathBuf>,
    first_link_depth: usize,
}

impl StoreFiles {
    pub(crate) fn discover(roots: Vec<PathBuf>, diagnostics: &ccusage_core::Diagnostics) -> Self {
        let mut files = Vec::new();
        let mut identities = crate::fast::FxHashMap::default();
        let mut ranges = Vec::with_capacity(roots.len());
        let mut routes = HashMap::new();
        // NOTE(2026-09-15, #1714): pi-subagents writes debug transcripts under `subagent-artifacts/` that copy calls without their session header or entry IDs. Skip that directory and retain the primary `run-*/` child sessions.
        let candidates = ccusage_adapter_common::collect_files_with_links(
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
        // NOTE(2026-12-26, #2800): Grouping by configured root can put an alias ahead of its original. Assign hard links in discovery order before batching reads by root.
        let mut groups = vec![Vec::new(); roots.len()];
        for (index, path) in candidates {
            match identities.entry(paths::transcript(&path)) {
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert((index, groups[index].len()));
                    groups[index].push(path);
                }
                std::collections::hash_map::Entry::Occupied(owner) => {
                    let &(root, position) = owner.get();
                    routes.insert(
                        crate::cli::home::path_identity(&path),
                        crate::cli::home::path_identity(&groups[root][position]),
                    );
                }
            }
        }
        for (root, group) in roots.into_iter().zip(groups) {
            let start = files.len();
            files.extend(group);
            ranges.push((root, start..files.len()));
        }
        Self {
            files,
            identities,
            roots: ranges,
            first_link_depth: routes
                .keys()
                .map(|path| path.components().count())
                .min()
                .unwrap_or(0),
            routes,
        }
    }

    // NOTE(2026-12-24, #2800): A fork can name a route discarded during discovery. Reuse discovered links so a header cannot trigger new filesystem lookups.
    pub(super) fn replay_path(&self, path: &Path) -> PathBuf {
        let path = normalize_path(path);
        if self.routes.is_empty() {
            return path;
        }
        let mut resolved = PathBuf::with_capacity(path.as_os_str().len());
        let mut mapped_last_component = false;
        for (index, component) in path.components().enumerate() {
            resolved.push(component);
            if index + 1 < self.first_link_depth {
                continue;
            }
            mapped_last_component = match self.routes.get(&resolved) {
                Some(target) => {
                    resolved.clone_from(target);
                    true
                }
                None => false,
            };
        }
        // NOTE(2026-12-27, #2800): A symlink can land on a hard link. Follow its recorded owner before matching the fork to a transcript.
        if mapped_last_component && let Some(target) = self.routes.get(&resolved) {
            return target.clone();
        }
        resolved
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
        let dirs = children.filter_map(|child| {
            let dir = self.store.replay_path(child.as_ref().parent()?);
            Some((dir, levels))
        });
        walk_routes(
            dirs,
            |(dir, _), (previous, _)| dir == previous,
            |(dir, remaining), next| {
                if *remaining == 0 || dir.parent().is_none() {
                    if let Some(index) = self.lookup(&dir.join(&suffix)) {
                        found = found.include(index);
                    }
                } else if found != ParentMatch::Ambiguous {
                    next.extend(self.parents(dir).map(|parent| (parent, remaining - 1)));
                }
            },
        );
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
        let pairs = self.artifact_dirs(child).flat_map(|dir| {
            self.artifact_dirs(parent)
                .map(move |original| (dir.clone(), original))
        });
        walk_routes(
            pairs,
            |(copy, original), (left, right)| copy == left || original == right,
            |(copy, original), next| {
                if copy == original {
                    return;
                }
                let (Some(left), Some(right)) =
                    (self.entries.get(copy), self.entries.get(original))
                else {
                    return;
                };
                for name in left.intersection(right) {
                    let a = self.store.replay_path(&copy.join(name));
                    let b = self.store.replay_path(&original.join(name));
                    match (self.by_path.get(&a), self.by_path.get(&b)) {
                        (Some(&i), Some(&j)) if i != j => visit(i, j),
                        (None, None) => {
                            next.insert((a, b));
                        }
                        _ => {}
                    }
                }
            },
        );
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

pub(super) fn walk_routes<T: Clone + Ord + std::hash::Hash>(
    roots: impl Iterator<Item = T>,
    repeats: impl Fn(&T, &T) -> bool,
    mut expand: impl FnMut(&T, &mut BTreeSet<T>),
) {
    let roots = roots.collect::<BTreeSet<_>>();
    let mut expanded = HashMap::new();
    let mut pending = roots
        .iter()
        .cloned()
        .map(|route| (route, 0))
        .collect::<Vec<_>>();
    let mut path = Vec::new();
    let mut blocked = BTreeSet::new();
    loop {
        while let Some((route, depth)) = pending.pop() {
            if expanded.contains_key(&route) {
                continue;
            }
            path.truncate(depth);
            if path.iter().any(|dir| repeats(&route, dir)) {
                blocked.insert(route);
                continue;
            }
            let mut next = BTreeSet::new();
            expand(&route, &mut next);
            pending.extend(next.iter().cloned().map(|child| (child, depth + 1)));
            expanded.insert(route.clone(), next);
            path.push(route);
        }
        blocked.retain(|route| !expanded.contains_key(route));
        let Some((route, prefix)) = blocked.iter().find_map(|route| {
            alternate_prefix(route, &roots, &expanded, &repeats).map(|path| (route.clone(), path))
        }) else {
            return;
        };
        path = prefix;
        pending.push((route, path.len()));
    }
}

#[derive(Clone, Default)]
struct Incoming {
    root: bool,
    seen: bool,
    parents: Vec<usize>,
}

fn alternate_prefix<T: Clone + Ord + std::hash::Hash>(
    target: &T,
    roots: &BTreeSet<T>,
    expanded: &HashMap<T, BTreeSet<T>>,
    repeats: &impl Fn(&T, &T) -> bool,
) -> Option<Vec<T>> {
    // NOTE(2026-12-26, #2800): Every prefix must avoid the destination on both sides. A shared directory that fails this test can rule out an entire tree of otherwise distinct paths.
    let mut routes = roots.iter().collect::<Vec<_>>();
    let mut ids = routes
        .iter()
        .enumerate()
        .map(|(id, &route)| (route, id))
        .collect::<HashMap<_, _>>();
    let mut graph = vec![
        Incoming {
            root: true,
            ..Incoming::default()
        };
        roots.len()
    ];
    let mut pending = (0..roots.len()).collect::<Vec<_>>();
    while let Some(id) = pending.pop() {
        if graph[id].seen {
            continue;
        }
        graph[id].seen = true;
        let node = routes[id];
        if repeats(node, target) {
            continue;
        }
        if let Some(children) = expanded.get(node) {
            for child in children {
                let child_id = *ids.entry(child).or_insert_with(|| {
                    let next = routes.len();
                    routes.push(child);
                    graph.push(Incoming::default());
                    next
                });
                graph[child_id].parents.push(id);
                pending.push(child_id);
            }
        }
    }

    let prefix = find_prefix(&graph, *ids.get(target)?, &|a, b| {
        repeats(routes[a], routes[b])
    })?;
    Some(prefix.into_iter().map(|id| routes[id].clone()).collect())
}

fn find_prefix(
    graph: &[Incoming],
    target: usize,
    repeats: &dyn Fn(usize, usize) -> bool,
) -> Option<Vec<usize>> {
    let mut pending = vec![(target, 0)];
    // NOTE(2026-12-26, #2800): A failed prefix stays impossible while all the ancestors that blocked it are still present. Keep only the latest failure per directory instead of storing every combination of ancestors.
    struct Step {
        dir: usize,
        blockers: HashSet<usize>,
    }

    let mut path = Vec::<Step>::new();
    let mut failed = vec![None; graph.len()];
    while let Some((node, depth)) = pending.pop() {
        while path.len() > depth {
            let Step { dir, mut blockers } = path.pop()?;
            blockers.remove(&dir);
            if let Some(parent) = path.last_mut() {
                parent.blockers.extend(blockers.iter().copied());
            }
            failed[dir] = Some(blockers);
        }
        if let Some(prior) = path
            .iter()
            .find(|step| repeats(node, step.dir))
            .map(|step| step.dir)
        {
            path.last_mut()?.blockers.insert(prior);
            continue;
        }
        if let Some(blockers) = &failed[node]
            && blockers
                .iter()
                .all(|dir| path.iter().any(|step| step.dir == *dir))
        {
            path.last_mut()?.blockers.extend(blockers.iter().copied());
            continue;
        }
        path.push(Step {
            dir: node,
            blockers: HashSet::new(),
        });
        if graph[node].root {
            return Some(
                path.into_iter()
                    .skip(1)
                    .rev()
                    .map(|step| step.dir)
                    .collect(),
            );
        }
        let previous = &graph[node].parents;
        if previous.is_empty() {
            continue;
        }
        if let Some(prior) = &failed[node] {
            // NOTE(2026-12-26, #2800): A branch can hide an unavoidable return to the junction itself. Check that first, then keep only blockers shared by both routes so unrelated branch choices drop out.
            let blocked =
                |suffix| prefix_blockers(graph, previous.clone(), suffix, &failed, repeats);
            let shared = path
                .iter()
                .map(|step| step.dir)
                .filter(|&dir| dir == node || prior.contains(&dir))
                .collect::<Vec<_>>();
            let blockers = blocked(std::slice::from_ref(&node)).or_else(|| {
                if shared.len() == 1 {
                    return None;
                }
                blocked(&shared)
            });
            if let Some(blockers) = blockers {
                path.last_mut()?.blockers = blockers;
                continue;
            }
        }
        pending.extend(previous.iter().map(|&dir| (dir, depth + 1)));
    }
    None
}

// NOTE(2026-12-26, #2800): An apparent way around a blocked entrance can itself contain a cycle. A previous failure rules it out only while all the directories needed for that failure are still present.
fn prefix_blockers(
    graph: &[Incoming],
    mut pending: Vec<usize>,
    shared: &[usize],
    failed: &[Option<HashSet<usize>>],
    repeats: &dyn Fn(usize, usize) -> bool,
) -> Option<HashSet<usize>> {
    let mut seen = HashSet::new();
    let mut blockers = HashSet::new();
    while let Some(dir) = pending.pop() {
        if !seen.insert(dir) {
            continue;
        }
        if let Some(prior) = &failed[dir]
            && prior.iter().all(|blocker| shared.contains(blocker))
        {
            blockers.extend(prior.iter().copied());
        } else if let Some(&prior) = shared.iter().find(|&&ancestor| repeats(dir, ancestor)) {
            blockers.insert(prior);
        } else if graph[dir].root {
            return None;
        } else {
            pending.extend(&graph[dir].parents);
        }
    }
    Some(blockers)
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = if path.is_absolute() {
        PathBuf::with_capacity(path.as_os_str().len())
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
