use super::*;

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    logs.iter()
        .map(|log| {
            let mut lines = vec![
                serde_json::json!({"type": "session", "id": format!("session-{}", log.group)})
                    .to_string(),
            ];
            lines.extend(log.records.iter().map(|record| {
                serde_json::json!({
                    "type": "assistant/message",
                    "seq": record.id,
                    "time": when(record.at).millis(),
                    "data": {
                        "usage": {"inputTokens": record.input, "outputTokens": record.output},
                    },
                })
                .to_string()
            }));
            write_file(
                root.join(format!(
                    "sessions/project/session-{}/session.v4.jsonl",
                    log.group
                )),
                &lines.join("\n"),
                log.modified,
            )
        })
        .collect()
}

stale_log_tests!(Layout {
    env: "DSH_HOME",
    roots: &["a", "b"],
    diverges_across_groups: false,
    skips_alone: true,
    write,
    reports: |shared| ccusage_adapter_common::parity::every_report(
        &ccusage_adapter_dsh::SOURCE,
        shared
    ),
});
