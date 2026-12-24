use std::{
    collections::VecDeque,
    fs,
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use ccusage_core::{Diagnostics, Skip, SkipKind, cli::home::path_identity, fast::FxHashSet};

pub fn collect_files_with_extension(
    dir: &Path,
    extension: &str,
    files: &mut Vec<PathBuf>,
    diagnostics: &Diagnostics,
) {
    collect_files_matching(
        dir,
        &|path| path.extension().is_some_and(|ext| ext == extension),
        files,
        diagnostics,
    );
}

pub fn collect_files_by_root(
    dirs: &[PathBuf],
    matches: &dyn Fn(&Path, &Path) -> bool,
    diagnostics: &Diagnostics,
) -> Vec<Vec<PathBuf>> {
    collect_groups(dirs, matches, None, diagnostics)
}

pub fn collect_files_in_roots(
    dirs: &[PathBuf],
    matches: &dyn Fn(&Path, &Path) -> bool,
    diagnostics: &Diagnostics,
) -> Vec<PathBuf> {
    collect_files_by_root(dirs, matches, diagnostics)
        .into_iter()
        .flatten()
        .collect()
}

/// For a fixed layout, only equivalent directory views may share a traversal.
pub enum DirectoryMatch {
    Skip,
    ByDepth,
    ByName,
}

pub fn collect_layout_files(
    dirs: &[PathBuf],
    directory: &dyn Fn(usize, &Path) -> DirectoryMatch,
    matches: &dyn Fn(usize, &Path) -> bool,
    diagnostics: &Diagnostics,
) -> Vec<Vec<PathBuf>> {
    use std::cell::RefCell;

    use ccusage_core::fast::FxHashMap;

    let chains = RefCell::new(FxHashMap::default());
    let view = |index: usize, path: &Path, identity: &Path| {
        let relative = path.strip_prefix(&dirs[index]).ok()?;
        let depth = relative.components().count();
        let key = match directory(index, relative) {
            DirectoryMatch::Skip => return None,
            DirectoryMatch::ByDepth => identity.to_path_buf(),
            DirectoryMatch::ByName => path.to_path_buf(),
        };
        // NOTE(2026-12-24, #2798): A child can point back to an ancestor on only one route. Share a walk only when both routes would reject the same back edges.
        let mut ancestors = Vec::with_capacity(depth);
        for parent in path.ancestors().skip(1).take(depth) {
            let ancestor = if path == identity {
                parent.to_path_buf()
            } else {
                path_identity(parent)
            };
            if ancestor == identity {
                return None;
            }
            ancestors.push(ancestor);
        }
        let mut chains = chains.borrow_mut();
        let next = chains.len();
        let chain = *chains.entry(ancestors).or_insert(next);
        Some((chain, key))
    };
    let mut files = vec![Vec::new(); dirs.len()];
    let _ = visit_roots(
        dirs,
        matches,
        &mut |i, path| {
            files[i].push(path);
            ControlFlow::Continue(())
        },
        &view,
        None,
        diagnostics,
    );
    files
}

/// Visit each matching path with its root index and canonical identity, ordinary
/// paths first. Use this when selecting versions must precede deduplication.
pub fn visit_file_candidates(
    dirs: &[impl AsRef<Path>],
    matches: &dyn Fn(usize, &Path) -> bool,
    visit: &mut dyn FnMut(usize, PathBuf, PathBuf) -> ControlFlow<()>,
    diagnostics: &Diagnostics,
) -> ControlFlow<()> {
    walk_candidates(dirs, matches, visit, CANONICAL, None, diagnostics)
}

fn collect_files_matching(
    dir: &Path,
    matches: &dyn Fn(&Path) -> bool,
    files: &mut Vec<PathBuf>,
    diagnostics: &Diagnostics,
) {
    let _ = visit_files_matching(
        dir,
        matches,
        &mut |path| {
            files.push(path);
            ControlFlow::Continue(())
        },
        diagnostics,
    );
}

pub fn visit_usage_files(
    dirs: &[PathBuf],
    visit: &mut dyn FnMut(PathBuf),
    diagnostics: &Diagnostics,
) {
    let _ = visit_roots(
        dirs,
        &|_, path| path.extension().is_some_and(|ext| ext == "jsonl"),
        &mut |_, path| {
            visit(path);
            ControlFlow::Continue(())
        },
        CANONICAL,
        None,
        diagnostics,
    );
}

pub fn visit_files_matching(
    dir: &Path,
    matches: &dyn Fn(&Path) -> bool,
    visit: &mut dyn FnMut(PathBuf) -> ControlFlow<()>,
    diagnostics: &Diagnostics,
) -> ControlFlow<()> {
    visit_roots(
        &[dir],
        &|_, path| matches(path),
        &mut |_, path| visit(path),
        CANONICAL,
        None,
        diagnostics,
    )
}

struct LinkPolicy<'a> {
    excluded: &'a dyn Fn(&Path) -> bool,
    record: &'a mut dyn FnMut(&Path, &Path),
}

