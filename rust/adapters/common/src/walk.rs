use std::{
    collections::VecDeque,
    fs,
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use ccusage_core::{Diagnostics, Skip, SkipKind, cli::home::path_identity, fast::FxHashSet};

mod prefetch;
mod queue;
use queue::{Work, take_next};

/// Prefer ordinary files and directory routes before exclusions and loose file links.
/// Record eligible links even when their targets have already been discovered.
pub fn collect_files_with_links(
    dirs: &[PathBuf],
    matches: &dyn Fn(&Path, &Path) -> bool,
    excluded: &dyn Fn(&Path) -> bool,
    record: &mut dyn FnMut(&Path, &Path),
    diagnostics: &Diagnostics,
) -> Vec<(usize, PathBuf)> {
    let mut files = Vec::new();
    let _ = visit_roots(
        dirs,
        &|index, path| matches(&dirs[index], path),
        &mut |index, path| {
            files.push((index, path));
            ControlFlow::Continue(())
        },
        CANONICAL,
        Some(LinkPolicy { excluded, record }),
        diagnostics,
        &mut SerialListing,
    );
    files
}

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
    let mut groups = vec![Vec::new(); dirs.len()];
    let _ = visit_roots(
        dirs,
        &|index, path| matches(&dirs[index], path),
        &mut |index, path| {
            groups[index].push(path);
            ControlFlow::Continue(())
        },
        CANONICAL,
        None,
        diagnostics,
        &mut SerialListing,
    );
    groups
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
        &mut SerialListing,
    );
    files
}

pub struct FileCandidate {
    pub root: usize,
    pub path: PathBuf,
    pub identity: PathBuf,
    pub is_symlink: bool,
}

/// Visit each matching path with its root index and canonical identity, ordinary
/// paths first. Use this when selecting versions must precede deduplication.
pub fn visit_file_candidates(
    dirs: &[impl AsRef<Path>],
    matches: &dyn Fn(usize, &Path) -> bool,
    visit: &mut dyn FnMut(FileCandidate) -> ControlFlow<()>,
    diagnostics: &Diagnostics,
) -> ControlFlow<()> {
    walk_candidates(
        dirs,
        matches,
        visit,
        CANONICAL,
        None,
        diagnostics,
        &mut SerialListing,
    )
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
    visit_usage_files_with_threads(dirs, 1, visit, diagnostics);
}

/// Like [`visit_usage_files`], but above 1 thread, directory listings are prefetched on
/// `threads` threads without changing the visited files, their order, or the recorded
/// diagnostics.
pub fn visit_usage_files_with_threads(
    dirs: &[PathBuf],
    threads: usize,
    visit: &mut dyn FnMut(PathBuf),
    diagnostics: &Diagnostics,
) {
    let _ = visit_roots_with_threads(
        dirs,
        threads,
        &|_, path| path.extension().is_some_and(|ext| ext == "jsonl"),
        &mut |_, path| {
            visit(path);
            ControlFlow::Continue(())
        },
        diagnostics,
    );
}

fn visit_roots_with_threads(
    dirs: &[impl AsRef<Path>],
    threads: usize,
    matches: &dyn Fn(usize, &Path) -> bool,
    visit: &mut dyn FnMut(usize, PathBuf) -> ControlFlow<()>,
    diagnostics: &Diagnostics,
) -> ControlFlow<()> {
    let mut walk = |listing: &mut dyn DirListing| {
        visit_roots(dirs, matches, visit, CANONICAL, None, diagnostics, listing)
    };
    if threads <= 1 {
        walk(&mut SerialListing)
    } else {
        prefetch::with_prefetched_listings(threads, |listing| walk(listing))
    }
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
        &mut SerialListing,
    )
}

struct LinkPolicy<'a> {
    excluded: &'a dyn Fn(&Path) -> bool,
    record: &'a mut dyn FnMut(&Path, &Path),
}

trait DirListing {
    fn entries(&mut self, dir: &Path, diagnostics: &Diagnostics) -> Vec<(PathBuf, fs::FileType)>;
}

struct SerialListing;

impl DirListing for SerialListing {
    fn entries(&mut self, dir: &Path, diagnostics: &Diagnostics) -> Vec<(PathBuf, fs::FileType)> {
        dir_entries(dir, diagnostics)
    }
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
    listing: &mut dyn DirListing,
) -> ControlFlow<()> {
    let mut files = FxHashSet::default();
    let excluded = links.as_ref().map(|policy| policy.excluded);
    walk_candidates(
        dirs,
        matches,
        &mut |file| {
            // NOTE(2026-12-24, #2800): A loose file alias can point to an excluded target. Reserve the identity before filtering so the alias cannot reintroduce its usage.
            if files.insert(file.identity) && !excluded.is_some_and(|skip| skip(&file.path)) {
                visit(file.root, file.path)?;
            }
            ControlFlow::Continue(())
        },
        view,
        links,
        diagnostics,
        listing,
    )
}

