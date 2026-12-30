use ccusage_core::{
    DEFAULT_RECENT_DAYS, MILLIS_PER_DAY, ReportWindow, Result, SessionAccumulator, TimestampMs,
    UsageSummary,
    cli::{
        AgentReportKind, BlocksArgs, ClaudeReport, DailyArgs, SessionArgs, SharedArgs, SortOrder,
    },
    json_output, print_scan_footer, print_usage_table, report_with_totals, sort_report_rows,
    summary::{Bucket, summarize_bucket, summarize_by_day},
    summary_period, totals_json,
};
use serde_json::{Value, json};

use crate::{
    blocks::{
        block_json, filter_blocks_by_date, identify_session_blocks, print_active_block_detail,
        print_blocks_table, sort_blocks,
    },
    daily::session::load_session_rows_with_diagnostics,
    load::load_block_entries_with_diagnostics,
    load_daily_summaries_with_diagnostics, load_entries_since_with_report_diagnostics,
};

mod json;

use json::{group_project_output, session_summary_json, summary_json};

pub fn run_report(report: ClaudeReport, project: Option<&str>) -> Result<()> {
    match report {
        ClaudeReport::Daily(args) => run_daily(args, project),
        ClaudeReport::Monthly(shared) => run_bucket(shared, Bucket::Monthly, project),
        ClaudeReport::Weekly(args) => {
            run_bucket(args.shared, Bucket::Weekly(args.start_of_week), project)
        }
        ClaudeReport::Session(args) => run_session(args, project),
        ClaudeReport::Blocks(args) => run_blocks(args, project),
    }
}

fn run_daily(args: DailyArgs, project: Option<&str>) -> Result<()> {
    let shared = args.shared.clone();
    let (mut rows, diagnostics) = load_daily_summaries_with_diagnostics(
        &shared,
        project,
        args.instances || project.is_some(),
    )?;
    sort_report_rows(
        &mut rows,
        AgentReportKind::Daily,
        shared.order,
        |row| row.date.as_deref().unwrap_or_default(),
        |row| row.total_cost,
    );

    if let Some(json) = json_output(&shared) {
        if args.instances && rows.iter().any(|row| row.project.is_some()) {
            let output =
                report_with_totals("projects", group_project_output(&rows), totals_json(&rows));
            json.print(output)?;
        } else {
            let output = report_with_totals(
                "daily",
                Value::Array(rows.iter().map(summary_json).collect()),
                totals_json(&rows),
            );
            json.print(output)?;
        }
        return Ok(());
    }

    print_usage_table(
        "Claude Code Token Usage Report - Daily",
        "Date",
        &rows,
        &shared,
        args.instances,
        args.project_aliases.as_deref(),
    )?;
    print_scan_footer(&shared, "Claude", &diagnostics);
    Ok(())
}

fn run_bucket(shared: SharedArgs, bucket: Bucket, project: Option<&str>) -> Result<()> {
    // NOTE(2026-12-25): The compact reader skips scan statistics. Keep the full loader so --debug reports file and deduplication counts.
    let (mut daily, diagnostics) = if shared.debug {
        let (entries, diagnostics) = load_entries_since_with_report_diagnostics(&shared, project)?;
        let entries = entries
            .into_iter()
            .map(|entry| entry.entry)
            .collect::<Vec<_>>();
        (summarize_by_day(&entries)?, diagnostics)
    } else {
        load_daily_summaries_with_diagnostics(&shared, project, false)?
    };
    sort_report_rows(
        &mut daily,
        AgentReportKind::Daily,
        shared.order,
        |row| row.date.as_deref().unwrap_or_default(),
        |row| row.total_cost,
    );

    let mut buckets = summarize_bucket(&daily, bucket);
    let (kind, period): (_, fn(&UsageSummary) -> &str) = match bucket {
        Bucket::Monthly => (AgentReportKind::Monthly, |row| {
            row.month.as_deref().unwrap_or_default()
        }),
        Bucket::Weekly(_) => (AgentReportKind::Weekly, |row| {
            row.week.as_deref().unwrap_or_default()
        }),
    };
    sort_report_rows(&mut buckets, kind, shared.order, period, |row| {
        row.total_cost
    });

    if let Some(json) = json_output(&shared) {
        let key = match bucket {
            Bucket::Monthly => "monthly",
            Bucket::Weekly(_) => "weekly",
        };
        let output = report_with_totals(
            key,
            Value::Array(buckets.iter().map(summary_json).collect()),
            totals_json(&buckets),
        );
        json.print(output)?;
        return Ok(());
    }

    let (title, col) = match bucket {
        Bucket::Monthly => ("Claude Code Token Usage Report - Monthly", "Month"),
        Bucket::Weekly(_) => ("Claude Code Token Usage Report - Weekly", "Week"),
    };
    print_usage_table(title, col, &buckets, &shared, false, None)?;
    print_scan_footer(&shared, "Claude", &diagnostics);
    Ok(())
}

