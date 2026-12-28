use super::*;

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    logs.iter()
        .map(|log| {
            let session = serde_json::json!({"sessionId": format!("session-{}", log.group)});
            let messages = log.records.iter().map(|record| {
                let mut message = serde_json::json!({
                    "id": format!("message-{}", record.id),
                    "type": "gemini",
                    "model": "gemini-3-pro",
                    "tokens": {"input": record.input, "output": record.output},
                });
                if !is_untimed(record) {
                    message["timestamp"] = when(record.at).rfc3339_millis().into();
                }
                message
            });
            // NOTE(2026-12-28): Only a whole JSON document dates a record by the file's time. JSONL drops a record without one, so write a document when a record has no time.
            let (extension, contents) = if log.records.iter().any(is_untimed) {
                let mut document = session;
                document["messages"] = messages.collect::<Vec<_>>().into();
                ("json", document.to_string())
            } else {
                let lines = std::iter::once(session)
                    .chain(messages)
                    .map(|line| line.to_string())
                    .collect::<Vec<_>>();
                ("jsonl", lines.join("\n"))
            };
            write_file(
                root.join(format!("project/chats/session-{}.{extension}", log.group)),
                &contents,
                log.modified,
            )
        })
        .collect()
}

const LAYOUT: Layout = Layout {
    env: "GEMINI_DATA_DIR",
    roots: &["a", "b"],
    diverges_across_groups: true,
    skips_alone: true,
    write,
    reports: |shared| {
        ccusage_adapter_common::parity::every_report(&ccusage_adapter_gemini::SOURCE, shared)
    },
};

stale_log_tests!(LAYOUT);
fallback_time_test!(LAYOUT);
