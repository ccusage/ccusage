use super::*;

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    let (connection, path, modified) = database(
        root.join("state.db"),
        "CREATE TABLE sessions (id TEXT, model TEXT, billing_provider TEXT, started_at REAL, message_count INTEGER, input_tokens INTEGER, output_tokens INTEGER, cache_read_tokens INTEGER, cache_write_tokens INTEGER, reasoning_tokens INTEGER, estimated_cost_usd REAL, actual_cost_usd REAL)",
        logs,
    );
    for record in logs.iter().flat_map(|log| &log.records) {
        insert(
            &connection,
            "INSERT INTO sessions (id, model, started_at, input_tokens, output_tokens) VALUES (?, ?, ?, ?, ?)",
            &[
                text(format!("session-{}", record.id)),
                text("claude-sonnet-4-20250514"),
                sqlite::Value::Float(when(record.at).secs_f64()),
                integer(record.input),
                integer(record.output),
            ],
        );
    }
    vec![(path, modified)]
}

stale_database_tests!(Layout {
    env: "HERMES_HOME",
    roots: &["a", "b"],
    diverges_across_groups: true,
    skips_alone: false,
    write,
    reports: |shared| ccusage_adapter_common::parity::every_report(
        &ccusage_adapter_hermes::SOURCE,
        shared
    ),
});
