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
            let mut settings = serde_json::json!({
                "model": "claude-sonnet-4-20250514",
                "tokenUsage": {"inputTokens": input, "outputTokens": output},
            });
            // NOTE(2026-12-28): Without this time the snapshot takes the file's. Remove it to reach that fallback.
            if !log.records.iter().any(is_untimed) {
                settings["providerLockTimestamp"] = when(at).rfc3339_millis().into();
            }
            write_file(
                root.join(format!("session-{}.settings.json", log.group)),
                &settings.to_string(),
                log.modified,
            )
        })
        .collect()
}

const LAYOUT: Layout = Layout {
    env: "DROID_SESSIONS_DIR",
    roots: &["a", "b"],
    diverges_across_groups: true,
    skips_alone: true,
    write,
    reports: |shared| {
        ccusage_adapter_common::parity::every_report(&ccusage_adapter_droid::SOURCE, shared)
    },
};

stale_log_tests!(LAYOUT);
fallback_time_test!(LAYOUT);