fn collect_groups(
    dirs: &[PathBuf],
    matches: &dyn Fn(&Path, &Path) -> bool,
    links: Option<LinkPolicy<'_>>,
    diagnostics: &Diagnostics,
) -> Vec<Vec<PathBuf>> {
    let mut groups = vec![Vec::new(); dirs.len()];
    let _ = visit_roots(
        dirs,
        &|index, path| matches(&dirs[index], path),
        &mut |index, path| {
            groups[index].push(path);
            ControlFlow::Continue(())
        },
        CANONICAL,
        links,
        diagnostics,
    );
    groups
}

type DirectoryView<'a> = dyn Fn(usize, &Path, &Path) -> Option<(usize, PathBuf)> + 'a;
const CANONICAL: &DirectoryView<'_> = &|_, _, identity| Some((0, identity.to_path_buf()));

fn visit_roots(
    dirs: &[impl AsRef<Path>],
    matches: &dyn Fn(usize, &Path) -> bool,
    visit: &mut dyn FnMut(usize, PathBuf) -> ControlFlow<()>,
    view: &DirectoryView<'_>,
    links: Option<LinkPolicy<'_>>,
    diagnostics: &Diagnostics,
) -> ControlFlow<()> {
    let mut files = FxHashSet::default();
    let excluded = links.as_ref().map(|policy| policy.excluded);
    walk_candidates(
        dirs,
        matches,
        &mut |index, path, identity| {
            // NOTE(2026-12-24, #2800): A loose file alias can point to an excluded target. Reserve the identity before filtering so the alias cannot reintroduce its usage.
            if files.insert(identity) && !excluded.is_some_and(|skip| skip(&path)) {
                visit(index, path)?;
            }
            ControlFlow::Continue(())
        },
        view,
        links,
        diagnostics,
    )
}

fn walk_candidates(
    dirs: &[impl AsRef<Path>],
    matches: &dyn Fn(usize, &Path) -> bool,
    visit: &mut dyn FnMut(usize, PathBuf, PathBuf) -> ControlFlow<()>,
    view: &DirectoryView<'_>,
    links: Option<LinkPolicy<'_>>,
    diagnostics: &Diagnostics,
) -> ControlFlow<()> {
    let mut walk = FileWalk {
        matches,
        view,
        visit,
        diagnostics,
        directories: FxHashSet::default(),
        policy: links,
        links: VecDeque::new(),
        excluded_links: Vec::new(),
    };
    // NOTE(2026-12-24, #2786): An earlier root can link to a later root's log. Visit all ordinary paths first so the original name determines the session.
    if let [dir] = dirs {
        walk.visit_root(0, dir.as_ref())?;
    } else {
        let mut roots: Vec<_> = dirs
            .iter()
            .enumerate()
            .map(|(i, dir)| (i, dir.as_ref()))
            .collect();
        roots.sort_by_cached_key(|(_, path)| path.ancestors().filter(|p| p.is_symlink()).count());
        for (index, dir) in roots {
            walk.visit_root(index, dir)?;
        }
    }
    let mut aliases = Vec::new();
    while let Some((index, path)) = walk.links.pop_front().or_else(|| walk.excluded_links.pop()) {
        walk.visit_symlink(index, path, &mut aliases)?;
    }
    for (index, path, identity) in aliases {
        (walk.visit)(index, path, identity)?;
    }
    ControlFlow::Continue(())
}

struct FileWalk<'a, 'p> {
    matches: &'a dyn Fn(usize, &Path) -> bool,
    visit: &'a mut dyn FnMut(usize, PathBuf, PathBuf) -> ControlFlow<()>,
    diagnostics: &'a Diagnostics,
    view: &'a DirectoryView<'a>,
    directories: FxHashSet<(usize, usize, PathBuf)>,
    policy: Option<LinkPolicy<'p>>,
    links: VecDeque<(usize, PathBuf)>,
    excluded_links: Vec<(usize, PathBuf)>,
}