fn run_session(args: SessionArgs, project: Option<&str>) -> Result<()> {
    let shared = args.shared.clone();
    if let Some(id) = args.id {
        return run_session_id(&id, &shared);
    }

    let (mut rows, diagnostics) = load_session_rows_with_diagnostics(&shared, project)?;
    rows.retain(|row| {
        row.input_tokens > 0
            || row.output_tokens > 0
            || row.cache_creation_tokens > 0
            || row.cache_read_tokens > 0
    });
    sort_report_rows(
        &mut rows,
        AgentReportKind::Session,
        shared.order,
        summary_period,
        |row| row.total_cost,
    );

    if let Some(json) = json_output(&shared) {
        let output = report_with_totals(
            "sessions",
            Value::Array(rows.iter().map(session_summary_json).collect()),
            totals_json(&rows),
        );
        json.print(output)?;
        return Ok(());
    }

    print_usage_table(
        "Claude Code Token Usage Report - By Session",
        "Session",
        &rows,
        &shared,
        false,
        None,
    )?;
    print_scan_footer(&shared, "Claude", &diagnostics);
    Ok(())
}

fn run_session_id(id: &str, shared: &SharedArgs) -> Result<()> {
    let (mut entries, diagnostics) = load_entries_since_with_report_diagnostics(shared, None)?;
    entries.retain(|entry| {
        entry.recorded_session_id.as_deref() == Some(id) || entry.session_id.as_ref() == id
    });
    let mut session_entries = entries.iter().collect::<Vec<_>>();
    ccusage_core::sort::by_timestamp(&mut session_entries, |entry| entry.timestamp);

    if session_entries.is_empty() {
        if let Some(json) = json_output(shared) {
            json.print(serde_json::Value::Null)?;
        } else {
            ccusage_core::errln!("No session found with ID: {id}");
            print_scan_footer(shared, "Claude", &diagnostics);
        }
        return Ok(());
    }

    let mut session = SessionAccumulator::default();
    for &entry in &session_entries {
        session.add_entry(entry);
    }
    let mut summary = session.into_summary()?;
    summary.session_id = Some(id.to_string());

    if let Some(json) = json_output(shared) {
        if shared.requested_order() == Some(SortOrder::Desc) {
            // NOTE(2026-11-21): The entries are already sorted ascending. Flipping each equal-timestamp run back keeps ties in the order a stable descending sort gives.
            session_entries.reverse();
            for run in session_entries.chunk_by_mut(|left, right| left.timestamp == right.timestamp)
            {
                run.reverse();
            }
        }
        let mut output = json!({
            "sessionId": id,
            "totalCost": summary.total_cost,
            "totalTokens": summary.total_tokens(),
            "modelsUsed": summary.models_used,
            "modelBreakdowns": summary.model_breakdowns,
        });
        output["entries"] = Value::Array(
            session_entries
                .iter()
                .map(|entry| {
                    json!({
                        "timestamp": entry.source_timestamp,
                        "inputTokens": entry.usage.input_tokens,
                        "outputTokens": entry.usage.output_tokens,
                        "cacheCreationTokens": entry.usage.cache_creation_input_tokens,
                        "cacheReadTokens": entry.usage.cache_read_input_tokens,
                        "model": entry.original_model.as_deref().unwrap_or("unknown"),
                        "costUSD": entry.recorded_cost.unwrap_or(0.0),
                    })
                })
                .collect(),
        );
        json.print(output)?;
        return Ok(());
    }

    print_usage_table(
        &format!("Claude Code Session Usage - {id}"),
        "Session",
        &[summary],
        shared,
        false,
        None,
    )?;
    print_scan_footer(shared, "Claude", &diagnostics);
    Ok(())
}

fn run_blocks(args: BlocksArgs, project: Option<&str>) -> Result<()> {
    let session_duration = args.session_length;
    let shared = args.shared.clone();
    let now = shared.clock.now().into();
    let (entries, diagnostics) = load_block_entries_with_diagnostics(&shared, project)?;
    let mut blocks = identify_session_blocks(&entries, session_duration, now)?;
    let window = ReportWindow::from_shared(&shared);
    filter_blocks_by_date(&mut blocks, &window);
    sort_blocks(&mut blocks, &shared.order.unwrap_or_default());

    if args.recent {
        let cutoff = now
            .checked_sub_millis(DEFAULT_RECENT_DAYS * MILLIS_PER_DAY)
            .unwrap_or(TimestampMs::UNIX_EPOCH);
        blocks.retain(|block| block.start_time >= cutoff || block.is_active);
    }

    if args.active {
        blocks.retain(|block| block.is_active);
    }

    let max_tokens = blocks
        .iter()
        .filter(|block| !block.is_gap && !block.is_active)
        .map(|block| block.token_counts.total())
        .max()
        .unwrap_or(0);

    let token_limit = args
        .token_limit
        .unwrap_or(ccusage_core::cli::TokenLimit::Max)
        .resolve(max_tokens);
    if let Some(json) = json_output(&shared) {
        let mut output = json!({});
        output["blocks"] = Value::Array(
            blocks
                .iter()
                .map(|block| block_json(block, args.token_limit.and(token_limit), now))
                .collect(),
        );
        json.print(output)?;
        return Ok(());
    }

    if args.active && blocks.is_empty() {
        ccusage_core::outln!("No active session block found.")?;
        print_scan_footer(&shared, "Claude", &diagnostics);
        return Ok(());
    }
    if args.active && blocks.len() == 1 {
        print_active_block_detail(&blocks[0], token_limit, &shared, now, window.timezone())?;
        print_scan_footer(&shared, "Claude", &diagnostics);
        return Ok(());
    }
    print_blocks_table(&blocks, token_limit, &shared, now, window.timezone())?;
    print_scan_footer(&shared, "Claude", &diagnostics);
    Ok(())
}

