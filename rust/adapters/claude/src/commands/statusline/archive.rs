use ccusage_adapter_common::{Split, map_parallel, source::UsageLoadContext};
use ccusage_core::{
    Diagnostics, PruneBefore, ReportWindow, TimestampMs,
    cli::{SessionLength, SharedArgs, StatuslineArgs},
    state_file::LogFile,
};

use crate::{
    daily::{BlockEntry, BlockView, read_block_file},
    dedupe::{DedupEntry, dedupe_files},
    load::load_entries_with_mode,
    paths::{
        claude_paths, containing_projects_root, modified_millis, projects_roots, visit_usage_files,
    },
};

use super::{Usage, block, cache::CacheUpdate};
use index::{Archive, Builder};

mod index;
mod policy;

#[derive(Clone, Copy)]
enum Scope<'a> {
    Session(&'a str),
    Window(Option<PruneBefore>),
}

impl Scope<'_> {
    fn admitted(self, metadata: &std::fs::Metadata) -> bool {
        match self {
            Self::Window(Some(cutoff)) => {
                modified_millis(metadata).is_some_and(|at| !cutoff.is_stale(at))
            }
            Self::Session(_) | Self::Window(None) => true,
        }
    }
}

#[derive(PartialEq)]
enum Read {
    Skip,
    Live,
    Rescan,
}

impl Archive<'_> {
    fn replay(
        &self,
        update: &CacheUpdate<'_>,
        scope: Scope<'_>,
        shared: &SharedArgs,
        now: TimestampMs,
    ) -> Option<Vec<BlockEntry>> {
        let end = policy::archive_end(
            self.latest,
            self.day,
            SessionLength::DEFAULT.as_millis(),
            now.as_millis(),
        )?;
        if let Scope::Session(session) = scope
            && self.might_contain(session)
        {
            return None;
        }
        let diagnostics = Diagnostics::new("claude");
        let dirs = claude_paths().ok()?;
        let roots = projects_roots(&dirs);
        let mut files = Vec::new();
        visit_usage_files(&dirs, None, &mut |path| files.push(path), &diagnostics);
        let plan = map_parallel(&files, shared.single_thread, Split::ByCount, |path| {
            let Ok((_, metadata)) = LogFile::open(path).and_then(LogFile::inspect) else {
                return Read::Rescan;
            };
            let root = containing_projects_root(path, &roots);
            if !update.tracks(path, &metadata) && self.unchanged(path, root, &metadata) {
                Read::Skip
            } else if scope.admitted(&metadata) {
                Read::Live
            } else {
                Read::Rescan
            }
        });
        if !diagnostics.is_empty() || plan.contains(&Read::Rescan) || !plan.contains(&Read::Skip) {
            return None;
        }
        let live: Vec<_> = files
            .into_iter()
            .zip(plan)
            .filter_map(|(file, read)| (read == Read::Live).then_some(file))
            .collect();
        let context = UsageLoadContext::new(shared);
        let batches = map_parallel(&live, shared.single_thread, Split::ByCount, |path| {
            let root = containing_projects_root(path, &roots);
            let (rows, metadata) = read_block_file(
                path,
                root,
                context.window().timezone(),
                context.table(),
                &diagnostics,
                match scope {
                    Scope::Session(session) => BlockView::Session(session),
                    Scope::Window(_) => BlockView::Window,
                },
            );
            let metadata = metadata?;
            // NOTE(2026-12-26): The windowed report fixes today's total before widening the block search. A backdated file may only join a later pass, so leave that decision to the ordinary reader.
            if !scope.admitted(&metadata)
                || rows.iter().any(|entry| {
                    entry.key.timestamp > now
                        || (entry.key.timestamp.as_millis() > self.latest
                            && entry.key.timestamp.floor_to_hour().as_millis() <= end)
                        || entry.message_id().is_some_and(|id| self.might_contain(id))
                })
            {
                return None;
            }
            Some(rows)
        });
        if !diagnostics.is_empty() {
            return None;
        }
        let loaded = live
            .into_iter()
            .zip(batches)
            .map(|(file, batch)| Some((file, batch?)))
            .collect::<Option<Vec<_>>>()?;
        Some(dedupe_files(loaded).0)
    }
}

pub(super) fn refresh(
    update: &mut CacheUpdate<'_>,
    session: Option<&str>,
    args: &StatuslineArgs,
    shared: &SharedArgs,
    today: &SharedArgs,
    now: TimestampMs,
    diagnostics: &Diagnostics,
) -> Option<Usage> {
    let path = update.archive_path();
    let window = ReportWindow::from_shared(today);
    let before = window.bounds_ms().0?;
    let scope = match session {
        Some(id) => Scope::Session(id),
        None => Scope::Window(window.prune_before(now)),
    };
    if let Some(bytes) = index::read(&path)
        && let Some(archive) = Archive::decode(&bytes)
        && archive.day == before
        && let Some(rows) = update.reuse_within(archive.observed, args.refresh_interval, |update| {
            archive.replay(update, scope, shared, now)
        })
    {
        return Some(match scope {
            Scope::Session(_) => Usage::Session(rows),
            Scope::Window(_) => {
                let entries = rows.iter().collect::<Vec<_>>();
                let day = block::day_cost(&entries, &window);
                Usage::Window((day, block::find_active_block(rows, now)))
            }
        });
    }
    let builder = Builder::new(before)?;
    let usage = match scope {
        Scope::Session(session) => {
            let loaded = load_entries_with_mode(
                shared,
                None,
                false,
                diagnostics,
                shared.mode,
                |file, root, tz, pricing, diagnostics| {
                    let (rows, metadata) = read_block_file(
                        file,
                        root,
                        tz,
                        pricing,
                        diagnostics,
                        BlockView::Session(session),
                    );
                    if let Some(meta) = metadata {
                        builder.record(file, root, &meta, &rows);
                    }
                    rows
                },
            )
            .ok()?;
            Usage::Session(loaded.entries)
        }
        Scope::Window(_) => Usage::Window(
            block::windowed_costs(
                args,
                shared,
                today,
                now,
                diagnostics,
                Some(&|file, root, meta, rows| builder.record(file, root, meta, rows)),
            )
            .ok()?,
        ),
    };
    if diagnostics.is_empty() {
        let _ = builder.publish(&path);
    }
    Some(usage)
}

#[cfg(test)]
mod tests;
