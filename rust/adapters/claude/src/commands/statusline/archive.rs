use std::path::{Path, PathBuf};

use ccusage_adapter_common::{
    Split, map_parallel, read_discovered_paths, source::UsageLoadContext,
};
use ccusage_core::{
    Diagnostics, PruneBefore, ReportWindow, TimestampMs,
    cli::{SessionLength, SharedArgs, StatuslineArgs},
    state_file::LogFile,
};

use crate::{
    blocks::starts_fresh_block,
    daily::{BlockEntry, BlockView, read_block_file},
    dedupe::{DedupEntry, dedupe_files},
    paths::{
        claude_paths, containing_projects_root, modified_millis, projects_roots, visit_usage_files,
    },
};

use super::{
    Usage,
    block::{self, Batch, Observation},
    cache::CacheUpdate,
};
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
    fn bound(&self, scope: Scope<'_>, now: TimestampMs) -> Option<i64> {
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
        Some(end)
    }

    fn shares_message(&self, rows: &[BlockEntry]) -> bool {
        rows.iter()
            .any(|row| row.message_id().is_some_and(|id| self.might_contain(id)))
    }

    fn separate_blocks<'a>(
        &self,
        rows: impl Iterator<Item = &'a BlockEntry>,
        end: i64,
        now: TimestampMs,
    ) -> bool {
        let duration = SessionLength::DEFAULT.as_millis();
        let mut past_archive = true;
        let mut last_expired = TimestampMs::from_millis(self.latest);
        let mut first_recent = now;
        for row in rows {
            let at = row.key.timestamp;
            if at > now {
                return false;
            }
            if at.as_millis() <= self.latest {
                continue;
            }
            let hour = at.floor_to_hour();
            past_archive &= hour.as_millis() > end;
            if now.duration_since(at) > duration {
                last_expired = last_expired.max(at);
            } else {
                first_recent = first_recent.min(hour);
            }
        }
        // NOTE(2026-12-26, #2920): A turn in another file can bridge a gap in the resumed session. Only a gap across all live files isolates the active block.
        past_archive || starts_fresh_block(last_expired, first_recent, duration)
    }

    fn replay(
        &self,
        update: &CacheUpdate<'_>,
        scope: Scope<'_>,
        shared: &SharedArgs,
        now: TimestampMs,
    ) -> Option<Vec<BlockEntry>> {
        let end = self.bound(scope, now)?;
        let diagnostics = Diagnostics::new("claude");
        let dirs = claude_paths().ok()?;
        let roots = projects_roots(&dirs);
        let mut files = Vec::new();
        visit_usage_files(
            &dirs,
            None,
            shared.single_thread,
            &mut |path| files.push(path),
            &diagnostics,
        );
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
            if !scope.admitted(&metadata) || self.shares_message(&rows) {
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
        if !self.separate_blocks(loaded.iter().flat_map(|(_, rows)| rows), end, now) {
            return None;
        }
        Some(dedupe_files(loaded).0)
    }
}

pub(super) fn refresh(
    update: &CacheUpdate<'_>,
    session: Option<&str>,
    args: &StatuslineArgs,
    shared: &SharedArgs,
    today: &SharedArgs,
    now: TimestampMs,
    diagnostics: &Diagnostics,
) -> Option<Usage> {
    let path = update.archive_path()?;
    let window = ReportWindow::from_shared(today);
    let before = window.bounds_ms().0?;
    let scope = match session {
        Some(id) => Scope::Session(id),
        None => Scope::Window(window.prune_before(now)),
    };
    if let Some(bytes) = index::read(&path, before, super::cache::now_millis())
        && let Some(archive) = Archive::decode(&bytes)
        && let Some(rows) = archive.replay(update, scope, shared, now)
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
    let capture = Capture {
        builder: Builder::new(before, now)?,
        path: &path,
        diagnostics,
        update,
        scope,
        now,
    };
    match scope {
        Scope::Session(session) => {
            let dirs = claude_paths().ok()?;
            let roots = projects_roots(&dirs);
            let context = UsageLoadContext::new(shared);
            let mut files = read_discovered_paths(
                shared.single_thread,
                |visit| visit_usage_files(&dirs, None, shared.single_thread, visit, diagnostics),
                |file| {
                    let root = containing_projects_root(file, &roots);
                    let (rows, metadata) = read_block_file(
                        file,
                        root,
                        context.window().timezone(),
                        context.table(),
                        diagnostics,
                        BlockView::Session(session),
                    );
                    let archived =
                        metadata.is_some_and(|meta| capture.record(file, root, &meta, &rows));
                    Batch::new(rows, archived)
                },
            );
            capture.complete(&mut files);
            Some(Usage::Session(dedupe_files(into_files(files)).0))
        }
        Scope::Window(_) => {
            block::windowed_costs(args, shared, today, now, diagnostics, Some(&capture))
                .ok()
                .map(Usage::Window)
        }
    }
}

struct Capture<'a> {
    builder: Builder,
    path: &'a Path,
    diagnostics: &'a Diagnostics,
    update: &'a CacheUpdate<'a>,
    scope: Scope<'a>,
    now: TimestampMs,
}

impl Observation for Capture<'_> {
    fn record(
        &self,
        file: &Path,
        root: Option<&Path>,
        meta: &std::fs::Metadata,
        rows: &[BlockEntry],
    ) -> bool {
        !self.update.tracks(file, meta) && self.builder.record(file, root, meta, rows)
    }

    fn complete(&self, files: &mut Vec<(PathBuf, Batch)>) {
        if self.diagnostics.is_empty() {
            narrow(&self.builder, files, self.scope, self.now, self.path);
        }
    }
}

fn into_files(batches: Vec<(PathBuf, Batch)>) -> Vec<(PathBuf, Vec<BlockEntry>)> {
    batches
        .into_iter()
        .map(|(file, batch)| {
            let (Batch::Live(rows) | Batch::Archived(rows)) = batch;
            (file, rows)
        })
        .collect()
}

fn narrow(
    builder: &Builder,
    batches: &mut Vec<(PathBuf, Batch)>,
    scope: Scope<'_>,
    now: TimestampMs,
    path: &Path,
) {
    let Some(bytes) = builder.finish() else {
        return;
    };
    let Some(archive) = Archive::decode(&bytes) else {
        return;
    };
    let Some(end) = archive.bound(scope, now) else {
        return;
    };
    let live = batches.iter().filter_map(|(_, batch)| match batch {
        Batch::Live(rows) => Some(rows),
        Batch::Archived(_) => None,
    });
    if live.clone().any(|rows| archive.shares_message(rows))
        || !archive.separate_blocks(live.flatten(), end, now)
    {
        return;
    }
    batches.retain(|(_, batch)| matches!(batch, Batch::Live(_)));
    let _ = index::publish(path, &bytes);
}

#[cfg(test)]
mod tests;
