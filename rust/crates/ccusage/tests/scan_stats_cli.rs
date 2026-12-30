#![cfg(test)]

use std::path::Path;

use ccusage_test_support::{Fixture, fs_fixture, instant, set_modified};

mod support;

const CLAUDE_RECORD_OLD: &str = r#"{"timestamp":"2026-01-01T10:00:00.000Z","sessionId":"session-old","requestId":"req-old","costUSD":0.5,"message":{"id":"msg-old","model":"claude-sonnet-4-20250514","usage":{"input_tokens":100,"output_tokens":20}}}"#;
const CLAUDE_RECORD_NEW: &str = r#"{"timestamp":"2026-06-15T10:00:00.000Z","sessionId":"session-new","requestId":"req-new","costUSD":1.25,"message":{"id":"msg-new","model":"claude-sonnet-4-20250514","usage":{"input_tokens":200,"output_tokens":40}}}"#;
const CODEX_RECORD: &str = r#"{"timestamp":"2026-06-15T11:00:00.000Z","type":"turn_context","payload":{"model":"gpt-5"}}
{"timestamp":"2026-06-15T11:00:01.000Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":150,"cached_input_tokens":0,"output_tokens":30,"reasoning_output_tokens":0,"total_tokens":180}}}}"#;

#[test]
fn default_table_prints_one_line_scan_summary_on_stderr() {
    let fixture = fs_fixture!({
        "claude/projects/project-a/session.jsonl": format!("{CLAUDE_RECORD_NEW}\n"),
    });
    let output = support::hermetic_command(fixture.root())
        .env("CLAUDE_CONFIG_DIR", fixture.path("claude"))
        .env("CCUSAGE_TEST_NOW", "2026-06-16T00:00:00Z")
        .env("LOG_LEVEL", "3")
        .args(["claude", "daily", "--offline", "--mode", "display"])
        .output()
        .unwrap();
    assert!(output.status.success());

    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stdout.contains("2026-06-15"), "{stdout}");
    assert!(!stdout.contains("Scanned "), "{stdout}");
    assert!(
        stderr.contains("Scanned 1 file (") && stderr.contains(") in "),
        "{stderr}"
    );
    assert!(!stderr.contains("skipped"), "{stderr}");
}

