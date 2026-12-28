use ccusage_adapter_common::source::{
    LoadKind, LoadRequest, ProgressOwner, SourceOptions, UsageSource,
};

use super::*;

fn message(log: &Log, record: &Record) -> serde_json::Value {
    serde_json::json!({
        "id": format!("message-{}", record.id),
        "sessionID": format!("session-{}", log.group),
        "modelID": "claude-sonnet-4-20250514",
        "providerID": "anthropic",
        "time": {"created": when(record.at).millis()},
        "tokens": {"input": record.input, "output": record.output},
    })
}

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    logs.iter()
        .flat_map(|log| {
            log.records.iter().map(|record| {
                write_file(
                    root.join(format!(
                        "storage/message/session-{}/message-{}.json",
                        log.group, record.id
                    )),
                    &message(log, record).to_string(),
                    log.modified,
                )
            })
        })
        .collect()
}

fn reports(shared: &SharedArgs) -> (Vec<String>, bool) {
    let mut skipped = false;
    let reports = [LoadKind::Day, LoadKind::Session]
        .into_iter()
        .map(|kind| {
            let loaded = ccusage_adapter_opencode::SOURCE
                .load_rows(&LoadRequest {
                    kind,
                    shared,
                    options: SourceOptions::default(),
                    pricing: None,
                    progress: ProgressOwner::Caller,
                })
                .unwrap();
            skipped |= loaded.diagnostics.skipped_stale();
            format!("{:?}", loaded.rows)
        })
        .collect();
    (reports, skipped)
}

stale_log_tests!(Layout {
    env: "OPENCODE_DATA_DIR",
    roots: &["a", "b"],
    diverges_across_groups: true,
    skips_alone: true,
    write,
    reports,
});

// NOTE(2026-12-28): OpenCode keeps `opencode.db` beside the message files it wrote before. The database is queried by date and never skipped.
mod beside_a_database {
    use super::*;

    fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
        let (connection, path, modified) = database(
            root.join("opencode.db"),
            "CREATE TABLE message (id TEXT, session_id TEXT, time_created INTEGER, data TEXT)",
            logs,
        );
        connection
            .execute("CREATE INDEX message_session_time_created_id_idx ON message (session_id, time_created, id)")
            .unwrap();
        for log in logs {
            for record in log.records.iter().filter(|record| record.input % 3 != 2) {
                insert(
                    &connection,
                    "INSERT INTO message VALUES (?, ?, ?, ?)",
                    &[
                        text(format!("message-{}", record.id)),
                        text(format!("session-{}", log.group)),
                        integer(u64::try_from(when(record.at).millis()).unwrap()),
                        text(super::message(log, record).to_string()),
                    ],
                );
            }
        }
        let logs = logs
            .iter()
            .map(|&log| Log {
                records: log
                    .records
                    .iter()
                    .copied()
                    .filter(|record| record.input % 3 != 0)
                    .collect(),
                ..log.clone()
            })
            .collect::<Vec<_>>();
        let mut files = super::write(root, &logs.iter().collect::<Vec<_>>());
        files.push((path, modified));
        files
    }

    const LAYOUT: Layout = Layout {
        env: "OPENCODE_DATA_DIR",
        roots: &["a", "b"],
        diverges_across_groups: true,
        skips_alone: false,
        write,
        reports: super::reports,
    };

    mixed_store_tests!(LAYOUT);
}
