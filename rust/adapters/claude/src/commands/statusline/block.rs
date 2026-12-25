use std::path::PathBuf;

use ccusage_adapter_common::source::UsageLoadContext;
use ccusage_core::{
    Diagnostics, MILLIS_PER_DAY, ReportWindow, Result, TimestampMs,
    cli::{SharedArgs, StatuslineArgs},
    sum_costs,
};

use crate::{
    blocks::{SessionBlock, active_session_block, chronological, starts_fresh_block},
    daily::{BlockEntry, BlockView, read_block_file},
    dedupe::dedupe_ordered,
    paths::{
        claude_paths, containing_projects_root, projects_roots, read_remaining_since,
        read_usage_files_since, usage_file_order,
    },
};

const STATUSLINE_BLOCK_LOOKBACK_DAYS: [i64; 3] = [1, 7, 30];

pub(super) fn windowed_costs(
    args: &StatuslineArgs,
    shared: &SharedArgs,
    today: &SharedArgs,
    now: TimestampMs,
    diagnostics: &Diagnostics,
) -> Result<(f64, Option<SessionBlock>)> {
    let paths = claude_paths()?;
    let roots = projects_roots(&paths);
    let context = UsageLoadContext::new(shared);
    let read = |file: &PathBuf| {
        read_block_file(
            file,
            containing_projects_root(file, &roots),
            context.window().timezone(),
            context.table(),
            diagnostics,
            BlockView::Window,
        )
    };
    let initial = read_usage_files_since(&paths, None, diagnostics, today, now, read);
    let mut files = initial.kept;
    let mut remaining = initial.pruned;
    let mut entries = deduplicated(&mut files);
    let window = ReportWindow::from_shared(today);
    let today_cost = sum_costs(
        entries
            .iter()
            .filter(|entry| window.contains_entry_date(entry.details.date))
            .map(|entry| entry.details.cost),
    );
    let session_ms = ccusage_core::cli::SessionLength::DEFAULT.as_millis();
    for days in STATUSLINE_BLOCK_LOOKBACK_DAYS {
        let wider = statusline_block_shared(args, shared, now, days);
        let window = ReportWindow::from_shared(&wider);
        if !remaining.is_empty() {
            let next = read_remaining_since(
                remaining,
                &roots,
                shared.single_thread,
                window.prune_before(now),
                read,
            );
            remaining = next.pruned;
            if !next.kept.is_empty() {
                files.extend(next.kept);
                entries = deduplicated(&mut files);
            }
        }
        let mut ordered = entries
            .iter()
            .copied()
            .filter(|entry| window.contains_entry_date(entry.details.date))
            .collect::<Vec<_>>();
        ordered.sort_by_key(|entry| entry.key.timestamp);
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
        files
            .extend(read_remaining_since(remaining, &roots, shared.single_thread, None, read).kept);
        entries = deduplicated(&mut files);
    }
    entries.sort_by_key(|entry| entry.key.timestamp);
    Ok((today_cost, active_session_block(&entries, now)))
}

// NOTE(2026-12-25): A wider window can admit an earlier copy of a request. Replay files in their original order before filtering by date so the winner stays the same as a fresh scan.
fn deduplicated(files: &mut [(PathBuf, Vec<BlockEntry>)]) -> Vec<&BlockEntry> {
    files.sort_by(|(left, _), (right, _)| usage_file_order(left, right));
    let count = files.iter().map(|(_, records)| records.len()).sum();
    dedupe_ordered(files.iter().flat_map(|(_, records)| records), count).0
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
