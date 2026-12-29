use std::{
    fs::Metadata,
    path::{Path, PathBuf},
};

use ccusage_adapter_common::source::UsageLoadContext;
use ccusage_core::{
    Diagnostics, MILLIS_PER_DAY, ReportWindow, Result, TimestampMs,
    cli::{SharedArgs, StatuslineArgs},
    sum_costs,
};

use crate::{
    blocks::{SessionBlock, active_session_block, chronological, starts_fresh_block},
    daily::{BlockEntry, BlockView, read_block_file},
    dedupe::dedupe_borrowed,
    paths::{
        claude_paths, containing_projects_root, projects_roots, read_statusline_files,
        usage_file_order, widen,
    },
};

const STATUSLINE_BLOCK_LOOKBACK_DAYS: [i64; 3] = [1, 7, 30];

pub(super) trait Observation: Sync {
    fn record(
        &self,
        file: &Path,
        root: Option<&Path>,
        meta: &Metadata,
        rows: &[BlockEntry],
    ) -> bool;
    fn complete(&self, files: &mut Vec<(PathBuf, Batch)>);
}

pub(super) enum Batch {
    Live(Vec<BlockEntry>),
    Archived(Vec<BlockEntry>),
}

impl Batch {
    pub(super) fn new(rows: Vec<BlockEntry>, archived: bool) -> Self {
        if archived {
            Self::Archived(rows)
        } else {
            Self::Live(rows)
        }
    }

    fn rows(&self) -> &[BlockEntry] {
        match self {
            Self::Live(rows) | Self::Archived(rows) => rows,
        }
    }
}

pub(super) fn windowed_costs(
    args: &StatuslineArgs,
    shared: &SharedArgs,
    today: &SharedArgs,
    now: TimestampMs,
    diagnostics: &Diagnostics,
    observe: Option<&dyn Observation>,
) -> Result<(f64, Option<SessionBlock>)> {
    let paths = claude_paths()?;
    let roots = projects_roots(&paths);
    let context = UsageLoadContext::new(shared);
    let read = |file: &PathBuf| {
        let root = containing_projects_root(file, &roots);
        let (rows, metadata) = read_block_file(
            file,
            root,
            context.window().timezone(),
            context.table(),
            diagnostics,
            BlockView::Window,
        );
        let archived = observe
            .zip(metadata.as_ref())
            .is_some_and(|(index, meta)| index.record(file, root, meta, &rows));
        Batch::new(rows, archived)
    };
    let initial = read_statusline_files(&roots, diagnostics, today, now, read);
    let mut files = initial.kept;
    let mut remaining = initial.pruned;
    let mut entries = deduplicated(&mut files, observe.filter(|_| remaining.is_empty()));
    let window = ReportWindow::from_shared(today);
    let today_cost = day_cost(&entries, &window);
    let session_ms = ccusage_core::cli::SessionLength::DEFAULT.as_millis();
    for days in STATUSLINE_BLOCK_LOOKBACK_DAYS {
        let wider = statusline_block_shared(args, shared, now, days);
        let window = ReportWindow::from_shared(&wider);
        let next = widen(
            &mut remaining,
            &roots,
            shared.single_thread,
            window.prune_before(now),
            read,
        );
        if !next.is_empty() {
            files.extend(next);
            entries = deduplicated(&mut files, observe.filter(|_| remaining.is_empty()));
        }
        let mut ordered = entries
            .iter()
            .copied()
            .filter(|entry| window.contains_entry_date(entry.details.date))
            .collect::<Vec<_>>();
        ccusage_core::sort::by_timestamp(&mut ordered, |entry| entry.key.timestamp);
        match statusline_block_anchor(
            ordered.iter().map(|entry| entry.key.timestamp),
            now,
            session_ms,
        ) {
            BlockAnchor::NoActiveBlock => return Ok((today_cost, None)),
            BlockAnchor::From(start) => {
                let first = ordered.partition_point(|entry| entry.key.timestamp < start);
                return Ok((today_cost, active_session_block(&ordered[first..], now)));
            }
            BlockAnchor::NeedsMoreHistory if !remaining.is_empty() => {}
            BlockAnchor::NeedsMoreHistory | BlockAnchor::NeedsFullHistory => break,
        }
    }
    if !remaining.is_empty() {
        files.extend(widen(
            &mut remaining,
            &roots,
            shared.single_thread,
            None,
            read,
        ));
        entries = deduplicated(&mut files, observe.filter(|_| remaining.is_empty()));
    }
    ccusage_core::sort::by_timestamp(&mut entries, |entry| entry.key.timestamp);
    Ok((today_cost, active_session_block(&entries, now)))
}

// NOTE(2026-12-25): A wider window can admit an earlier copy of a request. Replay files in their original order before filtering by date so the winner stays the same as a fresh scan.
fn deduplicated<'a>(
    files: &'a mut Vec<(PathBuf, Batch)>,
    complete: Option<&dyn Observation>,
) -> Vec<&'a BlockEntry> {
    if let Some(index) = complete {
        index.complete(files);
    }
    files.sort_by(|(left, _), (right, _)| usage_file_order(left, right));
    let count = files.iter().map(|(_, records)| records.rows().len()).sum();
    dedupe_borrowed(files.iter().map(|(_, records)| records.rows()), count).0
}

pub(super) fn day_cost(entries: &[&BlockEntry], window: &ReportWindow) -> f64 {
    sum_costs(
        entries
            .iter()
            .filter(|entry| window.contains_entry_date(entry.details.date))
            .map(|entry| entry.details.cost),
    )
}

pub(super) fn find_active_block(
    entries: Vec<BlockEntry>,
    now: TimestampMs,
) -> Option<SessionBlock> {
    active_session_block(&chronological(&entries), now)
}

#[derive(Debug, PartialEq)]
pub(super) enum BlockAnchor {
    NoActiveBlock,
    From(TimestampMs),
    NeedsMoreHistory,
    NeedsFullHistory,
}

pub(super) fn statusline_block_anchor(
    mut timestamps: impl DoubleEndedIterator<Item = TimestampMs>,
    now: TimestampMs,
    session_ms: i64,
) -> BlockAnchor {
    let Some(mut last) = timestamps.next_back() else {
        return BlockAnchor::NoActiveBlock;
    };
    if last > now {
        return BlockAnchor::NeedsFullHistory;
    }
    if now.duration_since(last) >= session_ms {
        return BlockAnchor::NoActiveBlock;
    }
    for previous in timestamps.rev() {
        if starts_fresh_block(previous, last, session_ms) {
            return BlockAnchor::From(last);
        }
        last = previous;
    }
    BlockAnchor::NeedsMoreHistory
}

pub(super) fn statusline_block_shared(
    args: &StatuslineArgs,
    shared: &SharedArgs,
    now: TimestampMs,
    lookback_days: i64,
) -> SharedArgs {
    let lookback =
        ccusage_core::cli::SessionLength::DEFAULT.as_millis() + lookback_days * MILLIS_PER_DAY;
    let since = ccusage_core::date_at(
        TimestampMs::from_millis(now.as_millis() - lookback),
        &ccusage_core::resolve_tz(args.timezone.as_ref()),
    )
    .into();
    SharedArgs {
        since: Some(since),
        timezone: args.timezone.clone(),
        ..shared.clone()
    }
}
