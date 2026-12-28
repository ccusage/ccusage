use super::*;

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    let (connection, path, modified) = database(
        root.join("kilo.db"),
        "CREATE TABLE message (id TEXT, session_id TEXT, data TEXT)",
        logs,
    );
    for log in logs {
        for record in &log.records {
            let data = serde_json::json!({
                "id": format!("message-{}", record.id),
                "role": "assistant",
                "modelID": "claude-sonnet-4-20250514",
                "tokens": {"input": record.input, "output": record.output},
                "time": {"created": when(record.at).millis()},
            });
            insert(
                &connection,
                "INSERT INTO message VALUES (?, ?, ?)",
                &[
                    text(format!("message-{}", record.id)),
                    text(format!("session-{}", log.group)),
                    text(data.to_string()),
                ],
            );
        }
    }
    vec![(path, modified)]
}

stale_database_tests!(Layout {
    env: "KILO_DATA_DIR",
    roots: &["a", "b"],
    diverges_across_groups: true,
    skips_alone: false,
    write,
    reports: |shared| ccusage_adapter_common::parity::every_report(
        &ccusage_adapter_kilo::SOURCE,
        shared
    ),
});
