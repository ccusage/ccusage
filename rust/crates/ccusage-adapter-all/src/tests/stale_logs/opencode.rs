use ccusage_adapter_common::source::{
    LoadKind, LoadRequest, ProgressOwner, SourceOptions, UsageSource,
};

use super::*;

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    logs.iter()
        .flat_map(|log| {
            log.records.iter().map(|record| {
                let message = serde_json::json!({
                    "id": format!("message-{}", record.id),
                    "sessionID": format!("session-{}", log.group),
                    "modelID": "claude-sonnet-4-20250514",
                    "providerID": "anthropic",
                    "time": {"created": when(record.at).millis()},
                    "tokens": {"input": record.input, "output": record.output},
                });
                write_file(
                    root.join(format!(
                        "storage/message/session-{}/message-{}.json",
                        log.group, record.id
                    )),
                    &message.to_string(),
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
