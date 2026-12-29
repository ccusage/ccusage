use ccusage_core::cli::SessionLength;
use std::num::NonZeroU64;

use ccusage_core::{
    ReportWindow, Result, TimestampMs, TokenCounts, cli::SortOrder, cli_error, fast::FxHashSet,
    format_rfc3339_millis, json_float, model_aliases,
};
use serde_json::{Value, json};

use crate::daily::BlockEntry;

mod projection;
mod table;
mod time;
mod window;

pub(crate) use projection::calculate_burn_rate;
use projection::{limit_status, project_block_usage};
pub(crate) use table::{print_active_block_detail, print_blocks_table};
pub(crate) use time::format_remaining_time;
use window::{Window, block_window, gap_start};

#[derive(Debug, Clone)]
pub(crate) struct SessionBlock {
    id: String,
    pub(crate) start_time: TimestampMs,
    pub(crate) end_time: TimestampMs,
    actual_end_time: Option<TimestampMs>,
    pub(crate) is_active: bool,
    pub(crate) is_gap: bool,
    first_entry_time: Option<TimestampMs>,
    entry_count: usize,
    pub(crate) token_counts: TokenCounts,
    pub(crate) cost_usd: f64,
    models: Vec<String>,
    usage_limit_reset_time: Option<TimestampMs>,
}

pub(crate) fn chronological(entries: &[BlockEntry]) -> Vec<&BlockEntry> {
    let mut ordered = entries.iter().collect::<Vec<_>>();
    ccusage_core::sort::by_timestamp(&mut ordered, |entry| entry.key.timestamp);
    ordered
}

pub(crate) fn identify_session_blocks(
    entries: &[BlockEntry],
    session_duration: SessionLength,
    now: TimestampMs,
) -> Result<Vec<SessionBlock>> {
    collect_blocks(&chronological(entries), session_duration, now, Scope::All)
}

pub(crate) fn active_session_block(
    entries: &[&BlockEntry],
    now: TimestampMs,
) -> Option<SessionBlock> {
    collect_blocks(entries, SessionLength::DEFAULT, now, Scope::Active)
        .ok()?
        .pop()
        .filter(|block| block.is_active)
}

enum Scope {
    All,
    Active,
}

fn collect_blocks(
    ordered: &[&BlockEntry],
    session_duration: SessionLength,
    now: TimestampMs,
    scope: Scope,
) -> Result<Vec<SessionBlock>> {
    let session_duration = session_duration.as_millis();
    let Some(first) = ordered.first() else {
        return Ok(Vec::new());
    };
    let window_for = |timestamp: TimestampMs, previous_end| {
        block_window(
            timestamp.floor_to_hour().as_millis(),
            timestamp.as_millis(),
            session_duration,
            now.as_millis(),
            previous_end,
            jiff::Timestamp::MAX.as_millisecond(),
        )
        .ok_or_else(|| {
            cli_error(format!(
                "Entry {} and session length {session_duration} ms put the block end outside the supported timestamp range",
                format_rfc3339_millis(timestamp),
            ))
        })
    };
    let mut blocks = Vec::new();
    let mut last = first.key.timestamp;
    let mut window = window_for(last, None)?;
    let mut start = 0;
    for (index, entry) in ordered.iter().enumerate().skip(1) {
        let next = entry.key.timestamp;
        if next.as_millis() > window.end {
            let previous_end = window.end;
            match scope {
                Scope::Active if next > now => {
                    blocks.push(create_block(window, &ordered[start..index]));
                    return Ok(blocks);
                }
                Scope::Active => {}
                Scope::All => {
                    blocks.push(create_block(window, &ordered[start..index]));
                    if let Some(start) =
                        gap_start(last.as_millis(), next.as_millis(), session_duration)
                    {
                        blocks.push(create_gap_block(TimestampMs::from_millis(start), next));
                    }
                }
            }
            window = window_for(next, Some(previous_end))?;
            start = index;
        }
        last = next;
    }
    blocks.push(create_block(window, &ordered[start..]));
    Ok(blocks)
}

pub(crate) fn starts_fresh_block(prev: TimestampMs, next: TimestampMs, session_ms: i64) -> bool {
    gap_start(prev.as_millis(), next.as_millis(), session_ms).is_some()
}

