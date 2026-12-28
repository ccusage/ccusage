use super::*;

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    logs.iter()
        .map(|log| {
            let mut lines = vec![
                serde_json::json!({"sessionId": format!("session-{}", log.group)}).to_string(),
            ];
            lines.extend(log.records.iter().map(|record| {
                serde_json::json!({
                    "id": format!("message-{}", record.id),
                    "timestamp": when(record.at).rfc3339_millis(),
                    "type": "gemini",
                    "model": "gemini-3-pro",
                    "tokens": {"input": record.input, "output": record.output},
                })
                .to_string()
            }));
            write_file(
                root.join(format!("project/chats/session-{}.jsonl", log.group)),
                &lines.join("\n"),
                log.modified,
            )
        })
        .collect()
}

stale_log_tests!(Layout {
    env: "GEMINI_DATA_DIR",
    roots: &["a", "b"],
    diverges_across_groups: true,
    skips_alone: true,
    write,
    reports: |shared| ccusage_adapter_common::parity::every_report(
        &ccusage_adapter_gemini::SOURCE,
        shared
    ),
});
