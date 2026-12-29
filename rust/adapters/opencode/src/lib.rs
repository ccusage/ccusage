use ccusage_adapter_common::filter_loaded_entries_by_date;
use ccusage_core::{
    LoadedEntry, Result, TimestampMs, TokenUsageRaw, UsageSummary, cli, cost, date_at,
    date_range_bounds_ms, debug_log, json_output, pricing, progress, sort_report_rows,
    stored_cost_for_mode, summary_period,
};

mod loader;
mod parser;
mod paths;
mod report;
mod source;

pub use loader::{LinkedEntry, load_entries_with_native_sessions};
pub use report::report_json;
pub(crate) use report::summarize_entries;
pub use source::SOURCE;

use ccusage_core::cli::AgentCommandArgs;

pub(crate) fn has_data() -> bool {
    paths::paths().is_ok_and(|paths| paths.iter().any(|path| loader::has_source(path)))
}

/// Prints the OpenCode report for already loaded entries.
pub fn print_report(args: &AgentCommandArgs, mut entries: Vec<LoadedEntry>) -> Result<()> {
    let kind = args.kind;
    let shared = &args.shared;
    filter_loaded_entries_by_date(&mut entries, shared);
    let mut rows = summarize_entries(&entries, kind, args.start_of_week)?;
    drop(entries);
    sort_report_rows(&mut rows, kind, shared.order, summary_period, |row| {
        row.total_cost
    });
    if let Some(json) = json_output(shared) {
        return json.print(ccusage_adapter_common::report::for_output(
            rows, kind, false,
        ));
    }
    ccusage_adapter_common::report::print_table(
        ccusage_adapter_common::source::EntryDescriptor::standard("opencode", "OpenCode"),
        &rows,
        kind,
        shared,
    )?;
    Ok(())
}