#[test]
fn since_filter_reports_skipped_older_files_in_summary_footer() {
    let fixture = fs_fixture!({
        "claude/projects/project-a/old.jsonl": format!("{CLAUDE_RECORD_OLD}\n"),
        "claude/projects/project-a/new.jsonl": format!("{CLAUDE_RECORD_NEW}\n"),
    });
    set_modified(
        &fixture.path("claude/projects/project-a/old.jsonl"),
        instant("2026-01-01T12:00:00Z"),
    );
    set_modified(
        &fixture.path("claude/projects/project-a/new.jsonl"),
        instant("2026-06-15T12:00:00Z"),
    );

    let output = support::hermetic_command(fixture.root())
        .env("CLAUDE_CONFIG_DIR", fixture.path("claude"))
        .env("CCUSAGE_TEST_NOW", "2026-06-16T00:00:00Z")
        .env("LOG_LEVEL", "3")
        .args([
            "claude",
            "daily",
            "--since",
            "2026-06-01",
            "--offline",
            "--mode",
            "display",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("Scanned 1 file (") && stderr.contains(", skipped 1 older file in "),
        "{stderr}"
    );
}

#[test]
fn stats_flag_prints_per_agent_breakdown_for_unified_report() {
    let fixture = fs_fixture!({
        "claude/projects/project-a/old.jsonl": format!("{CLAUDE_RECORD_OLD}\n"),
        "claude/projects/project-a/new.jsonl": format!("{CLAUDE_RECORD_NEW}\n"),
        "codex/sessions/2026/06/15/rollout.jsonl": format!("{CODEX_RECORD}\n"),
    });
    set_modified(
        &fixture.path("claude/projects/project-a/old.jsonl"),
        instant("2026-01-01T12:00:00Z"),
    );
    set_modified(
        &fixture.path("claude/projects/project-a/new.jsonl"),
        instant("2026-06-15T12:00:00Z"),
    );

    let output = support::hermetic_command(fixture.root())
        .env("CLAUDE_CONFIG_DIR", fixture.path("claude"))
        .env("CODEX_HOME", fixture.path("codex"))
        .env("CCUSAGE_TEST_NOW", "2026-06-16T00:00:00Z")
        .env("LOG_LEVEL", "0")
        .args([
            "daily",
            "--since",
            "2026-06-01",
            "--offline",
            "--mode",
            "display",
            "--stats",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());

    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!stdout.contains("Scan stats"), "{stdout}");
    assert!(stderr.contains("Scan stats (wall:"), "{stderr}");
    assert!(
        stderr.contains("Agent") && stderr.contains("Skipped"),
        "{stderr}"
    );
    assert!(stderr.contains("Claude"), "{stderr}");
    assert!(stderr.contains("Codex"), "{stderr}");
    assert!(stderr.contains("Total"), "{stderr}");
    assert!(!stderr.contains("Scanned "), "{stderr}");
}

#[test]
fn json_and_statusline_never_emit_scan_footer_even_with_stats() {
    let fixture = fs_fixture!({
        "claude/projects/project-a/session.jsonl": format!("{CLAUDE_RECORD_NEW}\n"),
    });
    let json_output = support::hermetic_command(fixture.root())
        .env("CLAUDE_CONFIG_DIR", fixture.path("claude"))
        .env("CCUSAGE_TEST_NOW", "2026-06-16T00:00:00Z")
        .env("LOG_LEVEL", "3")
        .args([
            "claude",
            "daily",
            "--json",
            "--stats",
            "--offline",
            "--mode",
            "display",
        ])
        .output()
        .unwrap();
    assert!(json_output.status.success());

    let stdout = String::from_utf8(json_output.stdout).unwrap();
    let stderr = String::from_utf8(json_output.stderr).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(parsed.get("daily").is_some(), "{stdout}");
    assert!(!stderr.contains("Scanned "), "{stderr}");
    assert!(!stderr.contains("Scan stats"), "{stderr}");
}

#[test]
fn log_level_zero_suppresses_default_footer_and_color_flag_dims_it() {
    let fixture = fs_fixture!({
        "claude/projects/project-a/session.jsonl": format!("{CLAUDE_RECORD_NEW}\n"),
    });
    let quiet = support::hermetic_command(fixture.root())
        .env("CLAUDE_CONFIG_DIR", fixture.path("claude"))
        .env("CCUSAGE_TEST_NOW", "2026-06-16T00:00:00Z")
        .env("LOG_LEVEL", "0")
        .args(["claude", "daily", "--offline", "--mode", "display"])
        .output()
        .unwrap();
    assert!(quiet.status.success());
    let quiet_stderr = String::from_utf8(quiet.stderr).unwrap();
    assert!(!quiet_stderr.contains("Scanned "), "{quiet_stderr}");

    let colored = support::hermetic_command(fixture.root())
        .env_remove("NO_COLOR")
        .env("CLAUDE_CONFIG_DIR", fixture.path("claude"))
        .env("CCUSAGE_TEST_NOW", "2026-06-16T00:00:00Z")
        .env("LOG_LEVEL", "3")
        .args([
            "claude",
            "daily",
            "--offline",
            "--mode",
            "display",
            "--color",
        ])
        .output()
        .unwrap();
    assert!(colored.status.success());
    let colored_stderr = String::from_utf8(colored.stderr).unwrap();
    assert!(
        colored_stderr.contains("\x1b[2mScanned 1 file ("),
        "{colored_stderr:?}"
    );
}

#[test]
fn codex_statusline_never_emits_scan_footer() {
    let fixture = fs_fixture!({
        "codex/sessions/2026/06/15/rollout.jsonl": format!("{CODEX_RECORD}\n"),
    });
    let output = support::hermetic_command(fixture.root())
        .env("CODEX_HOME", fixture.path("codex"))
        .env("CCUSAGE_TEST_NOW", "2026-06-15T12:00:00Z")
        .env("LOG_LEVEL", "3")
        .args(["codex", "statusline", "--offline"])
        .output()
        .unwrap();
    assert!(output.status.success());

    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!stdout.contains("Scanned "), "{stdout}");
    assert!(!stderr.contains("Scanned "), "{stderr}");
    assert!(!stderr.contains("Scan stats"), "{stderr}");
}

