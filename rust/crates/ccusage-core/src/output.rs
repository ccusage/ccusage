mod format;
mod json;
mod scan_stats;
mod table;
mod warnings;

pub use format::{format_currency, format_models_multiline, format_number, sanitize_terminal_text};
pub use json::{
    JsonOutput, PreparedJson, ReportJson, agent_summary_json, attach_estimated_models,
    attach_unpriced_models, json_float, json_output, json_value_u64, non_empty_json_string,
    report_with_totals, summary_period, totals_json,
};
pub(crate) use json::{estimated_models, unpriced_models};
pub use scan_stats::{print_scan_footer, print_scan_footers};
pub use table::{
    UsageTableOptions, first_column, print_usage_table, print_usage_table_with_options,
    should_use_compact_layout,
};
pub use warnings::{
    print_estimated_pricing_notes_for_models, print_missing_pricing_warnings_for_models,
};

#[cfg(test)]
mod tests;