fn walk_candidates(
    dirs: &[impl AsRef<Path>],
    matches: &dyn Fn(usize, &Path) -> bool,
    visit: &mut dyn FnMut(FileCandidate) -> ControlFlow<()>,
    view: &DirectoryView<'_>,
    links: Option<LinkPolicy<'_>>,
    diagnostics: &Diagnostics,
    listing: &mut dyn DirListing,
) -> ControlFlow<()> {
    let mut walk = FileWalk {
        matches,
        view,
        visit,
        diagnostics,
        directory_keys: FxHashSet::default(),
        policy: links,
        directories: Vec::new(),
        links: VecDeque::new(),
        excluded_links: Vec::new(),
        listing,
    };
    // NOTE(2026-12-24, #2786): An earlier root can link to a later root's log. Visit all ordinary paths first so the original name determines the session.
    let roots: Vec<(usize, &Path)> = if let [dir] = dirs {
        vec![(0, dir.as_ref())]
    } else {
        let mut roots: Vec<_> = dirs
            .iter()
            .enumerate()
            .map(|(index, dir)| (index, dir.as_ref()))
            .collect();
        roots.sort_by_cached_key(|(_, path)| {
            path.ancestors()
                .filter(|ancestor| {
                    ccusage_core::profiler::count("io.metadata.path", 1);
                    ancestor.is_symlink()
                })
                .count()
        });
        roots
    };
    let mut roots = roots.into_iter();
    let mut aliases = Vec::new();
    loop {
        while walk.directories.is_empty()
            && let Some((index, dir)) = roots.next()
        {
            walk.visit_root(index, dir);
        }
        match take_next(&mut walk.directories, &mut walk.links) {
            Some(Work::Ordinary(directory)) => walk.visit_directory(directory)?,
            Some(Work::Link((index, path))) => {
                walk.visit_symlink(index, path, &mut aliases)?;
            }
            None => {
                let Some((index, path)) = walk.excluded_links.pop() else {
                    break;
                };
                walk.visit_symlink(index, path, &mut aliases)?;
            }
        }
    }
    for (index, path, identity) in aliases {
        (walk.visit)(FileCandidate {
            root: index,
            path,
            identity,
            is_symlink: true,
        })?;
    }
    ControlFlow::Continue(())
}

struct Directory {
    index: usize,
    identity: PathBuf,
    entries: std::vec::IntoIter<(PathBuf, fs::FileType)>,
}

struct FileWalk<'a, 'p> {
    matches: &'a dyn Fn(usize, &Path) -> bool,
    visit: &'a mut dyn FnMut(FileCandidate) -> ControlFlow<()>,
    diagnostics: &'a Diagnostics,
    view: &'a DirectoryView<'a>,
    directory_keys: FxHashSet<(usize, usize, PathBuf)>,
    policy: Option<LinkPolicy<'p>>,
    directories: Vec<Directory>,
    links: VecDeque<(usize, PathBuf)>,
    excluded_links: Vec<(usize, PathBuf)>,
    listing: &'a mut dyn DirListing,
}

impl FileWalk<'_, '_> {
    fn is_excluded(&self, path: &Path) -> bool {
        self.policy.as_ref().is_some_and(|p| (p.excluded)(path))
    }

    fn enter(&mut self, index: usize, dir: &Path, identity: PathBuf) {
        // NOTE(2026-12-24, #2786): A nested directory can match a different root-relative layout. Break cycles per root and deduplicate accepted files across all roots.
        let Some((level, key)) = (self.view)(index, dir, &identity) else {
            return;
        };
        if !self.directory_keys.insert((index, level, key)) {
            return;
        }
        self.directories.push(Directory {
            index,
            identity,
            entries: self.listing.entries(dir, self.diagnostics).into_iter(),
        });
    }

    fn visit_root(&mut self, index: usize, dir: &Path) {
        let root = path_identity(dir);
        if self.is_excluded(&root) {
            return;
        }
        if root != dir
            && let Some(policy) = &mut self.policy
        {
            (policy.record)(dir, &root);
        }
        self.enter(index, dir, root);
    }

    fn visit_directory(&mut self, mut directory: Directory) -> ControlFlow<()> {
        let index = directory.index;
        while let Some((path, file_type)) = directory.entries.next() {
            if file_type.is_symlink() {
                if self.is_excluded(&path) {
                    self.excluded_links.push((index, path));
                } else {
                    self.links.push_back((index, path));
                }
            } else if self.is_candidate(index, &path, file_type)
                && let Some(name) = path.file_name()
            {
                let identity = directory.identity.join(name);
                if file_type.is_dir() {
                    if directory.entries.len() > 0 {
                        self.directories.push(directory);
                    }
                    self.enter(index, &path, identity);
                    break;
                }
                (self.visit)(FileCandidate {
                    root: index,
                    path,
                    identity,
                    is_symlink: false,
                })?;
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
        let Ok(metadata) = ccusage_core::profiler::metadata(&path) else {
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
        if file_type.is_dir() {
            self.enter(index, &path, identity);
            ControlFlow::Continue(())
        } else {
            (self.visit)(FileCandidate {
                root: index,
                path,
                identity,
                is_symlink: true,
            })
        }
    }

    fn is_candidate(&self, index: usize, path: &Path, file_type: fs::FileType) -> bool {
        file_type.is_dir() || (file_type.is_file() && (self.matches)(index, path))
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
    list_directory(dir, |skip| diagnostics.record(skip))
}

fn list_directory(dir: &Path, mut record: impl FnMut(Skip)) -> Vec<(PathBuf, fs::FileType)> {
    let _span = ccusage_core::profiler::span("walk.dir_entries");
    ccusage_core::profiler::count("io.read_dir", 1);
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                record(Skip::unit(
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
                record(Skip::unit(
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
                    record(Skip::unit(
                        &path,
                        SkipKind::Unreadable,
                        "cannot read file type",
                    ));
                    None
                }
            }
        })
        .collect();
    ccusage_core::profiler::count("io.read_dir.entries", entries.len() as u64);
    entries.sort_unstable_by(|left, right| left.0.as_os_str().cmp(right.0.as_os_str()));
    entries
}

#[cfg(test)]
mod tests;
