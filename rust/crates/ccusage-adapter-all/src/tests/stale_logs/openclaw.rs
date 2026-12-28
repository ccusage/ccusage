use super::*;

fn event(record: &Record) -> serde_json::Value {
    serde_json::json!({
        "type": "message",
        "message": {
            "role": "assistant",
            "model": "gpt-5.2",
            "usage": {"input": record.input, "output": record.output},
            "timestamp": when(record.at).millis(),
        },
    })
}

mod jsonl {
    use super::*;

    pub(super) fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
        logs.iter()
            .map(|log| {
                let lines = log
                    .records
                    .iter()
                    .map(|record| event(record).to_string())
                    .collect::<Vec<_>>();
                write_file(
                    root.join(format!("agents/main/sessions/session-{}.jsonl", log.group)),
                    &lines.join("\n"),
                    log.modified,
                )
            })
            .collect()
    }

    stale_log_tests!(Layout {
        env: "OPENCLAW_DIR",
        roots: &["a", "b"],
        diverges_across_groups: true,
        skips_alone: true,
        write,
        reports: |shared| ccusage_adapter_common::parity::every_report(
            &ccusage_adapter_openclaw::SOURCE,
            shared
        ),
    });
}

mod database_store {
    use super::*;

    pub(super) fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
        let (connection, path, modified) = database(
            root.join("agents/main/agent/openclaw-agent.sqlite"),
            "CREATE TABLE transcript_events (session_id TEXT, seq INTEGER, event_json TEXT, created_at INTEGER)",
            logs,
        );
        for log in logs {
            for record in &log.records {
                let mut event = event(record);
                // NOTE(2026-12-28): Without this time the row takes `created_at`. Remove it to reach that fallback.
                if is_untimed(record) {
                    event["message"]
                        .as_object_mut()
                        .unwrap()
                        .remove("timestamp");
                }
                event["id"] = format!("event-{}", record.id).into();
                insert(
                    &connection,
                    "INSERT INTO transcript_events VALUES (?, ?, ?, ?)",
                    &[
                        text(format!("session-{}", log.group)),
                        integer(record.id),
                        text(event.to_string()),
                        integer(u64::try_from(when(record.at).millis()).unwrap()),
                    ],
                );
            }
        }
        vec![(path, modified)]
    }

    const LAYOUT: Layout = Layout {
        env: "OPENCLAW_DIR",
        roots: &["a", "b"],
        diverges_across_groups: true,
        skips_alone: false,
        write,
        reports: |shared| {
            ccusage_adapter_common::parity::every_report(&ccusage_adapter_openclaw::SOURCE, shared)
        },
    };

    stale_database_tests!(LAYOUT);
    fallback_time_test!(LAYOUT);
}

// NOTE(2026-12-28): A migration leaves both stores behind. Put some records in each and some in both, so that the preference between them crosses the cutoff.
mod jsonl_beside_a_database {
    use super::*;

    fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
        let only = |keep: fn(&Record) -> bool| {
            logs.iter()
                .map(|&log| Log {
                    records: log.records.iter().copied().filter(keep).collect(),
                    ..log.clone()
                })
                .collect::<Vec<_>>()
        };
        let lines = only(|record| record.input % 3 != 0);
        let rows = only(|record| record.input % 3 != 2);
        let mut files = super::jsonl::write(root, &lines.iter().collect::<Vec<_>>());
        files.extend(super::database_store::write(
            root,
            &rows.iter().collect::<Vec<_>>(),
        ));
        files
    }

    const LAYOUT: Layout = Layout {
        env: "OPENCLAW_DIR",
        roots: &["a", "b"],
        diverges_across_groups: true,
        skips_alone: false,
        write,
        reports: |shared| {
            ccusage_adapter_common::parity::every_report(&ccusage_adapter_openclaw::SOURCE, shared)
        },
    };

    mixed_store_tests!(LAYOUT);
    fallback_time_test!(LAYOUT);
}
