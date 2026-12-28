use super::*;

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    logs.iter()
        .map(|log| {
            let messages = log
                .records
                .iter()
                .map(|record| {
                    serde_json::json!({
                        "id": format!("message-{}", record.id),
                        "role": "assistant",
                        "timestamp": when(record.at).rfc3339_millis(),
                        "metadata": {
                            "model": "claude-sonnet-4-20250514",
                            "usage": {"inputTokens": record.input, "outputTokens": record.output},
                        },
                    })
                })
                .collect::<Vec<_>>();
            write_file(
                root.join(format!(
                    "projects/project/chats/chat-{}/chat-messages.json",
                    log.group
                )),
                &serde_json::Value::Array(messages).to_string(),
                log.modified,
            )
        })
        .collect()
}

stale_log_tests!(Layout {
    env: "CODEBUFF_DATA_DIR",
    // NOTE(2026-12-28): A chat's session ID includes the root's directory name, so copies need equal names.
    roots: &["a/manicode", "b/manicode"],
    diverges_across_groups: false,
    skips_alone: true,
    write,
    reports: |shared| ccusage_adapter_common::parity::every_report(
        &ccusage_adapter_codebuff::SOURCE,
        shared
    ),
});
