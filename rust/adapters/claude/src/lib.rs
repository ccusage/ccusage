use ccusage_adapter_common::source::UsageLoadContext;
use ccusage_core::{
    Diagnostics, ModelBreakdown, ReportWindow, Result, Speed, TimestampMs, TokenCounts,
    TokenUsageRaw, UsageSummary, cli, cli_error, cost, date_at, fast, model_aliases,
    parse_ts_timestamp, pricing,
};

mod advisor;
mod blocks;
mod commands;
mod daily;
mod dedupe;
mod diagnostics;
mod load;
mod mirror_claims;
mod paths;
mod source;
mod usage_wire;

pub use commands::{run_report, run_statusline};
pub use load::load_entries;
pub use source::SOURCE;

use advisor::AdvisorUsages;
use load::{
    MainThreadSessions, load_daily_summaries_with_detection_progress,
    load_daily_summaries_with_diagnostics, load_entries_since_with_report_diagnostics,
    main_thread_sessions, retain_copied_entries,
};
#[cfg(test)]
use load::{load_daily_summaries, load_entries_since};
use usage_wire::{GuardedUsage, IteratedTokenUsage, Nullable, Rejection, non_null, nullable};

pub(crate) use paths::{
    claude_paths, containing_projects_root, extract_session_parts, projects_roots,
    read_usage_files_since, visit_usage_files,
};

#[cfg(test)]
use load::{ClaudeEntry, load_windowed_entries};

#[cfg(test)]
mod tests;
