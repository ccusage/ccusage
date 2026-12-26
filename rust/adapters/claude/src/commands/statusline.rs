use std::{
    collections::HashMap,
    io::{self, Read},
    path::Path,
};

use ccusage_core::{
    Context, Diagnostics, MILLIS_PER_MINUTE, ReportWindow, Result, TimestampMs,
    cli::{CostSource, ReportTimezone, SharedArgs, StatuslineArgs, VisualBurnRate},
    cli_error, format_currency, sum_costs,
};
use serde::Deserialize;

use crate::{
    blocks::format_remaining_time,
    daily::{BlockEntry, BlockView},
    load::read_block_entries,
};

#[cfg(unix)]
mod archive;
mod block;
mod cache;
mod context;
mod history;

use history::{History, Level};

use block::{find_active_block, windowed_costs};
use cache::CacheAccess;
use context::{calculate_context_tokens_from_transcript, format_statusline_context};

pub fn run_statusline(mut args: StatuslineArgs) -> Result<()> {
    let mut stdin = String::new();
    io::stdin().read_to_string(&mut stdin)?;
    if stdin.trim().is_empty() {
        return Err(cli_error("❌ No input provided"));
    }

    let hook: StatuslineHook =
        serde_json::from_str(stdin.trim()).context("Invalid input format")?;
    args.timezone.get_or_insert_with(ReportTimezone::local);
    let shared = statusline_shared(&args);
    let diagnostics = Diagnostics::new("claude");
    let now = shared.clock.now().into();
    let today = statusline_today_shared(&args, &shared, now);
    let key = args
        .cache
        .then(|| history::key(&hook, &args, &today))
        .flatten();
    let (history, update) = match cache::access(&hook, &args, &diagnostics, key, now) {
        CacheAccess::Reuse(history) => (history, None),
        CacheAccess::Render(mut update) => {
            let mut history = load_history(
                &hook,
                &args,
                &today,
                &shared,
                &diagnostics,
                now,
                update.as_mut(),
            );
            history.key = key;
            (Box::new(history), update)
        }
    };
    let statusline = render_statusline(&hook, &args, &shared, &history, now);
    let shown = ccusage_core::outln!("{statusline}");
    if let Some(update) = update {
        update.complete(statusline, Some(history), &diagnostics);
    }
    diagnostics.emit(args.debug);
    shown?;
    Ok(())
}

fn statusline_shared(args: &StatuslineArgs) -> SharedArgs {
    SharedArgs {
        clock: args.clock,
        offline: args.offline,
        color: args.color,
        mode: args.mode,
        timezone: args.timezone.clone(),
        debug: args.debug,
        pricing_overrides: args.pricing_overrides.clone(),
        ..SharedArgs::default()
    }
}

fn resolve_model_label<'a>(aliases: &'a HashMap<String, String>, display_name: &'a str) -> &'a str {
    aliases
        .get(display_name)
        .map(String::as_str)
        .unwrap_or(display_name)
}

// NOTE(2026-07-08, Claude Code 2.1.119, #1405): Claude Code omits effort for models without an effort setting. Keep the model label when the hook omits it.
fn format_model_segment(model_label: &str, effort: Option<&HookEffort>) -> String {
    match effort {
        Some(effort) if !effort.level.is_empty() => format!("{model_label} ({})", effort.level),
        _ => model_label.to_string(),
    }
}

enum Usage {
    Session(Vec<BlockEntry>),
    Window((f64, Option<crate::blocks::SessionBlock>)),
}

fn load_history(
    hook: &StatuslineHook,
    args: &StatuslineArgs,
    today: &SharedArgs,
    shared: &SharedArgs,
    diagnostics: &Diagnostics,
    now: TimestampMs,
    update: Option<&mut cache::CacheUpdate<'_>>,
) -> History {
    let session = history::needs_session(hook, args).then_some(hook.session_id.as_str());
    #[cfg(unix)]
    let cached = update
        .filter(|_| !args.debug && args.refresh_interval != 0)
        .and_then(|update| {
            archive::refresh(update, session, args, shared, today, now, diagnostics)
        });
    #[cfg(not(unix))]
    let cached = {
        let _ = update;
        None::<Usage>
    };
    let usage = cached.unwrap_or_else(|| {
        session
            .and_then(|id| {
                read_block_entries(shared, None, BlockView::Session(id), diagnostics).ok()
            })
            .map(Usage::Session)
            .unwrap_or_else(|| {
                Usage::Window(
                    windowed_costs(args, shared, today, now, diagnostics, None).unwrap_or_default(),
                )
            })
    });
    let (ccusage_cost, today_cost, active_block) = match usage {
        Usage::Session(entries) => {
            let window = ReportWindow::from_shared(today);
            let (since, until) = window.bounds_ms();
            let today_cost = sum_costs(
                entries
                    .iter()
                    .filter(|entry| {
                        let timestamp = entry.key.timestamp.as_millis();
                        since.is_none_or(|since| timestamp >= since)
                            && until.is_none_or(|until| timestamp < until)
                    })
                    .map(|entry| entry.details.cost),
            );
            let session_cost = format_currency(calculate_session_cost(&entries));
            (
                Some(session_cost),
                today_cost,
                find_active_block(entries, now),
            )
        }
        Usage::Window((today_cost, block)) => (None, today_cost, block),
    };
    let context = if hook.context_window.is_none() {
        calculate_context_tokens_from_transcript(
            Path::new(&hook.transcript_path),
            hook.model.id.as_deref(),
            shared,
        )
    } else {
        None
    };

    History {
        key: None,
        session: ccusage_cost,
        today: format_currency(today_cost),
        block: active_block.map(Into::into),
        context,
    }
}

