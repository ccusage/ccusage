use super::*;

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    logs.iter()
        .map(|log| {
            let messages = log
                .records
                .iter()
                .map(|record| {
                    serde_json::json!({
                        "role": "assistant",
                        "messageId": record.id,
                        "model": "claude-sonnet-4-20250514",
                        "timestamp": when(record.at).rfc3339_millis(),
                        "usage": {"inputTokens": record.input, "outputTokens": record.output},
                    })
                })
                .collect::<Vec<_>>();
            write_file(
                root.join(format!("threads/T-{}.json", log.group)),
                &serde_json::json!({"id": format!("T-{}", log.group), "messages": messages})
                    .to_string(),
                log.modified,
            )
        })
        .collect()
}

stale_log_tests!(Layout {
    env: "AMP_DATA_DIR",
    roots: &["a", "b"],
    diverges_across_groups: true,
    skips_alone: true,
    write,
    reports: |shared| ccusage_adapter_common::parity::every_report(
        &ccusage_adapter_amp::SOURCE,
        shared
    ),
});
