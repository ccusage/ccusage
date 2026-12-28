use super::*;

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    logs.iter()
        .map(|log| {
            let at = log
                .records
                .iter()
                .map(|record| record.at)
                .max()
                .unwrap_or(0);
            let input: u64 = log.records.iter().map(|record| record.input).sum();
            let output: u64 = log.records.iter().map(|record| record.output).sum();
            let settings = serde_json::json!({
                "model": "claude-sonnet-4-20250514",
                "providerLockTimestamp": when(at).rfc3339_millis(),
                "tokenUsage": {"inputTokens": input, "outputTokens": output},
            });
            write_file(
                root.join(format!("session-{}.settings.json", log.group)),
                &settings.to_string(),
                log.modified,
            )
        })
        .collect()
}

stale_log_tests!(Layout {
    env: "DROID_SESSIONS_DIR",
    roots: &["a", "b"],
    diverges_across_groups: true,
    skips_alone: true,
    write,
    reports: |shared| ccusage_adapter_common::parity::every_report(
        &ccusage_adapter_droid::SOURCE,
        shared
    ),
});
