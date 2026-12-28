use super::*;

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    logs.iter()
        .map(|log| {
            let messages = log
                .records
                .iter()
                .map(|record| {
                    let mut message = serde_json::json!({
                        "id": format!("message-{}", record.id),
                        "role": "assistant",
                        "metadata": {
                            "model": "claude-sonnet-4-20250514",
                            "usage": {"inputTokens": record.input, "outputTokens": record.output},
                        },
                    });
                    if !is_untimed(record) {
                        message["timestamp"] = when(record.at).rfc3339_millis().into();
                    }
                    message
                })
                .collect::<Vec<_>>();
            // NOTE(2026-12-28): The chat ID is its start time, which dates a message that has none. Seconds tell groups apart.
            let started = log.started - log.started % 60 + log.group as u64;
            let chat = when(started).rfc3339_millis().replace(':', "-");
            write_file(
                root.join(format!("projects/project/chats/{chat}/chat-messages.json")),
                &serde_json::Value::Array(messages).to_string(),
                log.modified,
            )
        })
        .collect()
}

const LAYOUT: Layout = Layout {
    env: "CODEBUFF_DATA_DIR",
    // NOTE(2026-12-28): A chat's session ID includes the root's directory name. Give the roots equal names so that copies match.
    roots: &["a/manicode", "b/manicode"],
    diverges_across_groups: false,
    skips_alone: true,
    write,
    reports: |shared| {
        ccusage_adapter_common::parity::every_report(&ccusage_adapter_codebuff::SOURCE, shared)
    },
};

stale_log_tests!(LAYOUT);
fallback_time_test!(LAYOUT);
