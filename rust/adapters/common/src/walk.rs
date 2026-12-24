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

pub fn collect_files_matching(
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
        diagnostics,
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
        diagnostics,
    )
}

fn visit_roots(
    dirs: &[impl AsRef<Path>],
    matches: &dyn Fn(usize, &Path) -> bool,
    visit: &mut dyn FnMut(usize, PathBuf) -> ControlFlow<()>,
    diagnostics: &Diagnostics,
) -> ControlFlow<()> {
    let mut files = FxHashSet::default();
    visit_file_candidates(
        dirs,
        matches,
        &mut |index, path, identity| {
            if files.insert(identity) {
                visit(index, path)?;
            }
            ControlFlow::Continue(())
        },
        diagnostics,
    )
}

/// Visit each matching path with its root index and canonical identity, ordinary
/// paths first. Use this when selecting versions must precede deduplication.
pub fn visit_file_candidates(
    dirs: &[impl AsRef<Path>],
    matches: &dyn Fn(usize, &Path) -> bool,
    visit: &mut dyn FnMut(usize, PathBuf, PathBuf) -> ControlFlow<()>,
    diagnostics: &Diagnostics,
) -> ControlFlow<()> {
    let mut walk = FileWalk {
        matches,
        visit,
        diagnostics,
        directories: FxHashSet::default(),
        links_after_ordinary_tree: VecDeque::new(),
    };
    // NOTE(2026-12-24, #2786): An earlier root can link to a later root's log. Visit all ordinary paths first so the original name determines the session.
    let mut linked_roots = Vec::new();
    for (index, dir) in dirs.iter().enumerate() {
        let dir = dir.as_ref();
        if dirs.len() > 1 && dir.is_symlink() {
            linked_roots.push((index, dir));
        } else {
            walk.visit_directory(index, dir, path_identity(dir))?;
        }
    }
    for (index, dir) in linked_roots {
        walk.visit_directory(index, dir, path_identity(dir))?;
    }
    while let Some((index, path)) = walk.links_after_ordinary_tree.pop_front() {
        walk.visit_symlink(index, path)?;
    }
    ControlFlow::Continue(())
}

struct FileWalk<'a> {
    matches: &'a dyn Fn(usize, &Path) -> bool,
    visit: &'a mut dyn FnMut(usize, PathBuf, PathBuf) -> ControlFlow<()>,
    diagnostics: &'a Diagnostics,
    directories: FxHashSet<(usize, PathBuf)>,
    links_after_ordinary_tree: VecDeque<(usize, PathBuf)>,
}

impl FileWalk<'_> {
    fn visit_directory(&mut self, index: usize, dir: &Path, identity: PathBuf) -> ControlFlow<()> {
        // NOTE(2026-12-24, #2786): A nested directory can match a different root-relative layout. Break cycles per root and deduplicate accepted files across all roots.
        if !self.directories.insert((index, identity.clone())) {
            return ControlFlow::Continue(());
        }
        for (path, file_type) in dir_entries(dir, self.diagnostics) {
            if file_type.is_symlink() {
                self.links_after_ordinary_tree.push_back((index, path));
            } else if self.is_candidate(index, &path, file_type)
                && let Some(name) = path.file_name()
            {
                let identity = identity.join(name);
                self.visit_entry(index, path, file_type, identity)?;
            }
        }
        ControlFlow::Continue(())
    }

    fn visit_symlink(&mut self, index: usize, path: PathBuf) -> ControlFlow<()> {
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
