use super::*;

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    let (connection, path, modified) = database(
        root.join("data/sessions/sessions.db"),
        "CREATE TABLE sessions (id TEXT, model_config_json TEXT, provider_name TEXT, created_at TEXT, total_tokens INTEGER, input_tokens INTEGER, output_tokens INTEGER, accumulated_total_tokens INTEGER, accumulated_input_tokens INTEGER, accumulated_output_tokens INTEGER)",
        logs,
    );
    for record in logs.iter().flat_map(|log| &log.records) {
        insert(
            &connection,
            "INSERT INTO sessions (id, model_config_json, created_at, input_tokens, output_tokens) VALUES (?, ?, ?, ?, ?)",
            &[
                text(format!("session-{}", record.id)),
                text(r#"{"model_name":"claude-sonnet-4-20250514"}"#),
                text(when(record.at).rfc3339_millis()),
                integer(record.input),
                integer(record.output),
            ],
        );
    }
    vec![(path, modified)]
}

stale_database_tests!(Layout {
    env: "GOOSE_PATH_ROOT",
    roots: &["a"],
    diverges_across_groups: true,
    skips_alone: false,
    write,
    reports: |shared| ccusage_adapter_common::parity::every_report(
        &ccusage_adapter_goose::SOURCE,
        shared
    ),
});
