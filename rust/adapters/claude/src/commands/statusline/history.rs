use ccusage_core::{
    ReportWindow, TimestampMs,
    cli::{CostSource, SharedArgs, StatuslineArgs},
    format_currency,
};
use serde::{Deserialize, Serialize};

use super::{HookContext, StatuslineHook};
use crate::blocks::{SessionBlock, calculate_burn_rate};

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct History {
    pub key: Option<[u8; 32]>,
    pub session: Option<String>,
    pub today: String,
    pub block: Option<Block>,
    pub context: Option<HookContext>,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct Block {
    pub end: i64,
    pub cost: String,
    pub burn: Option<(String, Level)>,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) enum Level {
    Normal,
    Moderate,
    High,
}

impl From<SessionBlock> for Block {
    fn from(block: SessionBlock) -> Self {
        Self {
            end: block.end_time.as_millis(),
            cost: format_currency(block.cost_usd),
            burn: calculate_burn_rate(&block).map(|rate| {
                let level = if rate.tokens_per_minute_for_indicator < 2000.0 {
                    Level::Normal
                } else if rate.tokens_per_minute_for_indicator < 5000.0 {
                    Level::Moderate
                } else {
                    Level::High
                };
                (format_currency(rate.cost_per_hour), level)
            }),
        }
    }
}

pub(super) fn needs_session(hook: &StatuslineHook, args: &StatuslineArgs) -> bool {
    matches!(args.cost_source, CostSource::Ccusage | CostSource::Both)
        || (args.cost_source == CostSource::Auto && hook.cost.is_none())
}

impl History {
    pub(super) fn reusable(&self, key: &[u8; 32], now: TimestampMs) -> bool {
        self.key == Some(*key) && self.block.as_ref().is_none_or(|b| now.as_millis() < b.end)
    }
}

pub(super) fn roots() -> Option<Vec<Vec<u8>>> {
    ccusage_core::cli::home::claude_config_dirs()
        .into_dirs()
        .into_iter()
        .map(|dir| std::path::absolute(dir).map(|path| path.into_os_string().into_encoded_bytes()))
        .collect::<std::io::Result<Vec<_>>>()
        .ok()
}

pub(super) fn key(
    hook: &StatuslineHook,
    args: &StatuslineArgs,
    today: &SharedArgs,
) -> Option<[u8; 32]> {
    // NOTE(2026-12-26): Hook fields can change between writes. Only the transcript fallback depends on model identity. Digest the inputs to avoid storing raw model IDs, roots or custom rates.
    let fallback = hook
        .context_window
        .is_none()
        .then_some(hook.model.id.as_deref());
    let input = serde_json::to_vec(&(
        &hook.session_id,
        roots()?,
        ReportWindow::from_shared(today).bounds_ms(),
        args.offline,
        args.mode,
        needs_session(hook, args),
        hook.context_window.is_none(),
        fallback.flatten(),
        &args.pricing_overrides,
    ))
    .ok()?;
    ring::digest::digest(&ring::digest::SHA256, &input)
        .as_ref()
        .try_into()
        .ok()
}