impl FileWalk<'_, '_> {
    fn is_excluded(&self, path: &Path) -> bool {
        self.policy.as_ref().is_some_and(|p| (p.excluded)(path))
    }

    fn visit_root(&mut self, index: usize, dir: &Path) -> ControlFlow<()> {
        let root = path_identity(dir);
        if root != dir
            && let Some(policy) = &mut self.policy
        {
            (policy.record)(dir, &root);
        }
        self.visit_directory(index, dir, root)
    }

    fn visit_directory(&mut self, index: usize, dir: &Path, identity: PathBuf) -> ControlFlow<()> {
        // NOTE(2026-12-24, #2786): A nested directory can match a different root-relative layout. Break cycles per root and deduplicate accepted files across all roots.
        let Some((level, key)) = (self.view)(index, dir, &identity) else {
            return ControlFlow::Continue(());
        };
        if !self.directories.insert((index, level, key)) {
            return ControlFlow::Continue(());
        }
        for (path, file_type) in dir_entries(dir, self.diagnostics) {
            if file_type.is_symlink() {
                if self.is_excluded(&path) {
                    self.excluded_links.push((index, path));
                } else {
                    self.links.push_back((index, path));
                }
            } else if self.is_candidate(index, &path, file_type)
                && let Some(name) = path.file_name()
            {
                let identity = identity.join(name);
                self.visit_entry(index, path, file_type, identity)?;
            }
        }
        ControlFlow::Continue(())
    }

    fn visit_symlink(
        &mut self,
        index: usize,
        path: PathBuf,
        aliases: &mut Vec<(usize, PathBuf, PathBuf)>,
    ) -> ControlFlow<()> {
        let Ok(metadata) = fs::metadata(&path) else {
            self.diagnostics.record(Skip::unit(
                &path,
                SkipKind::Unreadable,
                "cannot read file type",
            ));
            return ControlFlow::Continue(());
        };
        let file_type = metadata.file_type();
        if !self.is_candidate(index, &path, file_type) {
            return ControlFlow::Continue(());
        }

        let identity = path_identity(&path);
        if identity == path {
            self.diagnostics.record(Skip::unit(
                &path,
                SkipKind::Unreadable,
                "cannot resolve symlink",
            ));
            return ControlFlow::Continue(());
        }
        if let Some(policy) = &mut self.policy {
            if (policy.excluded)(&identity) {
                return ControlFlow::Continue(());
            }
            if !(policy.excluded)(&path) {
                (policy.record)(&path, &identity);
                if file_type.is_file() {
                    aliases.push((index, path, identity));
                    return ControlFlow::Continue(());
                }
            }
        }
        self.visit_entry(index, path, file_type, identity)
    }

    fn is_candidate(&self, index: usize, path: &Path, file_type: fs::FileType) -> bool {
        file_type.is_dir() || (file_type.is_file() && (self.matches)(index, path))
    }

    fn visit_entry(
        &mut self,
        index: usize,
        path: PathBuf,
        file_type: fs::FileType,
        identity: PathBuf,
    ) -> ControlFlow<()> {
        if file_type.is_dir() {
            self.visit_directory(index, &path, identity)
        } else {
            (self.visit)(index, path, identity)
        }
    }
}

pub fn any_file_matching(
    dir: &Path,
    matches: &dyn Fn(&Path) -> bool,
    diagnostics: &Diagnostics,
) -> bool {
    visit_files_matching(dir, matches, &mut |_| ControlFlow::Break(()), diagnostics).is_break()
}

pub fn dir_entries(dir: &Path, diagnostics: &Diagnostics) -> Vec<(PathBuf, fs::FileType)> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                diagnostics.record(Skip::unit(
                    dir,
                    SkipKind::Unreadable,
                    "cannot read directory",
                ));
            }
            return Vec::new();
        }
    };
    let mut entries: Vec<_> = entries
        .filter_map(|entry| {
            let Ok(entry) = entry else {
                diagnostics.record(Skip::unit(
                    dir,
                    SkipKind::ReadInterrupted,
                    "cannot read directory entry",
                ));
                return None;
            };
            let path = entry.path();
            match entry.file_type() {
                Ok(file_type) => Some((path, file_type)),
                Err(_) => {
                    diagnostics.record(Skip::unit(
                        &path,
                        SkipKind::Unreadable,
                        "cannot read file type",
                    ));
                    None
                }
            }
        })
        .collect();
    entries.sort_unstable_by(|left, right| left.0.as_os_str().cmp(right.0.as_os_str()));
    entries
}

#[cfg(test)]
mod tests;
