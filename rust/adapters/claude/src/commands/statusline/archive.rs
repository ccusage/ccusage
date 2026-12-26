use ccusage_adapter_common::{Split, map_parallel, source::UsageLoadContext};
use ccusage_core::{
    Diagnostics, ReportWindow, TimestampMs,
    cli::{SessionLength, SharedArgs},
};

use crate::{
    daily::{BlockEntry, BlockView, read_block_file},
    dedupe::{DedupEntry, dedupe_files},
    load::load_entries_with_mode,
    paths::{claude_paths, containing_projects_root, projects_roots, visit_usage_files},
};

use super::cache::CacheUpdate;
use index::{Archive, Builder};

mod index;
mod policy;

impl Archive<'_> {
    fn replay(
        &self,
        update: &CacheUpdate<'_>,
        session: &str,
        shared: &SharedArgs,
        now: TimestampMs,
    ) -> Option<Vec<BlockEntry>> {
        let end = policy::archive_end(
            self.latest,
            self.day,
            SessionLength::DEFAULT.as_millis(),
            now.as_millis(),
        )?;
        if self.might_contain(session) {
            return None;
        }
        let diagnostics = Diagnostics::new("claude");
        let dirs = claude_paths().ok()?;
        let roots = projects_roots(&dirs);
        let mut files = Vec::new();
        visit_usage_files(&dirs, None, &mut |path| files.push(path), &diagnostics);
        let skip = map_parallel(&files, shared.single_thread, Split::ByCount, |path| {
            self.unchanged(update, path, containing_projects_root(path, &roots))
        });
        if !diagnostics.is_empty() || !skip.contains(&true) {
            return None;
        }
        let live: Vec<_> = files
            .into_iter()
            .zip(skip)
            .filter_map(|(file, skip)| (!skip).then_some(file))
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
                BlockView::Session(session),
            );
            if metadata.is_none()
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

pub(super) fn session(
    update: &mut CacheUpdate<'_>,
    interval: u64,
    session: &str,
    shared: &SharedArgs,
    today: &SharedArgs,
    now: TimestampMs,
    diagnostics: &Diagnostics,
) -> Option<Vec<BlockEntry>> {
    let path = update.archive_path();
    let before = ReportWindow::from_shared(today).bounds_ms().0?;
    if let Some(bytes) = index::read(&path)
        && let Some(archive) = Archive::decode(&bytes)
        && archive.day == before
        && let Some(rows) = update.reuse_within(archive.observed, interval, |update| {
            archive.replay(update, session, shared, now)
        })
    {
        return Some(rows);
    }
    let builder = Builder::new(before)?;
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
    if diagnostics.is_empty() {
        let _ = builder.publish(&path);
    }
    Some(loaded.entries)
}

#[cfg(test)]
mod tests;