fn scan_report(fixture: &Fixture, envs: &[(&str, &str)], args: &[&str]) -> String {
    let output = support::hermetic_command(fixture.root())
        .envs(envs.iter().map(|(name, path)| (name, fixture.path(path))))
        .env("CCUSAGE_TEST_NOW", "2099-06-16T00:00:00Z")
        .env("LOG_LEVEL", "3")
        .args(args)
        .arg("--offline")
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{stderr}");
    stderr
}

fn assert_scanned(stderr: &str, scanned: &[&Path], skipped: usize) {
    let noun = |count: usize, noun: &str| match count {
        1 => format!("1 {noun}"),
        _ => format!("{count} {noun}s"),
    };
    let bytes: u64 = scanned
        .iter()
        .map(|path| std::fs::metadata(path).unwrap().len())
        .sum();
    let size = match bytes {
        0..1_000 => format!("{bytes} B"),
        _ => format!("{:.2} KB", bytes as f64 / 1_000.0),
    };
    let skipped = match skipped {
        0 => String::new(),
        _ => format!(", skipped {}", noun(skipped, "older file")),
    };
    let expected = format!(
        "Scanned {} ({size}){skipped} in ",
        noun(scanned.len(), "file")
    );
    assert!(
        stderr.contains(&expected),
        "expected {expected:?} in {stderr}"
    );
}

fn codex_rollout(id: &str, meta: &str, day: &str) -> String {
    format!(
        r#"{{"timestamp":"{day}T11:00:00.000Z","type":"session_meta","payload":{{"id":"{id}"{meta}}}}}
{{"timestamp":"{day}T11:00:00.000Z","type":"turn_context","payload":{{"model":"gpt-5"}}}}
{{"timestamp":"{day}T11:00:01.000Z","type":"event_msg","payload":{{"type":"token_count","info":{{"last_token_usage":{{"input_tokens":150,"output_tokens":30,"total_tokens":180}}}}}}}}
"#
    )
}

