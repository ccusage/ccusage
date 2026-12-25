use ccusage_core::{
    Diagnostics, MILLIS_PER_DAY, TimestampMs,
    cli::{SharedArgs, StatuslineArgs},
};

use crate::{
    blocks::{SessionBlock, active_session_block, chronological, starts_fresh_block},
    daily::BlockEntry,
    load::read_block_entries,
};

const STATUSLINE_BLOCK_LOOKBACK_DAYS: [i64; 3] = [1, 7, 30];

pub(super) fn load_statusline_active_block(
    args: &StatuslineArgs,
    shared: &SharedArgs,
    now: TimestampMs,
    diagnostics: &Diagnostics,
    hook_session: &str,
) -> Option<SessionBlock> {
    let session_ms = ccusage_core::cli::SessionLength::DEFAULT.as_millis();
    for lookback_days in STATUSLINE_BLOCK_LOOKBACK_DAYS {
        let window_shared = statusline_block_shared(args, shared, now, lookback_days);
        let entries =
            read_block_entries(&window_shared, None, Some(hook_session), diagnostics).ok()?;
        let ordered = chronological(&entries);
        let timestamps = ordered.iter().map(|entry| entry.key.timestamp);
        match statusline_block_anchor(timestamps, now, session_ms) {
            BlockAnchor::NoActiveBlock => return None,
            BlockAnchor::From(start) => {
                let first = ordered.partition_point(|entry| entry.key.timestamp < start);
                return active_session_block(&ordered[first..], now);
            }
            BlockAnchor::NeedsMoreHistory => {}
            BlockAnchor::NeedsFullHistory => break,
        }
    }
    find_active_block(
        read_block_entries(shared, None, Some(hook_session), diagnostics).ok()?,
        now,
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
