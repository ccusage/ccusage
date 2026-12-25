use std::num::NonZeroU64;

use ccusage_core::{MILLIS_PER_MINUTE, TimestampMs};
use serde::Serialize;

use super::SessionBlock;

mod counts;
pub(super) use counts::LimitStatus;

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BurnRate {
    pub(super) tokens_per_minute: f64,
    pub(crate) tokens_per_minute_for_indicator: f64,
    pub(crate) cost_per_hour: f64,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Projection {
    pub(super) total_tokens: u64,
    pub(super) total_cost: f64,
    remaining_minutes: u64,
}

pub(crate) fn calculate_burn_rate(block: &SessionBlock) -> Option<BurnRate> {
    rate_and_elapsed(block).map(|(rate, _)| rate)
}

fn rate_and_elapsed(block: &SessionBlock) -> Option<(BurnRate, i64)> {
    if block.is_gap {
        return None;
    }
    let first = block.entries.first()?.timestamp;
    let last = block.entries.last()?.timestamp;
    let elapsed = last.duration_since(first);
    if elapsed <= 0 {
        return None;
    }
    let duration_minutes = elapsed as f64 / MILLIS_PER_MINUTE as f64;
    let total_tokens = block.token_counts.total() as f64;
    let non_cache = block
        .token_counts
        .input_tokens
        .saturating_add(block.token_counts.output_tokens) as f64;
    let rate = BurnRate {
        tokens_per_minute: total_tokens / duration_minutes,
        tokens_per_minute_for_indicator: non_cache / duration_minutes,
        cost_per_hour: block.cost_usd / duration_minutes * 60.0,
    };
    Some((rate, elapsed))
}

pub(super) fn project_block_usage(block: &SessionBlock, now: TimestampMs) -> Option<Projection> {
    if !block.is_active {
        return None;
    }
    let (burn, elapsed) = rate_and_elapsed(block)?;
    let (total_tokens, remaining_minutes) = counts::project_tokens(
        block.token_counts.total(),
        elapsed,
        block.end_time.duration_since(now),
    )?;
    let total_cost = block.cost_usd + (burn.cost_per_hour / 60.0) * remaining_minutes as f64;
    Some(Projection {
        total_tokens,
        total_cost: (total_cost * 100.0).round() / 100.0,
        remaining_minutes,
    })
}

pub(super) const fn limit_status(projected: u64, limit: NonZeroU64) -> LimitStatus {
    counts::classify_limit(projected, limit.get())
}
