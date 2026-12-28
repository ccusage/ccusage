use super::*;

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    logs.iter()
        .map(|log| {
            let header = serde_json::json!({
                "type": "session",
                "id": format!("session-{}", log.group),
                "createdAt": when(log.started).millis(),
            });
            let mut lines = vec![header.to_string()];
            lines.extend(log.records.iter().map(|record| {
                let mut event = serde_json::json!({
                    "type": "assistant/message",
                    "seq": record.id,
                    "data": {
                        "usage": {"inputTokens": record.input, "outputTokens": record.output},
                    },
                });
                if !is_untimed(record) {
                    event["time"] = when(record.at).millis().into();
                }
                event.to_string()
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

const LAYOUT: Layout = Layout {
    env: "DSH_HOME",
    roots: &["a", "b"],
    diverges_across_groups: false,
    skips_alone: true,
    write,
    reports: |shared| {
        ccusage_adapter_common::parity::every_report(&ccusage_adapter_dsh::SOURCE, shared)
    },
};

stale_log_tests!(LAYOUT);
fallback_time_test!(LAYOUT);