fn create_block(window: Window, entries: &[&BlockEntry]) -> SessionBlock {
    let start = TimestampMs::from_millis(window.start);
    let actual_end = entries.last().map(|entry| entry.key.timestamp);
    let mut token_counts = TokenCounts::default();
    let mut cost = 0.0;
    let mut models = Vec::new();
    let mut seen_models = FxHashSet::default();
    let mut previous_model = None;
    let mut usage_limit_reset_time = None;
    for entry in entries {
        token_counts.add_usage(entry.usage);
        cost += entry.details.cost;
        if let Some(model) = entry.model.as_deref()
            && previous_model != Some(model)
        {
            previous_model = Some(model);
            let resolved = model_aliases::resolve_model_name(model);
            if seen_models.insert(resolved.clone()) {
                models.push(resolved.into_owned());
            }
        }
        usage_limit_reset_time = usage_limit_reset_time.or(entry.details.usage_limit_reset_time);
    }
    SessionBlock {
        id: format_rfc3339_millis(start),
        start_time: start,
        end_time: TimestampMs::from_millis(window.end),
        actual_end_time: actual_end,
        is_active: window.active,
        is_gap: false,
        entry_count: entries.len(),
        first_entry_time: entries.first().map(|entry| entry.key.timestamp),
        token_counts,
        cost_usd: cost,
        models,
        usage_limit_reset_time,
    }
}

fn create_gap_block(start: TimestampMs, next: TimestampMs) -> SessionBlock {
    SessionBlock {
        id: format!("gap-{}", format_rfc3339_millis(start)),
        start_time: start,
        end_time: next,
        actual_end_time: None,
        is_active: false,
        is_gap: true,
        entry_count: 0,
        first_entry_time: None,
        token_counts: TokenCounts::default(),
        cost_usd: 0.0,
        models: Vec::new(),
        usage_limit_reset_time: None,
    }
}

pub(crate) fn filter_blocks_by_date(blocks: &mut Vec<SessionBlock>, window: &ReportWindow) {
    if !window.is_unbounded() {
        blocks.retain(|block| window.contains_timestamp(block.start_time));
    }
}

pub(crate) fn sort_blocks(blocks: &mut [SessionBlock], order: &SortOrder) {
    blocks.sort_by_key(|block| block.start_time);
    if *order == SortOrder::Desc {
        blocks.reverse();
    }
}

pub(crate) fn block_json(
    block: &SessionBlock,
    token_limit: Option<NonZeroU64>,
    now: TimestampMs,
) -> Value {
    let burn_rate = if block.is_active {
        calculate_burn_rate(block)
    } else {
        None
    };
    let projection = if block.is_active {
        project_block_usage(block, now)
    } else {
        None
    };
    let token_limit_status = projection.and_then(|projection| {
        let limit = token_limit?;
        let status = limit_status(projection.total_tokens, limit);
        let limit = limit.get();
        let percent = projection.total_tokens as f64 / limit as f64 * 100.0;
        Some(json!({
            "limit": limit,
            "projectedUsage": projection.total_tokens,
            "percentUsed": percent,
            "status": status,
        }))
    });
    let mut value = json!({
        "id": block.id,
        "startTime": format_rfc3339_millis(block.start_time),
        "endTime": format_rfc3339_millis(block.end_time),
        "actualEndTime": block.actual_end_time.map(format_rfc3339_millis),
        "isActive": block.is_active,
        "isGap": block.is_gap,
        "entries": block.entry_count,
        "tokenCounts": {
            "inputTokens": block.token_counts.input_tokens,
            "outputTokens": block.token_counts.output_tokens,
            "cacheCreationInputTokens": block.token_counts.cache_creation_tokens,
            "cacheReadInputTokens": block.token_counts.cache_read_tokens,
        },
        "totalTokens": block.token_counts.total(),
        "costUSD": json_float(block.cost_usd),
        "models": block.models,
        "burnRate": burn_rate,
        "projection": projection,
    });
    if let Some(status) = token_limit_status {
        value["tokenLimitStatus"] = status;
    }
    if let Some(reset_time) = block.usage_limit_reset_time {
        value["usageLimitResetTime"] = json!(format_rfc3339_millis(reset_time));
    }
    value
}

#[cfg(test)]
mod tests;