#[test]
fn codex_counts_a_replayed_fork_once() {
    let fixture = fs_fixture!({
        "codex/sessions/2026/06/15/parent.jsonl": codex_rollout("parent", "", "2026-06-15"),
        "codex/sessions/2026/06/15/fork.jsonl":
            codex_rollout("fork", r#","forked_from_id":"parent""#, "2026-06-15"),
    });
    let parent = fixture.path("codex/sessions/2026/06/15/parent.jsonl");
    let fork = fixture.path("codex/sessions/2026/06/15/fork.jsonl");
    for args in [
        &["codex", "daily"][..],
        &["codex", "daily", "--since", "2026-06-01"],
    ] {
        let stderr = scan_report(&fixture, &[("CODEX_HOME", "codex")], args);
        assert_scanned(&stderr, &[&parent, &fork], 0);
    }
}

#[cfg(unix)]
#[test]
fn codex_counts_an_indexed_fork_once_with_a_cold_and_a_warm_cache() {
    use std::{
        collections::BTreeSet,
        fs,
        os::unix::fs::{MetadataExt, PermissionsExt},
    };

    let fixture = Fixture::new();
    let [parent, fork] =
        [("parent", ""), ("fork", r#","forked_from_id":"parent""#)].map(|(id, meta)| {
            let path = fixture.write_file(format!("codex/sessions/2026/06/15/{id}.jsonl.zst"), "");
            let rollout = codex_rollout(id, meta, "2026-06-15");
            fs::write(
                &path,
                zstd::stream::encode_all(rollout.as_bytes(), 3).unwrap(),
            )
            .unwrap();
            path
        });
    let index = fixture.create_dir_all("index").canonicalize().unwrap();
    fs::set_permissions(&index, fs::Permissions::from_mode(0o700)).unwrap();

    let run = || {
        let stderr = scan_report(
            &fixture,
            &[
                ("CODEX_HOME", "codex"),
                ("CCUSAGE_INDEX_DIR", index.to_str().unwrap()),
            ],
            &["codex", "daily"],
        );
        assert_scanned(&stderr, &[&parent, &fork], 0);
        ccusage_test_support::read_fixture_dir(&index)
            .unwrap()
            .flat_map(|dir| ccusage_test_support::read_fixture_dir(&dir.unwrap().path()).unwrap())
            .map(|entry| entry.unwrap().metadata().unwrap().ino())
            .collect::<BTreeSet<_>>()
    };
    let cold = run();
    assert_eq!(cold.len(), 2, "both rollouts are indexed");
    assert_eq!(run(), cold, "a cache hit leaves the index untouched");
}

#[test]
fn codex_reports_rollouts_last_changed_before_since_as_skipped() {
    let fixture = fs_fixture!({
        "codex/sessions/2026/01/01/old.jsonl": codex_rollout("old", "", "2026-01-01"),
        "codex/sessions/2026/06/15/new.jsonl": codex_rollout("new", "", "2026-06-15"),
        "codex/sessions/2026/06/20/later.jsonl": codex_rollout("later", "", "2026-06-20"),
    });
    set_modified(
        &fixture.path("codex/sessions/2026/01/01/old.jsonl"),
        instant("2026-01-01T12:00:00Z"),
    );
    let stderr = scan_report(
        &fixture,
        &[("CODEX_HOME", "codex")],
        &[
            "codex",
            "daily",
            "--since",
            "2026-06-01",
            "--until",
            "2026-06-16",
        ],
    );
    let new = fixture.path("codex/sessions/2026/06/15/new.jsonl");
    assert_scanned(&stderr, &[&new], 1);
}

#[test]
fn pi_does_not_count_a_stale_session_whose_header_it_reads() {
    let session = |id: &str, day: &str| {
        format!(
            r#"{{"type":"session","version":3,"id":"{id}","timestamp":"{day}T10:00:00.000Z"}}
{{"type":"message","timestamp":"{day}T10:00:01.000Z","message":{{"role":"assistant","model":"gpt-5","usage":{{"input":10,"output":2,"cacheRead":0,"cacheWrite":0,"totalTokens":12}}}}}}
"#
        )
    };
    let fixture = fs_fixture!({
        "pi/sessions/project/old.jsonl": session("old", "2099-01-01"),
        "pi/sessions/project/new.jsonl": session("new", "2099-06-15"),
    });
    let new = fixture.path("pi/sessions/project/new.jsonl");
    set_modified(&new, instant("2099-06-15T12:00:00Z"));
    let stderr = scan_report(
        &fixture,
        &[("PI_AGENT_DIR", "pi/sessions")],
        &["pi", "daily", "--since", "2099-06-01"],
    );
    assert_scanned(&stderr, &[&new], 1);
}

#[test]
fn droid_counts_the_transcript_it_reads_for_a_missing_model() {
    let fixture = fs_fixture!({
        "droid/sessions/project/s.settings.json":
            r#"{"providerLockTimestamp":"2026-06-15T10:00:00.000Z","tokenUsage":{"inputTokens":10,"outputTokens":5}}"#,
        "droid/sessions/project/s.jsonl": "{\"text\":\"Model: gpt-5\"}\n",
    });
    let stderr = scan_report(
        &fixture,
        &[("DROID_SESSIONS_DIR", "droid/sessions")],
        &["droid", "daily"],
    );
    let settings = fixture.path("droid/sessions/project/s.settings.json");
    let transcript = fixture.path("droid/sessions/project/s.jsonl");
    assert_scanned(&stderr, &[&settings, &transcript], 0);
}

fn opencode_with_claude_agent_row() -> Fixture {
    let fixture = fs_fixture!({
        "claude/projects/selected/new.jsonl": format!("{CLAUDE_RECORD_NEW}\n"),
        "claude/projects/selected/old.jsonl": format!("{CLAUDE_RECORD_OLD}\n"),
        "claude/projects/other/old.jsonl": format!("{CLAUDE_RECORD_OLD}\n"),
    });
    for project in ["selected", "other"] {
        set_modified(
            &fixture.path(format!("claude/projects/{project}/old.jsonl")),
            instant("2026-01-01T12:00:00Z"),
        );
    }
    fixture.create_dir_all("opencode");
    let created = instant("2026-06-15T10:00:00Z").millis();
    sqlite::open(fixture.path("opencode/opencode.db"))
        .unwrap()
        .execute(format!(
            r#"CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, seq INTEGER NOT NULL DEFAULT 0, time_created INTEGER, data TEXT);
            INSERT INTO session_message VALUES ('m', 's', 'assistant', 0, {created}, '{{"model":{{"id":"opus","providerID":"claude-agent"}},"time":{{"created":{created}}},"tokens":{{"input":10,"output":5}},"content":[{{"type":"text","text":"hi","native":{{"sessionID":"session-new","messageID":"m"}}}}],"cost":0}}');"#
        ))
        .unwrap();
    fixture
}

fn breakdown_row<'a>(stderr: &'a str, agent: &str) -> Vec<&'a str> {
    stderr
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .find(|cells| cells.first() == Some(&agent))
        .unwrap_or_else(|| panic!("{agent} is missing from {stderr}"))
}