fn render_statusline(
    hook: &StatuslineHook,
    args: &StatuslineArgs,
    shared: &SharedArgs,
    history: &History,
    now: TimestampMs,
) -> String {
    let cc_cost = hook
        .cost
        .as_ref()
        .map(|cost| format_currency(cost.total_cost_usd));
    let cc_cost = cc_cost.as_deref();
    let ccusage_cost = history.session.as_deref();
    let session_cost = match args.cost_source {
        CostSource::Cc => cc_cost,
        CostSource::Ccusage => ccusage_cost,
        CostSource::Auto => cc_cost.or(ccusage_cost),
        CostSource::Both => None,
    };

    let (block_info, burn_rate_info) = if let Some(block) = history.block.as_ref() {
        let remaining = TimestampMs::from_millis(block.end).duration_since(now) / MILLIS_PER_MINUTE;
        let mut burn = String::new();
        if let Some((rate, level)) = &block.burn {
            let mut segments = vec![format!("{rate}/hr")];
            let status = match level {
                Level::Normal => ("🟢", "Normal"),
                Level::Moderate => ("⚠️", "Moderate"),
                Level::High => ("🚨", "High"),
            };
            if matches!(
                args.visual_burn_rate,
                VisualBurnRate::Emoji | VisualBurnRate::EmojiText
            ) {
                segments.push(status.0.to_string());
            }
            if matches!(
                args.visual_burn_rate,
                VisualBurnRate::Text | VisualBurnRate::EmojiText
            ) {
                segments.push(format!("({})", status.1));
            }
            burn = format!(" | 🔥 {}", segments.join(" "));
        }
        (
            format!(
                "{} block ({})",
                block.cost,
                format_remaining_time(remaining)
            ),
            burn,
        )
    } else {
        ("No active block".to_string(), String::new())
    };

    let context_info = hook
        .context_window
        .as_ref()
        .or(history.context.as_ref())
        .map(|context| {
            format_statusline_context(
                context.total_input_tokens,
                context.context_window_size,
                args,
                shared,
            )
        });

    let session_display = if args.cost_source == CostSource::Both {
        format!(
            "({} cc / {} ccusage)",
            cc_cost.unwrap_or("N/A"),
            ccusage_cost.unwrap_or("N/A")
        )
    } else {
        session_cost.unwrap_or("N/A").to_owned()
    };

    let model_label = resolve_model_label(&args.model_label_aliases, &hook.model.display_name);
    let model_segment = format_model_segment(model_label, hook.effort.as_ref());

    format!(
        "🤖 {} | 💰 {} session / {} today / {}{} | 🧠 {}",
        model_segment,
        session_display,
        history.today,
        block_info,
        burn_rate_info,
        context_info.unwrap_or_else(|| "N/A".to_string())
    )
}

fn statusline_today_shared(
    args: &StatuslineArgs,
    shared: &SharedArgs,
    now: TimestampMs,
) -> SharedArgs {
    let today =
        ccusage_core::date_at(now, &ccusage_core::resolve_tz(args.timezone.as_ref())).into();
    SharedArgs {
        since: Some(today),
        until: Some(today),
        timezone: args.timezone.clone(),
        ..shared.clone()
    }
}

fn calculate_session_cost(entries: &[BlockEntry]) -> f64 {
    sum_costs(
        entries
            .iter()
            .filter(|entry| entry.details.in_session)
            .map(|entry| entry.details.cost),
    )
}

#[derive(Debug, Deserialize)]
struct StatuslineHook {
    session_id: String,
    transcript_path: String,
    model: HookModel,
    cost: Option<HookCost>,
    context_window: Option<HookContext>,
    effort: Option<HookEffort>,
}

#[derive(Debug, Deserialize)]
struct HookModel {
    id: Option<String>,
    display_name: String,
}

#[derive(Debug, Deserialize)]
struct HookEffort {
    level: String,
}

#[derive(Debug, Deserialize)]
struct HookCost {
    total_cost_usd: f64,
}

#[derive(Debug, Deserialize, Eq, PartialEq, serde::Serialize)]
struct HookContext {
    total_input_tokens: u64,
    context_window_size: u64,
}

#[cfg(test)]
mod tests;
