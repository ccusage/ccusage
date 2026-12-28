use super::*;

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    let (connection, path, modified) = database(
        root.join("cli/db/db.sqlite"),
        "CREATE TABLE model_usage (id TEXT, session_id TEXT, started_at INTEGER, model_id TEXT, status TEXT, input_tokens INTEGER, output_tokens INTEGER)",
        logs,
    );
    connection
        .execute("CREATE TABLE session (id TEXT, directory TEXT)")
        .unwrap();
    for log in logs {
        for record in &log.records {
            insert(
                &connection,
                "INSERT INTO model_usage VALUES (?, ?, ?, 'glm-4.6', 'completed', ?, ?)",
                &[
                    text(format!("usage-{}", record.id)),
                    text(format!("session-{}", log.group)),
                    integer(u64::try_from(when(record.at).millis()).unwrap()),
                    integer(record.input),
                    integer(record.output),
                ],
            );
        }
    }
    vec![(path, modified)]
}

stale_database_tests!(Layout {
    env: "ZCODE_HOME",
    roots: &["a", "b"],
    diverges_across_groups: true,
    skips_alone: false,
    write,
    reports: |shared| ccusage_adapter_common::parity::every_report(
        &ccusage_adapter_zcode::SOURCE,
        shared
    ),
});