#[test]
fn opencode_breakdown_includes_the_claude_logs_it_reads_to_find_copied_turns() {
    let fixture = opencode_with_claude_agent_row();
    let stderr = scan_report(
        &fixture,
        &[
            ("OPENCODE_DATA_DIR", "opencode"),
            ("CLAUDE_CONFIG_DIR", "claude"),
        ],
        &["opencode", "daily", "--since", "2026-06-01", "--stats"],
    );
    assert_eq!(breakdown_row(&stderr, "OpenCode")[1..3], ["1", "0"]);
    assert_eq!(breakdown_row(&stderr, "Claude")[1..3], ["1", "2"]);
    assert_eq!(breakdown_row(&stderr, "Total")[1..3], ["2", "2"]);
}

#[test]
fn claude_project_filter_counts_each_older_log_skipped_once() {
    let fixture = opencode_with_claude_agent_row();
    let config = fixture.write_file(
        "config.json",
        r#"{"claude":{"defaults":{"project":"selected"}}}"#,
    );
    let stderr = scan_report(
        &fixture,
        &[
            ("OPENCODE_DATA_DIR", "opencode"),
            ("CLAUDE_CONFIG_DIR", "claude"),
        ],
        &[
            "daily",
            "--since",
            "2026-06-01",
            "--stats",
            "--config",
            config.to_str().unwrap(),
        ],
    );
    assert_eq!(breakdown_row(&stderr, "Claude")[1..3], ["1", "2"]);
}

#[test]
fn report_sections_count_a_log_they_share_once() {
    let fixture = fs_fixture!({
        "claude/projects/project-a/session.jsonl": format!("{CLAUDE_RECORD_NEW}\n"),
    });
    let stderr = scan_report(
        &fixture,
        &[("CLAUDE_CONFIG_DIR", "claude")],
        &["daily", "--sections", "daily,session"],
    );
    let log = fixture.path("claude/projects/project-a/session.jsonl");
    assert_scanned(&stderr, &[&log], 0);
}
