use super::*;

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    logs.iter()
        .map(|log| {
            let messages = log
                .records
                .iter()
                .map(|record| {
                    let usage = serde_json::json!({
                        "tokensIn": record.input,
                        "tokensOut": record.output,
                        "cacheReads": 0,
                        "cacheWrites": 0,
                    });
                    serde_json::json!({
                        "type": "say",
                        "say": "api_req_started",
                        "ts": when(record.at).millis(),
                        "modelInfo": {"modelId": "claude-sonnet-4-20250514"},
                        "text": usage.to_string(),
                    })
                })
                .collect::<Vec<_>>();
            write_file(
                root.join(format!("tasks/task-{}/ui_messages.json", log.group)),
                &serde_json::Value::Array(messages).to_string(),
                log.modified,
            )
        })
        .collect()
}

stale_log_tests!(Layout {
    env: "CLINE_DATA_DIR",
    roots: &["a", "b"],
    diverges_across_groups: true,
    skips_alone: true,
    write,
    reports: |shared| ccusage_adapter_common::parity::every_report(
        &ccusage_adapter_cline::SOURCE,
        shared
    ),
});