#[cfg(test)]
mod tests {
    use ccusage_core::cli::CostMode;
    use ccusage_test_support::{Environment, fs_fixture};

    use super::*;

    #[test]
    fn claude_session_totals_only_include_entries_inside_date_window() {
        let rows = claude_session_rows(
            &[
                r#"{"timestamp":"2026-08-12T12:00:00.000Z","sessionId":"session-a","requestId":"request-old","costUSD":1.25,"message":{"id":"message-old","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2}}}"#,
                r#"{"timestamp":"2026-08-13T12:00:00.000Z","sessionId":"session-a","requestId":"request-new","costUSD":2.5,"message":{"id":"message-new","model":"claude-sonnet-4-20250514","usage":{"input_tokens":30,"output_tokens":4}}}"#,
            ]
            .join("\n"),
            SharedArgs {
                mode: CostMode::Display,
                since: Some("20260813".parse().unwrap()),
                timezone: Some(ccusage_core::cli::ReportTimezone::UTC),
                ..SharedArgs::default()
            },
        );

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].input_tokens, 30);
        assert_eq!(rows[0].output_tokens, 4);
        assert_eq!(rows[0].total_tokens(), 34);
        assert_eq!(rows[0].total_cost, 2.5);
    }

    #[test]
    fn claude_session_until_includes_the_boundary_date() {
        let rows = claude_session_rows(
            r#"{"timestamp":"2026-08-14T09:38:56.467Z","sessionId":"session-a","requestId":"request-boundary","costUSD":3.75,"message":{"id":"message-boundary","model":"claude-sonnet-4-20250514","usage":{"input_tokens":40,"output_tokens":5}}}"#,
            SharedArgs {
                mode: CostMode::Display,
                until: Some("20260814".parse().unwrap()),
                timezone: Some(ccusage_core::cli::ReportTimezone::UTC),
                ..SharedArgs::default()
            },
        );

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].total_tokens(), 45);
        assert_eq!(rows[0].total_cost, 3.75);
    }

    #[test]
    fn claude_session_date_window_uses_requested_timezone() {
        let rows = claude_session_rows(
            r#"{"timestamp":"2026-08-14T23:30:00.000Z","sessionId":"session-a","requestId":"request-timezone","costUSD":4.5,"message":{"id":"message-timezone","model":"claude-sonnet-4-20250514","usage":{"input_tokens":50,"output_tokens":6}}}"#,
            SharedArgs {
                mode: CostMode::Display,
                since: Some("20260815".parse().unwrap()),
                timezone: Some("Asia/Tokyo".parse().unwrap()),
                ..SharedArgs::default()
            },
        );

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].total_tokens(), 56);
        assert_eq!(rows[0].total_cost, 4.5);
    }

    fn claude_session_rows(log: &str, shared: SharedArgs) -> Vec<UsageSummary> {
        let fixture = fs_fixture!({
            "projects/project-a/session-a/chat.jsonl": log,
        });
        Environment::with_var("CLAUDE_CONFIG_DIR", fixture.root())
            .run(|| crate::daily::session::load_session_rows(&shared, None).unwrap())
    }

    #[test]
    fn claude_session_calculate_uses_each_deepseek_v4_event_timestamp() {
        ccusage_test_support::install_pricing_snapshots();
        let rows = claude_session_rows(
            &[
                r#"{"timestamp":"2026-08-15T23:59:59.000Z","sessionId":"session-a","requestId":"request-old","message":{"id":"message-old","model":"deepseek-v4-flash","usage":{"input_tokens":1000000,"output_tokens":0}}}"#,
                r#"{"timestamp":"2026-08-17T01:00:00.000Z","sessionId":"session-a","requestId":"request-peak","message":{"id":"message-peak","model":"deepseek-v4-pro","usage":{"input_tokens":1000000,"output_tokens":0}}}"#,
            ]
            .join("\n"),
            SharedArgs {
                mode: CostMode::Calculate,
                offline: true,
                timezone: Some(ccusage_core::cli::ReportTimezone::UTC),
                ..SharedArgs::default()
            },
        );

        assert_eq!(rows.len(), 1);
        assert!((rows[0].total_cost - 1.46).abs() < 1e-9);
    }
}
