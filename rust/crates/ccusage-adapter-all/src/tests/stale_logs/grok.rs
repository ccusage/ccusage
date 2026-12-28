use super::*;

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    logs.iter()
        .map(|log| {
            let lines = log
                .records
                .iter()
                .map(|record| {
                    serde_json::json!({
                        "params": {
                            "sessionId": format!("session-{}", log.group),
                            "update": {
                                "sessionUpdate": "turn_completed",
                                "usage": {"modelUsage": {"grok-4.5": {
                                    "inputTokens": record.input,
                                    "outputTokens": record.output,
                                }}},
                            },
                            "_meta": {
                                "eventId": format!("event-{}", record.id),
                                "agentTimestampMs": when(record.at).millis(),
                            },
                        },
                    })
                    .to_string()
                })
                .collect::<Vec<_>>();
            write_file(
                root.join(format!(
                    "sessions/project/session-{}/updates.jsonl",
                    log.group
                )),
                &lines.join("\n"),
                log.modified,
            )
        })
        .collect()
}

stale_log_tests!(Layout {
    env: "GROK_HOME",
    roots: &["a"],
    diverges_across_groups: true,
    skips_alone: false,
    write,
    reports: |shared| ccusage_adapter_common::parity::every_report(
        &ccusage_adapter_grok::SOURCE,
        shared
    ),
});
