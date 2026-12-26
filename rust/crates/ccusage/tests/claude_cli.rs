#![cfg(test)]

use std::time::Duration;

use ccusage_test_support::{Fixture, Instant, instant, set_modified};

mod support;

fn claude_command(fixture: &Fixture) -> std::process::Command {
    let mut command = support::hermetic_command(fixture.root());
    command.env("CLAUDE_CONFIG_DIR", fixture.root());
    command
}

#[cfg(unix)]
#[test]
fn only_explicit_unbounded_daily_reports_open_the_daily_cache() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/a/one.jsonl",
        r#"{"timestamp":"2026-03-28T09:00:00Z","requestId":"r","sessionId":"s","message":{"id":"m","model":"small","usage":{"input_tokens":2,"output_tokens":5}},"costUSD":1.25}"#,
    );
    let dir = fixture.path("tmp/ccusage-semaphore");
    let run = |enabled: Option<&str>, extra: &[&str]| {
        let mut command = claude_command(&fixture);
        command.env("CCUSAGE_TEST_NOW", "2099-05-20T12:00:00Z");
        if let Some(value) = enabled {
            command.env("CCUSAGE_CLAUDE_DAILY_CACHE", value);
        }
        command.args(["claude", "daily", "--offline", "--json"]);
        run_command(command, extra, None)
    };
    let reference = run(None, &[]);
    for other in ["0", "", "true", "yes"] {
        assert_eq!(run(Some(other), &[]), reference);
    }
    assert_eq!(run(Some("1"), &["--since", "20260328"]), reference);
    assert!(!dir.exists());
    let enabled = run(Some("1"), &[]);
    assert_eq!(enabled, reference);
    assert!(dir.is_dir());
    assert!(!dir.join("claude-days.bin").exists());
    let output: serde_json::Value = serde_json::from_str(&enabled).unwrap();
    assert_eq!(output["daily"][0]["inputTokens"], 2);
    assert_eq!(output["daily"][0]["totalCost"], 1.25);
}

#[cfg(unix)]
#[test]
fn unified_periods_reuse_the_same_opt_in_days_and_preserve_output() {
    let fixture = Fixture::new();
    let one = usage_line("2026-03-28T09:00:00Z", "s", "m", "r", 1.25);
    let two = usage_line("2026-04-01T09:00:00Z", "s", "n", "q", 2.50);
    fixture.write_file(
        "projects/a/one.jsonl",
        [one.as_str(), &one, &two].join("\n"),
    );
    let run = |period: &str, name: &str, enabled: bool| {
        let mut command = claude_command(&fixture);
        command.env("CCUSAGE_TEST_NOW", "2099-05-20T12:00:00Z");
        command.env("CCUSAGE_TEST_CACHE_SECONDS", "4102444800");
        if enabled {
            command.env("CCUSAGE_CLAUDE_DAILY_CACHE", "1");
        }
        if cfg!(feature = "profiling") {
            command.env("CCUSAGE_PROFILE", fixture.path(name));
        }
        run_command(
            command,
            &[period, "--offline", "--json", "--timezone", "UTC"],
            None,
        )
    };
    let cache = fixture.path("tmp/ccusage-semaphore/claude-days.bin");
    let reference = run("daily", "baseline.json", false);
    assert!(!cache.exists());
    assert_eq!(run("daily", "cold.json", true), reference);
    let saved = std::fs::read(&cache).unwrap();
    for period in ["daily", "weekly", "monthly"] {
        let direct = run(period, "direct.json", false);
        let replay = run(period, "warm.json", true);
        assert_eq!(replay, direct, "{period}");
        let report: serde_json::Value = serde_json::from_str(&replay).unwrap();
        assert_eq!(report["totals"]["totalTokens"], 24, "{report}");
        assert_eq!(report["totals"]["totalCost"], 3.75, "{report}");
        assert_eq!(std::fs::read(&cache).unwrap(), saved);

        #[cfg(feature = "profiling")]
        {
            let reads_transcript = |name: &str| {
                std::fs::read_to_string(fixture.path(name))
                    .unwrap()
                    .contains("claude.read_file")
            };
            assert!(reads_transcript("cold.json"));
            assert!(reads_transcript("direct.json"), "{period}");
            assert!(!reads_transcript("warm.json"), "{period}");
        }
    }
}

#[test]
fn calculate_mode_uses_primary_mythos_prices_from_the_embedded_snapshot() {
    for (model, expected) in [
        ("claude-mythos-5-1", 0.002175),
        ("claude-mythos-5-2", 0.00174),
        ("claude-mythos-preview", 0.002325),
    ] {
        let fixture = Fixture::new();
        fixture.write_file(
            "projects/project-a/session-a.jsonl",
            serde_json::json!({
                "timestamp": "2026-09-15T12:00:00Z",
                "sessionId": "session-a",
                "message": {
                    "id": "message-a",
                    "model": model,
                    "usage": {
                        "input_tokens": 100,
                        "output_tokens": 20,
                        "cache_creation_input_tokens": 10,
                        "cache_read_input_tokens": 200,
                    },
                },
            })
            .to_string(),
        );
        let output = claude_command(&fixture)
            .args([
                "claude",
                "session",
                "--json",
                "--mode",
                "calculate",
                "--offline",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}: {}",
            model,
            String::from_utf8_lossy(&output.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let cost = report["sessions"][0]["totalCost"].as_f64().unwrap();
        assert!((cost - expected).abs() < 1e-12, "{model}: {cost}");
    }
}

#[test]
fn missing_session_passes_json_null_through_jq() {
    let fixture = Fixture::new();
    fixture.create_dir_all("projects");
    let mut command = support::hermetic_command_with_tools(fixture.root(), &["jq"]);
    command.env("CLAUDE_CONFIG_DIR", fixture.root());
    let args = ["claude", "session", "--id", "missing", "--offline"];
    let plain = run_ccusage(&fixture, &[&args[..], &["--json"]].concat(), None);
    assert_eq!(plain.trim(), "null");
    let filtered = run_command(command, &[&args[..], &["--jq", ". == null"]].concat(), None);
    assert_eq!(filtered.trim(), "true");
}

#[test]
fn session_id_deduplicates_repeated_message_usage() {
    let fixture = Fixture::new();
    let messages = [
        r#"{"timestamp":"2026-09-15T12:00:00.000Z","sessionId":"session-a","requestId":"request-a","costUSD":1.25,"message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2}}}"#,
        r#"{"timestamp":"2026-09-15T12:00:01.000Z","sessionId":"session-a","requestId":"request-a","costUSD":1.25,"message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2}}}"#,
        r#"{"timestamp":"2026-09-15T12:00:02.000Z","sessionId":"session-a","requestId":"request-a","costUSD":1.25,"message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2}}}"#,
    ];
    fixture.write_file(
        "projects/project-a/session-a/chat.jsonl",
        messages.join("\n"),
    );

    let output = claude_command(&fixture)
        .args([
            "session",
            "--id",
            "session-a",
            "--json",
            "--mode",
            "display",
        ])
        .output()
        .expect("failed to run ccusage");

    assert!(
        output.status.success(),
        "ccusage session --id failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["totalCost"], 1.25);
    assert_eq!(json["totalTokens"], 12);
    assert_eq!(json["entries"].as_array().unwrap().len(), 1);
}

#[test]
fn session_counts_usage_written_with_json_whitespace() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/project-a/session-a/chat.jsonl",
        r#"{"type":"assistant","timestamp":"2026-09-11T12:00:00.000Z","sessionId":"session-a","message":{"id":"m1","model":"claude-sonnet-4-20250514","usage": {"input_tokens":100,"output_tokens":2}}}"#,
    );

    let output = claude_command(&fixture)
        .args([
            "claude",
            "session",
            "--offline",
            "--json",
            "--mode",
            "display",
        ])
        .output()
        .expect("failed to run ccusage");

    assert!(
        output.status.success(),
        "ccusage claude session --offline failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["sessions"][0]["inputTokens"], 100);
    assert_eq!(json["sessions"][0]["outputTokens"], 2);
    assert_eq!(json["totals"]["totalTokens"], 102);
}

#[test]
fn session_id_keeps_tied_timestamps_in_input_order_for_both_orders() {
    let fixture = Fixture::new();
    let lines = [
        ("2026-09-15T12:01:00.000Z", 1),
        ("2026-09-15T12:00:00.000Z", 2),
        ("2026-09-15T12:01:00.000Z", 3),
        ("2026-09-15T12:00:00.000Z", 4),
        ("2026-09-15T12:02:00.000Z", 5),
        ("2026-09-15T12:01:00.000Z", 6),
    ]
    .map(|(timestamp, input)| {
        format!(
            r#"{{"timestamp":"{timestamp}","sessionId":"session-a","requestId":"request-{input}","costUSD":0.5,"message":{{"id":"message-{input}","model":"claude-sonnet-4-20250514","usage":{{"input_tokens":{input},"output_tokens":1}}}}}}"#
        )
    });
    fixture.write_file("projects/project-a/session-a/chat.jsonl", lines.join("\n"));

    let entry_inputs = |order: &str| {
        let json: serde_json::Value = serde_json::from_str(&run_ccusage(
            &fixture,
            &[
                "claude",
                "session",
                "--id",
                "session-a",
                "--json",
                "--offline",
                "--order",
                order,
            ],
            None,
        ))
        .unwrap();
        json["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["inputTokens"].as_u64().unwrap())
            .collect::<Vec<_>>()
    };

    assert_eq!(entry_inputs("asc"), [2, 4, 1, 3, 6, 5]);
    assert_eq!(entry_inputs("desc"), [5, 1, 3, 6, 2, 4]);
}

fn write_two_model_session(fixture: &Fixture) {
    let messages = [
        r#"{"timestamp":"2026-09-15T12:00:00.000Z","sessionId":"session-a","requestId":"request-a","costUSD":0.25,"message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2}}}"#,
        r#"{"timestamp":"2026-09-15T12:01:00.000Z","sessionId":"session-a","requestId":"request-b","costUSD":1.5,"message":{"id":"message-b","model":"claude-opus-4-20250514","usage":{"input_tokens":30,"output_tokens":4,"cache_read_input_tokens":100}}}"#,
    ];
    fixture.write_file(
        "projects/project-a/session-a/chat.jsonl",
        messages.join("\n"),
    );
    fixture.write_file(
        "projects/project-b/session-b/chat.jsonl",
        r#"{"timestamp":"2026-09-15T13:00:00.000Z","sessionId":"session-b","requestId":"request-c","costUSD":9.0,"message":{"id":"message-c","model":"claude-sonnet-4-20250514","usage":{"input_tokens":999,"output_tokens":999}}}"#,
    );
}

#[test]
fn session_id_json_includes_model_breakdowns() {
    let fixture = Fixture::new();
    write_two_model_session(&fixture);

    let json: serde_json::Value = serde_json::from_str(&run_ccusage(
        &fixture,
        &[
            "claude",
            "session",
            "--id",
            "session-a",
            "--json",
            "--mode",
            "display",
            "--offline",
        ],
        None,
    ))
    .unwrap();

    assert_eq!(
        json["modelsUsed"],
        serde_json::json!(["claude-sonnet-4-20250514", "claude-opus-4-20250514"])
    );
    let breakdowns = json["modelBreakdowns"].as_array().unwrap();
    assert_eq!(breakdowns.len(), 2, "{json}");
    assert_eq!(breakdowns[0]["modelName"], "claude-opus-4-20250514");
    assert_eq!(breakdowns[0]["inputTokens"], 30);
    assert_eq!(breakdowns[0]["outputTokens"], 4);
    assert_eq!(breakdowns[0]["cacheReadTokens"], 100);
    assert_eq!(breakdowns[0]["cost"], 1.5);
    assert_eq!(breakdowns[1]["modelName"], "claude-sonnet-4-20250514");
    assert_eq!(breakdowns[1]["inputTokens"], 10);
    assert_eq!(breakdowns[1]["cost"], 0.25);
}

#[test]
fn session_id_table_honors_breakdown() {
    let fixture = Fixture::new();
    write_two_model_session(&fixture);

    let output = claude_command(&fixture)
        .env("COLUMNS", "200")
        .args([
            "claude",
            "session",
            "--id",
            "session-a",
            "--breakdown",
            "--mode",
            "display",
            "--offline",
            "--timezone",
            "UTC",
        ])
        .output()
        .expect("failed to run ccusage");
    assert!(
        output.status.success(),
        "ccusage claude session --id --breakdown failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    insta::assert_snapshot!(String::from_utf8(output.stdout).unwrap());
}

fn run_bounded_daily(fixture: &Fixture, extra_args: &[&str]) -> std::process::Output {
    let output = claude_command(fixture)
        .args([
            "claude",
            "daily",
            "--since",
            "20260910",
            "--timezone",
            "UTC",
            "--mode",
            "display",
            "--offline",
        ])
        .args(extra_args)
        .output()
        .expect("failed to run ccusage");
    assert!(
        output.status.success(),
        "ccusage claude daily failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
fn daily_since_totals_match_after_pruning_stale_files() {
    let fixture = Fixture::new();
    let entry = |timestamp: &str, id: &str, cost: f64| {
        format!(
            r#"{{"timestamp":"{timestamp}","sessionId":"{id}","requestId":"request-{id}","costUSD":{cost},"message":{{"id":"message-{id}","model":"claude-sonnet-4-20250514","usage":{{"input_tokens":10,"output_tokens":2}}}}}}"#
        )
    };

    let stale = fixture.write_file(
        "projects/project-a/stale.jsonl",
        entry("2026-09-01T12:00:00.000Z", "stale", 4.0),
    );
    let margin = fixture.write_file(
        "projects/project-a/margin.jsonl",
        entry("2026-09-10T08:00:00.000Z", "margin", 2.0),
    );
    let fresh = fixture.write_file(
        "projects/project-a/fresh.jsonl",
        [
            entry("2026-09-09T23:00:00.000Z", "fresh-before", 8.0),
            entry("2026-09-11T12:00:00.000Z", "fresh", 1.0),
        ]
        .join("\n"),
    );

    set_modified(&stale, instant("2026-09-01T12:00:00Z"));
    set_modified(&margin, instant("2026-09-09T06:00:00Z"));
    set_modified(&fresh, instant("2026-09-11T12:00:00Z"));

    let json_output = run_bounded_daily(&fixture, &["--json"]);
    let json: serde_json::Value = serde_json::from_slice(&json_output.stdout).unwrap();
    let days = json["daily"]
        .as_array()
        .unwrap()
        .iter()
        .map(|day| {
            (
                day["date"].as_str().unwrap().to_string(),
                day["totalCost"].as_f64().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        days,
        vec![
            ("2026-09-10".to_string(), 2.0),
            ("2026-09-11".to_string(), 1.0)
        ]
    );
    assert_eq!(json["totals"]["totalCost"], 3.0);
    assert_eq!(json["totals"]["totalTokens"], 24);

    let table_output = run_bounded_daily(&fixture, &[]);
    let table = String::from_utf8_lossy(&table_output.stdout);
    assert!(table.contains("2026-09-10"), "{table}");
    assert!(table.contains("2026-09-11"), "{table}");
    assert!(!table.contains("2026-09-01"), "{table}");
    assert!(!table.contains("2026-09-09"), "{table}");
    assert!(table.contains("$3.00"), "{table}");
}

#[test]
fn daily_uses_the_process_timezone_for_default_and_local_buckets() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/project-a/session-a.jsonl",
        r#"{"timestamp":"2026-09-11T23:30:00Z","sessionId":"session-a","message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":1,"output_tokens":2}}}"#,
    );

    for (timezone, expected_date) in [
        (&[][..], "2026-09-12"),
        (&["--timezone", "local"][..], "2026-09-12"),
        (&["--timezone", "UTC"][..], "2026-09-11"),
    ] {
        let output = claude_command(&fixture)
            .env("TZ", "Asia/Tokyo")
            .args(["claude", "daily", "--offline", "--json"])
            .args(timezone)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let days = json["daily"].as_array().unwrap();
        assert_eq!(days.len(), 1);
        assert_eq!(days[0]["date"], expected_date, "{timezone:?}");
    }
}

#[test]
fn daily_reads_a_mixed_shape_line_as_its_direct_entry_and_unwraps_agent_progress() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/project-a/session-a/chat.jsonl",
        [
            r#"{"timestamp":"2026-09-11T12:00:00.000Z","sessionId":"session-a","requestId":"request-direct","costUSD":1.0,"message":{"id":"message-direct","model":"claude-sonnet-4-20250514","usage":{"input_tokens":1,"output_tokens":2}},"data":{"message":{"timestamp":"2026-09-12T12:00:00.000Z","requestId":"request-shadow","costUSD":5.0,"message":{"id":"message-shadow","model":"claude-sonnet-4-20250514","usage":{"input_tokens":100,"output_tokens":200}}}}}"#,
            r#"{"type":"progress","sessionId":"session-a","data":{"message":{"timestamp":"2026-09-12T12:00:00.000Z","requestId":"request-wrapped","costUSD":2.0,"message":{"id":"message-wrapped","model":"claude-sonnet-4-20250514","usage":{"input_tokens":3,"output_tokens":4}}}}}"#,
        ]
        .join("\n"),
    );

    let output = run_bounded_daily(&fixture, &["--json"]);
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let days = json["daily"]
        .as_array()
        .unwrap()
        .iter()
        .map(|day| {
            (
                day["date"].as_str().unwrap().to_string(),
                day["totalTokens"].as_u64().unwrap(),
                day["totalCost"].as_f64().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        days,
        vec![
            ("2026-09-11".to_string(), 3, 1.0),
            ("2026-09-12".to_string(), 7, 2.0),
        ]
    );
    assert_eq!(json["totals"]["totalTokens"], 10);
    assert_eq!(json["totals"]["totalCost"], 3.0);
}

#[cfg(unix)]
#[test]
fn claude_daily_counts_a_symlinked_project_directory() {
    let fixture = Fixture::new();
    fixture.write_file(
        "transcripts/session-a.jsonl",
        usage_line(
            "2026-09-11T12:00:00Z",
            "session-a",
            "message-a",
            "request-a",
            1.0,
        ),
    );
    fixture.create_dir_all("projects");
    std::os::unix::fs::symlink(
        fixture.path("transcripts"),
        fixture.path("projects/project-a"),
    )
    .unwrap();

    let output = run_ccusage(&fixture, &["claude", "daily", "--offline", "--json"], None);
    let report: serde_json::Value = serde_json::from_str(&output).unwrap();

    assert_eq!(report["totals"]["totalTokens"], 12);
}

fn run_ccusage(fixture: &Fixture, args: &[&str], stdin: Option<&str>) -> String {
    run_command(claude_command(fixture), args, stdin)
}

fn run_command(command: std::process::Command, args: &[&str], stdin: Option<&str>) -> String {
    String::from_utf8(run_command_output(command, args, stdin).stdout)
        .expect("ccusage stdout is UTF-8")
}

fn run_ccusage_output(
    fixture: &Fixture,
    args: &[&str],
    stdin: Option<&str>,
) -> std::process::Output {
    run_command_output(claude_command(fixture), args, stdin)
}

fn run_command_output(
    mut command: std::process::Command,
    args: &[&str],
    stdin: Option<&str>,
) -> std::process::Output {
    use std::io::Write as _;

    let mut child = command
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("failed to run ccusage");
    let mut child_stdin = child.stdin.take().expect("piped ccusage stdin");
    child_stdin
        .write_all(stdin.unwrap_or_default().as_bytes())
        .expect("write ccusage input");
    drop(child_stdin);
    let output = child.wait_with_output().expect("wait for ccusage output");
    assert!(
        output.status.success(),
        "ccusage {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn statusline_output(fixture: &Fixture, model: &str, flags: &[&str]) -> std::process::Output {
    let hook = serde_json::json!({
        "session_id": "session-now",
        "transcript_path": fixture.path("transcript.jsonl"),
        "model": {"display_name": model},
        "cost": {"total_cost_usd": 1.0}
    })
    .to_string();
    let mut command = claude_command(fixture);
    command
        .env("TMP", fixture.path("tmp"))
        .env("TEMP", fixture.path("tmp"))
        .args(["claude", "statusline", "--offline"]);
    run_command_output(command, flags, Some(&hook))
}

#[test]
fn statusline_rejects_session_paths_as_cache_names() {
    let fixture = Fixture::new();
    let transcript = fixture.write_file("transcript.jsonl", "");
    let outside = fixture.write_file("tmp/outside.lock", "unchanged");
    let cache_dir = fixture.path("tmp/ccusage-semaphore");
    for session in ["../outside", "nested/child", r"..\outside", "c:drive"] {
        let mut command = claude_command(&fixture);
        command
            .env("TMP", fixture.path("tmp"))
            .env("TEMP", fixture.path("tmp"));
        let output = run_command_output(
            command,
            &["claude", "statusline", "--offline", "--cache"],
            Some(&statusline_hook(session, &transcript)),
        );
        assert!(String::from_utf8(output.stdout).unwrap().contains("Model"));
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "unchanged");
        assert!(!cache_dir.exists(), "{session}");
    }
}

#[test]
#[cfg(unix)]
fn statusline_leaves_shared_legacy_entries_behind_on_upgrade() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let transcript = fixture.write_file("transcript.jsonl", "");
    let dir = fixture.create_dir_all("tmp/ccusage-semaphore");
    let previous = serde_json::json!({
        "date": "2026-01-01T00:00:00Z",
        "lastOutput": "Untrusted",
        "lastUpdateTime": 0,
        "transcriptPath": transcript,
        "transcriptMtime": 0,
        "isUpdating": true,
        "pid": std::process::id()
    })
    .to_string();
    let old = fixture.write_file("tmp/ccusage-semaphore/session-now.lock", &previous);
    let legacy = std::fs::File::options()
        .read(true)
        .write(true)
        .open(&old)
        .unwrap();
    legacy.try_lock().unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o775)).unwrap();
    for model in ["First", "Second"] {
        let output = statusline_output(&fixture, model, &["--cache", "--refresh-interval", "600"]);
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains(model), "{text}");
    }
    assert_eq!(std::fs::read_to_string(old).unwrap(), previous);
    let mut directories = ccusage_test_support::read_fixture_dir(&fixture.path("tmp"))
        .unwrap()
        .map(|item| item.unwrap().path())
        .filter(|path| path != &dir && path.join("session-now.lock").is_file());
    let private = directories.next().expect("private cache directory");
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(private.join("session-now.lock")).unwrap()).unwrap();
    assert!(saved["lastOutput"].as_str().unwrap().contains("First"));
    assert_eq!(
        std::fs::metadata(private).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(directories.next().is_none());
}

#[test]
#[cfg(unix)]
fn statusline_does_not_follow_a_link_in_the_cache_path() {
    use std::os::unix::fs::symlink;

    for part in ["directory", "entry", "writer"] {
        let fixture = Fixture::new();
        fixture.write_file("transcript.jsonl", "");
        let outside = fixture.write_file("outside/session-now.lock", "unchanged");
        let dir = fixture.path("tmp/ccusage-semaphore");
        if part == "directory" {
            fixture.create_dir_all("tmp");
            symlink(outside.parent().unwrap(), &dir).unwrap();
        } else {
            fixture.create_dir_all("tmp/ccusage-semaphore");
            let extension = if part == "entry" { "lock" } else { "writer" };
            symlink(&outside, dir.join(format!("session-now.{extension}"))).unwrap();
        }
        let output = statusline_output(&fixture, "Fresh", &["--cache", "--debug"]);
        assert!(String::from_utf8(output.stdout).unwrap().contains("Fresh"));
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .contains("statusline cache unavailable")
        );
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "unchanged");
        if part == "writer" {
            assert!(!dir.join("session-now.lock").exists());
        }
    }
}

#[test]
fn statusline_rounds_an_exact_half_percent_up() {
    let fixture = Fixture::new();
    let path = fixture.write_file("transcript.jsonl", "");
    let input = serde_json::json!({
        "session_id":"half",
        "transcript_path":path,
        "model":{"display_name":"Example"},
        "cost":{"total_cost_usd":0.0},
        "context_window":{"total_input_tokens":29_000,"context_window_size":200_000},
    })
    .to_string();
    let output = run_command(
        claude_command(&fixture),
        &["claude", "statusline", "--offline", "--no-cache"],
        Some(&input),
    );
    assert!(output.contains("29,000 (15%)"), "{output}");
}

#[test]
fn statusline_cache_keeps_history_but_uses_the_current_hook() {
    let fixture = Fixture::new();
    let transcript = fixture.write_file(
        "projects/p/session-now.jsonl",
        serde_json::json!({
            "timestamp": NOW, "sessionId": "session-now", "costUSD": 7.25,
            "message": {
                "id": "m", "model": "fixture-model",
                "usage": {"input_tokens": 100_000, "output_tokens": 20_000}
            }
        })
        .to_string(),
    );
    let cache = fixture.path("tmp/ccusage-semaphore/session-now.lock");
    let render = |model: &str, cost: f64, tokens: u64, source: &str, rate: f64, now: &str| {
        let hook = serde_json::json!({
            "session_id": "session-now",
            "transcript_path": transcript,
            "model": {"display_name": model},
            "effort": {"level": "high"},
            "cost": {"total_cost_usd": cost},
            "context_window": {"total_input_tokens": tokens, "context_window_size": 200_000},
        })
        .to_string();
        let config = fixture.write_file(
            "pricing.json",
            serde_json::json!({
                "defaults": {"pricingOverrides": {"fixture-model": {
                    "inputCostPerToken": rate,
                    "outputCostPerToken": 0.000015,
                }}}
            })
            .to_string(),
        );
        let mut command = claude_command(&fixture);
        command
            .env("CCUSAGE_TEST_NOW", now)
            .env("TMP", fixture.path("tmp"))
            .env("TEMP", fixture.path("tmp"));
        run_command(
            command,
            &[
                "--mode",
                "calculate",
                "claude",
                "statusline",
                "--offline",
                "--cache",
                "--refresh-interval",
                "600",
                "--timezone",
                "UTC",
                "--cost-source",
                source,
                "--config",
                config.to_str().unwrap(),
            ],
            Some(&hook),
        )
    };

    let first = render("First", 1.23, 10_000, "cc", 0.000003, NOW);
    assert!(first.contains("$1.23 session / $0.60 today"), "{first}");
    let saved = std::fs::read(&cache).unwrap();
    let next = render("Next", 3.45, 100_000, "cc", 0.000003, NOW);
    assert!(next.contains("Next (high)"), "{next}");
    assert!(next.contains("$3.45 session / $0.60 today"), "{next}");
    assert!(next.contains("100,000 (50%)"), "{next}");
    assert_eq!(std::fs::read(&cache).unwrap(), saved);

    let both = render("Next", 3.45, 100_000, "both", 0.000003, NOW);
    assert!(both.contains("($3.45 cc / $0.60 ccusage)"), "{both}");
    let revised = render("Next", 3.45, 100_000, "both", 0.000004, NOW);
    assert!(
        revised.contains("$0.70 ccusage) session / $0.70 today"),
        "{revised}"
    );
    let tomorrow = render(
        "Next",
        3.45,
        100_000,
        "both",
        0.000004,
        "2026-09-13T00:00:00Z",
    );
    assert!(
        tomorrow.contains("$0.00 today / No active block"),
        "{tomorrow}"
    );
}

#[test]
fn a_different_claude_root_cannot_reuse_another_projects_history() {
    let fixture = Fixture::new();
    let transcript = fixture.write_file(
        "projects/p/session-now.jsonl",
        usage_line(NOW, "session-now", "one", "first", 0.25),
    );
    fixture.write_file(
        "other/projects/p/second.jsonl",
        usage_line(NOW, "second", "two", "second", 0.75),
    );
    let render = |root: &std::path::Path, relative: bool| {
        let mut command = claude_command_at_now(&fixture);
        command
            .current_dir(root)
            .env(
                "CLAUDE_CONFIG_DIR",
                if relative {
                    std::path::Path::new(".")
                } else {
                    root
                },
            )
            .env("TMP", fixture.path("tmp"))
            .env("TEMP", fixture.path("tmp"));
        run_command(
            command,
            &[
                "claude",
                "statusline",
                "--offline",
                "--cache",
                "--refresh-interval",
                "600",
                "--timezone",
                "UTC",
            ],
            Some(&statusline_hook("session-now", &transcript)),
        )
    };
    for relative in [false, true] {
        let first = render(fixture.root(), relative);
        assert!(first.contains("$0.25 today"), "{first}");
        let next = render(&fixture.path("other"), relative);
        assert!(next.contains("$0.75 today"), "{next}");
    }
}

#[test]
fn statusline_cache_follows_the_report_day_when_the_process_zone_changes() {
    let fixture = Fixture::new();
    let transcript = fixture.write_file(
        "projects/p/s.jsonl",
        [
            usage_line("2026-09-11T23:30:00Z", "s", "a", "req-a", 1.0),
            usage_line("2026-09-12T01:00:00Z", "s", "b", "req-b", 2.0),
            usage_line("2026-09-12T11:59:00Z", "s", "c", "req-c", 4.0),
        ]
        .join("\n"),
    );
    let hook = statusline_hook("s", &transcript);
    let other = usage_line("2026-09-12T11:59:00Z", "other", "d", "req-d", 8.0);
    for (tz, flag, total) in [
        ("UTC", None, "$6.00 today"),
        ("Europe/London", None, "$7.00 today"),
        ("America/Los_Angeles", Some("local"), "$4.00 today"),
        ("America/Los_Angeles", Some("UTC"), "$6.00 today"),
        ("UTC", Some("Europe/London"), "$7.00 today"),
        ("EST5EDT,M3.2.0/2,M11.1.0/2", None, "$4.00 today"),
        ("", None, "$6.00 today"),
    ] {
        for extra in ["", other.as_str()] {
            fixture.write_file("projects/p/other.jsonl", extra);
            let mut command = claude_command_at_now(&fixture);
            command
                .env("TZ", tz)
                .env("TMP", fixture.path("tmp"))
                .env("TEMP", fixture.path("tmp"))
                .args([
                    "claude",
                    "statusline",
                    "--offline",
                    "--cache",
                    "--refresh-interval",
                    "600",
                ]);
            if let Some(zone) = flag {
                command.args(["--timezone", zone]);
            }
            let rendered = run_command(command, &[], Some(&hook));
            assert!(rendered.contains(total), "{tz} {flag:?} {rendered}");
        }
    }
}

fn cached_statusline_now(fixture: &Fixture, transcript: &std::path::Path) -> String {
    let mut command = claude_command_at_now(fixture);
    command
        .env("TMP", fixture.path("tmp"))
        .env("TEMP", fixture.path("tmp"));
    run_command(
        command,
        &[
            "claude",
            "statusline",
            "--offline",
            "--cache",
            "--refresh-interval",
            "600",
            "--timezone",
            "UTC",
        ],
        Some(&statusline_hook("session-now", transcript)),
    )
}

fn assert_history_refresh(fixture: &Fixture, transcript: &std::path::Path, expected: &str) {
    let cache = fixture.path("tmp/ccusage-semaphore/session-now.lock");
    let previous = std::fs::read(&cache).unwrap();
    let writer = std::fs::File::options()
        .read(true)
        .write(true)
        .open(cache.with_extension("writer"))
        .unwrap();
    writer.try_lock().unwrap();
    let concurrent = cached_statusline_now(fixture, transcript);
    writer.unlock().unwrap();
    assert!(concurrent.contains(expected), "{concurrent}");
    assert_eq!(std::fs::read(&cache).unwrap(), previous);

    let next = cached_statusline_now(fixture, transcript);
    assert!(next.contains(expected), "{next}");
    assert_ne!(std::fs::read(&cache).unwrap(), previous);
    let replaced = std::fs::read(&cache).unwrap();
    assert_eq!(cached_statusline_now(fixture, transcript), next);
    assert_eq!(std::fs::read(&cache).unwrap(), replaced);
}

#[test]
fn statusline_refreshes_history_after_an_append_with_the_same_modification_time() {
    let fixture = Fixture::new();
    let event = |id: &str| {
        serde_json::json!({
            "timestamp": NOW, "sessionId": "session-now", "costUSD": 0.25,
            "message": {"id":id, "model":"fixture-model", "usage":{"input_tokens":5, "output_tokens":1}}
        }).to_string()
    };
    let file = "projects/p/session-now.jsonl";
    let transcript = fixture.write_file(file, event("one"));
    set_modified(&transcript, instant(NOW));
    let first = cached_statusline_now(&fixture, &transcript);
    assert!(first.contains("$0.25 today"), "{first}");
    fixture.write_file(file, format!("{}\n{}\n", event("one"), event("two")));
    set_modified(&transcript, instant(NOW));
    assert_history_refresh(&fixture, &transcript, "$0.50 today");
}

#[test]
fn statusline_refreshes_other_sessions_after_clock_rollback() {
    let fixture = Fixture::new();
    let transcript = fixture.write_file(
        "projects/p/session-now.jsonl",
        usage_line(NOW, "session-now", "one", "first", 0.25),
    );
    let first = cached_statusline_now(&fixture, &transcript);
    assert!(first.contains("$0.25 today"), "{first}");
    fixture.write_file(
        "projects/p/other.jsonl",
        usage_line(NOW, "other", "two", "second", 0.75),
    );
    assert_eq!(cached_statusline_now(&fixture, &transcript), first);

    let path = fixture.path("tmp/ccusage-semaphore/session-now.lock");
    let mut entry: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    entry["lastUpdateTime"] = (entry["lastUpdateTime"].as_u64().unwrap() + 3_600_000).into();
    std::fs::write(&path, serde_json::to_vec(&entry).unwrap()).unwrap();
    assert_history_refresh(&fixture, &transcript, "$1.00 today");
}

#[test]
fn statusline_only_reuses_and_writes_the_cache_when_enabled() {
    let fixture = Fixture::new();
    fixture.write_file("transcript.jsonl", "");
    let cache = fixture.path("tmp/ccusage-semaphore/session-now.lock");
    let render = |flag: &str, model: &str, interval: &str| {
        let output = statusline_output(&fixture, model, &[flag, "--refresh-interval", interval]);
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(render("--no-cache", "First", "600").contains("First"));
    assert!(!cache.parent().unwrap().exists());
    let cached = render("--cache", "Second", "600");
    let saved = std::fs::read(&cache).unwrap();
    assert!(cached.contains("Second"));
    assert!(render("--no-cache", "Third", "600").contains("Third"));
    assert_eq!(std::fs::read(&cache).unwrap(), saved);
    assert!(render("--cache", "Fourth", "600").contains("Fourth"));
    assert_eq!(std::fs::read(&cache).unwrap(), saved);
    assert!(render("--cache", "Fifth", "0").contains("Fifth"));
    assert_ne!(std::fs::read(&cache).unwrap(), saved);
}

#[test]
fn statusline_detects_transcript_changes_before_and_at_the_unix_epoch() {
    let fixture = Fixture::new();
    let cache = fixture.path("tmp/ccusage-semaphore/session-now.lock");
    let render = |model: &str| {
        let output = statusline_output(&fixture, model, &["--cache", "--refresh-interval", "600"]);
        assert!(String::from_utf8(output.stdout).unwrap().contains(model));
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&cache).unwrap()).unwrap()["lastOutput"]
            .as_str().unwrap().to_owned()
    };
    let transcript = fixture.write_file("transcript.jsonl", "");
    set_modified(&transcript, instant("1969-12-31T00:00:00Z"));
    let first = render("First");
    assert!(first.contains("First"));
    assert_eq!(render("Unchanged"), first);
    set_modified(&transcript, instant("1969-12-31T23:59:59.999500Z"));
    assert!(render("LastMillisecond").contains("LastMillisecond"));
    set_modified(&transcript, instant("1969-12-31T23:59:59.999900Z"));
    assert!(render("BeforeEpoch").contains("BeforeEpoch"));
    set_modified(&transcript, instant("1970-01-01T00:00:00Z"));
    assert!(render("Epoch").contains("Epoch"));
    std::fs::remove_file(transcript).unwrap();
    assert!(render("Missing").contains("Missing"));
}

#[test]
fn statusline_detects_two_transcript_writes_in_one_millisecond() {
    let fixture = Fixture::new();
    let transcript = fixture.write_file("transcript.jsonl", "");
    let cache = fixture.path("tmp/ccusage-semaphore/session-now.lock");
    let render = |model: &str| {
        let output = statusline_output(&fixture, model, &["--cache", "--refresh-interval", "600"]);
        assert!(String::from_utf8(output.stdout).unwrap().contains(model));
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&cache).unwrap()).unwrap()["lastOutput"]
            .as_str().unwrap().to_owned()
    };
    set_modified(&transcript, instant("2026-01-01T00:00:00.000100Z"));
    assert!(render("First").contains("First"));
    set_modified(&transcript, instant("2026-01-01T00:00:00.000900Z"));
    let second = render("Second");
    assert!(second.contains("Second"), "{second}");
    assert_eq!(render("Unchanged"), second);
}

#[test]
fn statusline_reports_cache_failures_once_only_in_debug_mode() {
    let blocked_parent = Fixture::new();
    blocked_parent.write_file("tmp/ccusage-semaphore", "not a directory");
    let blocked_file = Fixture::new();
    blocked_file.create_dir_all("tmp/ccusage-semaphore/session-now.lock");
    for fixture in [&blocked_parent, &blocked_file] {
        fixture.write_file("transcript.jsonl", "");
        let quiet = statusline_output(fixture, "Quiet", &["--cache"]);
        assert!(String::from_utf8(quiet.stdout).unwrap().contains("Quiet"));
        assert!(quiet.stderr.is_empty());
        let debug = statusline_output(fixture, "Debug", &["--cache", "--debug"]);
        assert!(String::from_utf8(debug.stdout).unwrap().contains("Debug"));
        let stderr = String::from_utf8(debug.stderr).unwrap();
        assert_eq!(
            stderr.matches("statusline cache unavailable").count(),
            1,
            "{stderr}"
        );
        let bypass = statusline_output(fixture, "Bypass", &["--no-cache", "--debug"]);
        assert!(bypass.stderr.is_empty());
    }
}

#[test]
fn statusline_renders_without_overwriting_another_updater() {
    let fixture = Fixture::new();
    let transcript = fixture.write_file("transcript.jsonl", "");
    let marker = serde_json::json!({
        "date": "2026-01-01T00:00:00Z",
        "lastOutput": "",
        "lastUpdateTime": 0,
        "transcriptPath": transcript,
        "transcriptMtime": 0,
        "isUpdating": true,
        "pid": std::process::id()
    })
    .to_string();
    let path = fixture.write_file("tmp/ccusage-semaphore/session-now.lock", &marker);
    let owner = std::fs::File::options()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    owner.try_lock().unwrap();
    let output = statusline_output(&fixture, "Concurrent", &["--cache", "--debug"]);
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("Concurrent")
    );
    // NOTE(2026-12-25, #2818): Parallel tests can fork with this descriptor open. Closing our copy alone can leave the lock held until exec.
    owner.unlock().unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), marker);
    assert!(output.stderr.is_empty());

    let refreshed = statusline_output(
        &fixture,
        "Refreshed",
        &["--cache", "--refresh-interval", "600"],
    );
    assert!(String::from_utf8_lossy(&refreshed.stdout).contains("Refreshed"));
    let saved = std::fs::read(&path).unwrap();
    let cached = statusline_output(
        &fixture,
        "Cached",
        &["--cache", "--refresh-interval", "600"],
    );
    assert!(String::from_utf8_lossy(&cached.stdout).contains("Cached"));
    assert_eq!(std::fs::read(&path).unwrap(), saved);
}

#[test]
fn statusline_emits_one_warning_across_repeated_usage_loads() {
    let fixture = Fixture::new();
    let transcript = fixture.write_file(
        "projects/project-a/session-now.jsonl",
        concat!(r#"{"message":{"usage":{"SECRET_CANARY":"#, "\n"),
    );
    let hook = serde_json::json!({
        "session_id": "session-now",
        "transcript_path": transcript,
        "model": {"display_name": "Model"},
    })
    .to_string();
    for cost_source in ["ccusage", "cc"] {
        let output = run_ccusage_output(
            &fixture,
            &[
                "claude",
                "statusline",
                "--offline",
                "--no-cache",
                "--cost-source",
                cost_source,
                "--timezone",
                "UTC",
            ],
            Some(&hook),
        );
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(
            stderr
                .lines()
                .filter(|line| line.contains("invalid data"))
                .count(),
            1,
            "{stderr}"
        );
        assert!(stderr.contains("skipped 1 record in 1 input"), "{stderr}");
        assert!(!stderr.contains("SECRET_CANARY"));
        assert!(
            String::from_utf8(output.stdout)
                .unwrap()
                .contains("session")
        );
    }
}

#[test]
fn a_transcript_line_left_cut_short_is_warned_about_however_recently_it_was_written() {
    let fixture = Fixture::new();
    let transcript = fixture.write_file(
        "projects/project-a/session-now.jsonl",
        format!(
            "{}\n{}",
            usage_line(
                "2026-01-02T00:00:00.000Z",
                "session-now",
                "msg-a",
                "req-a",
                0.5
            ),
            r#"{"timestamp":"2026-01-02T00:00:01.000Z","message":{"usage":{"input_tok"#
        ),
    );
    let hook = serde_json::json!({
        "session_id": "session-now",
        "transcript_path": transcript,
        "model": {"display_name": "Model"},
    })
    .to_string();

    let daily = run_ccusage_output(
        &fixture,
        &[
            "claude",
            "daily",
            "--offline",
            "--json",
            "--timezone",
            "UTC",
        ],
        None,
    );
    let statusline = run_ccusage_output(
        &fixture,
        &[
            "claude",
            "statusline",
            "--offline",
            "--no-cache",
            "--cost-source",
            "ccusage",
            "--timezone",
            "UTC",
        ],
        Some(&hook),
    );

    let report: serde_json::Value = serde_json::from_slice(&daily.stdout).unwrap();
    assert_eq!(report["totals"]["totalCost"], 0.5);
    for output in [daily, statusline] {
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.contains("WARN  claude: skipped 1 record in 1 input (invalid data)"),
            "{stderr}"
        );
    }
}

#[test]
fn statusline_debug_includes_sanitized_skip_samples() {
    let fixture = Fixture::new();
    let transcript = fixture.write_file(
        "projects/project-a/session-now.jsonl",
        concat!(r#"{"message":{"usage":{"SECRET_CANARY":"#, "\n"),
    );
    let hook = serde_json::json!({
        "session_id": "session-now",
        "transcript_path": transcript,
        "model": {"display_name": "Model"},
    })
    .to_string();
    let output = run_ccusage_output(
        &fixture,
        &[
            "claude",
            "statusline",
            "--offline",
            "--no-cache",
            "--cost-source",
            "cc",
            "--debug",
            "--timezone",
            "UTC",
        ],
        Some(&hook),
    );
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("session-now.jsonl:1"), "{stderr}");
    assert!(stderr.contains("skipped 1 record in 1 input"), "{stderr}");
    assert!(!stderr.contains("SECRET_CANARY"), "{stderr}");
}

fn assert_output_ignores_mtimes(
    command: impl Fn() -> std::process::Command,
    files: &[std::path::PathBuf],
    fresh_mtime: Instant,
    args: &[&str],
    stdin: Option<&str>,
) -> String {
    let stale = run_command(command(), args, stdin);
    for file in files {
        set_modified(file, fresh_mtime);
    }
    let fresh = run_command(command(), args, stdin);
    assert_eq!(stale, fresh, "ccusage {args:?} depends on file mtimes");
    fresh
}

fn usage_line(timestamp: &str, session: &str, message: &str, request: &str, cost: f64) -> String {
    format!(
        r#"{{"timestamp":"{timestamp}","sessionId":"{session}","requestId":"{request}","costUSD":{cost},"message":{{"id":"{message}","model":"claude-sonnet-4-20250514","usage":{{"input_tokens":10,"output_tokens":2}}}}}}"#
    )
}

fn sidechain_line(
    timestamp: &str,
    session: &str,
    message: &str,
    request: &str,
    cost: f64,
) -> String {
    usage_line(timestamp, session, message, request, cost).replacen(
        '{',
        r#"{"isSidechain":true,"#,
        1,
    )
}

#[test]
fn bounded_reports_keep_restored_progress_entries() {
    let fixture = Fixture::new();
    let old = "2026-09-01T12:00:00Z";
    let inner = usage_line("2026-09-11T12:00:00Z", "session-a", "m", "r", 1.5);
    let file = fixture.write_file(
        "projects/project-a/session-a.jsonl",
        format!(
            r#"{{"sessionId":"session-a","timestamp":"{old}","type":"progress","data":{{"message":{inner}}}}}"#
        ),
    );
    for report in ["daily", "weekly", "monthly", "session"] {
        for format in [Some("--json"), None] {
            set_modified(&file, instant(old));
            let mut args = vec![
                "claude",
                report,
                "--since",
                "20260910",
                "--timezone",
                "UTC",
                "--offline",
            ];
            args.extend(format);
            let output = assert_output_ignores_mtimes(
                || claude_command(&fixture),
                std::slice::from_ref(&file),
                instant(NOW),
                &args,
                None,
            );
            if format.is_some() {
                let json: serde_json::Value = serde_json::from_str(&output).unwrap();
                assert_eq!(json["totals"]["totalTokens"], 12, "{output}");
                assert_eq!(json["totals"]["totalCost"], 1.5, "{output}");
            } else {
                assert!(output.contains("$1.50"), "{output}");
            }
        }
    }
}

#[test]
fn bounded_reports_dedupe_sidechain_replays_of_parents_in_stale_files() {
    let fixture = Fixture::new();
    let parent = fixture.write_file(
        "projects/project-a/session-a.jsonl",
        usage_line(
            "2026-09-01T12:00:00.000Z",
            "session-a",
            "msg-parent",
            "req-parent",
            1.0,
        ),
    );
    let sidechain = fixture.write_file(
        "projects/project-a/session-a/subagents/agent-a.jsonl",
        [
            sidechain_line(
                "2026-09-11T12:00:00.000Z",
                "session-a",
                "msg-parent",
                "req-replay",
                2.0,
            ),
            sidechain_line(
                "2026-09-11T12:05:00.000Z",
                "session-a",
                "msg-answer",
                "req-answer",
                1.0,
            ),
        ]
        .join("\n"),
    );
    let files = [parent.clone(), sidechain.clone()];

    for command in ["daily", "weekly", "monthly", "session"] {
        set_modified(&parent, instant("2026-09-01T12:00:00Z"));
        set_modified(&sidechain, instant("2026-09-11T12:05:00Z"));
        let output = assert_output_ignores_mtimes(
            || claude_command(&fixture),
            &files,
            instant(NOW),
            &[
                "claude",
                command,
                "--since",
                "20260910",
                "--timezone",
                "UTC",
                "--mode",
                "display",
                "--offline",
                "--json",
            ],
            None,
        );
        if command == "daily" {
            let json: serde_json::Value = serde_json::from_str(&output).unwrap();
            assert_eq!(json["totals"]["totalCost"], 1.0, "{output}");
        }
    }
}

#[test]
fn bounded_unified_sessions_count_only_in_window_usage_of_old_subagent_files() {
    let fixture = Fixture::new();
    let parent = fixture.write_file(
        "projects/project-a/session-b.jsonl",
        usage_line(
            "2026-09-11T12:00:00.000Z",
            "session-b",
            "msg-recent",
            "req-recent",
            1.0,
        ),
    );
    let subagent = fixture.write_file(
        "projects/project-a/session-b/subagents/agent-b.jsonl",
        sidechain_line(
            "2026-09-01T12:00:00.000Z",
            "session-b",
            "msg-old",
            "req-old",
            2.0,
        ),
    );

    set_modified(&parent, instant("2026-09-11T12:00:00Z"));
    set_modified(&subagent, instant("2026-09-01T12:00:00Z"));

    let output = assert_output_ignores_mtimes(
        || claude_command(&fixture),
        &[parent, subagent],
        instant(NOW),
        &[
            "session",
            "--since",
            "20260910",
            "--timezone",
            "UTC",
            "--mode",
            "display",
            "--offline",
            "--json",
        ],
        None,
    );
    let json: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(json["totals"]["totalCost"], 1.0, "{output}");
}

#[test]
fn unified_sessions_count_the_in_window_usage_of_a_session_active_past_until() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/project-a/session-e.jsonl",
        [
            usage_line(
                "2026-09-11T23:30:00.000Z",
                "session-e",
                "msg-in-window",
                "req-in-window",
                1.0,
            ),
            usage_line(
                "2026-09-12T00:30:00.000Z",
                "session-e",
                "msg-after-until",
                "req-after-until",
                2.0,
            ),
        ]
        .join("\n"),
    );
    let report = |command: &[&str]| {
        let mut args = command.to_vec();
        args.extend([
            "--since",
            "20260911",
            "--until",
            "20260911",
            "--timezone",
            "UTC",
            "--mode",
            "display",
            "--offline",
            "--json",
        ]);
        let output = run_ccusage(&fixture, &args, None);
        serde_json::from_str::<serde_json::Value>(&output).unwrap()["totals"]["totalCost"].clone()
    };

    assert_eq!(report(&["session"]), 1.0);
    assert_eq!(report(&["claude", "session"]), 1.0);
}

#[test]
fn claude_sessions_fold_workflow_runs_into_their_parent_session() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/project-a/session-a.jsonl",
        usage_line(
            "2026-09-11T10:00:00.000Z",
            "session-a",
            "msg-main",
            "req-main",
            1.0,
        ),
    );
    fixture.write_file(
        "projects/project-a/session-a/subagents/agent-b.jsonl",
        sidechain_line(
            "2026-09-11T10:03:00.000Z",
            "session-a",
            "msg-subagent",
            "req-subagent",
            2.0,
        ),
    );
    fixture.write_file(
        "projects/project-a/session-a/subagents/workflows/wf_1/agent-c.jsonl",
        sidechain_line(
            "2026-09-11T10:05:00.000Z",
            "session-a",
            "msg-workflow",
            "req-workflow",
            4.0,
        ),
    );

    let output = run_ccusage(
        &fixture,
        &[
            "claude",
            "session",
            "--timezone",
            "UTC",
            "--mode",
            "display",
            "--offline",
            "--json",
        ],
        None,
    );
    let json: serde_json::Value = serde_json::from_str(&output).unwrap();
    let sessions = json["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 1, "{output}");
    assert_eq!(sessions[0]["sessionId"], "session-a", "{output}");
    assert_eq!(sessions[0]["projectPath"], "project-a", "{output}");
    assert_eq!(sessions[0]["totalCost"], 7.0, "{output}");
}

#[test]
fn no_cost_preserves_projects_named_like_cost_fields() {
    let fixture = Fixture::new();
    let names = ["cost", "totalCost", "costUSD", "costPerHour", "storedCost"];
    for name in names {
        fixture.write_file(
            format!("projects/{name}/{name}.jsonl"),
            usage_line(
                "2026-09-11T10:00:00Z",
                name,
                &format!("msg-{name}"),
                &format!("req-{name}"),
                1.0,
            ),
        );
    }
    let report = |extra: &[&str]| {
        let mut args = vec![
            "claude",
            "daily",
            "--instances",
            "--mode",
            "display",
            "--offline",
            "--json",
        ];
        args.extend_from_slice(extra);
        serde_json::from_str::<serde_json::Value>(&run_ccusage(&fixture, &args, None)).unwrap()
    };
    let priced = report(&[]);
    let hidden = report(&["--no-cost"]);
    for name in names {
        let row = &priced["projects"][name][0];
        let filtered = &hidden["projects"][name][0];
        assert_eq!(row["totalCost"], 1.0, "{name} in {priced}");
        assert_eq!(filtered["totalTokens"], 12, "{name} in {hidden}");
        assert!(filtered.get("totalCost").is_none());
    }
}

#[test]
fn reads_transcripts_below_a_config_directory_named_under_projects() {
    let fixture = Fixture::new();
    let config_dir = fixture.root().join("projects/cfg");
    fixture.write_file(
        "projects/cfg/projects/myproj/session-1.jsonl",
        usage_line(
            "2026-09-11T10:00:00.000Z",
            "session-1",
            "msg-main",
            "req-main",
            1.0,
        ),
    );
    let command = || {
        let mut command = support::hermetic_command(fixture.root());
        command.env("CLAUDE_CONFIG_DIR", &config_dir);
        command
    };

    let session: serde_json::Value = serde_json::from_str(&run_command(
        command(),
        &[
            "claude",
            "session",
            "--timezone",
            "UTC",
            "--mode",
            "display",
            "--offline",
            "--json",
        ],
        None,
    ))
    .unwrap();
    let sessions = session["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 1, "{session}");
    assert_eq!(sessions[0]["sessionId"], "session-1", "{session}");
    assert_eq!(sessions[0]["projectPath"], "myproj", "{session}");

    let daily: serde_json::Value = serde_json::from_str(&run_command(
        command(),
        &[
            "claude",
            "daily",
            "--timezone",
            "UTC",
            "--mode",
            "display",
            "--offline",
            "--json",
            "--instances",
            "--project",
            "myproj",
        ],
        None,
    ))
    .unwrap();
    let projects = daily["projects"].as_object().unwrap();
    assert!(projects.contains_key("myproj"), "{daily}");
    assert!(!projects.contains_key("cfg"), "{daily}");
}

#[test]
fn unified_sessions_keep_a_session_last_active_on_the_until_day() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/project-a/session-c.jsonl",
        usage_line(
            "2026-09-11T23:30:00.000Z",
            "session-c",
            "msg-until",
            "req-until",
            1.0,
        ),
    );
    fixture.write_file(
        "projects/project-a/session-d.jsonl",
        usage_line(
            "2026-09-12T00:30:00.000Z",
            "session-d",
            "msg-after",
            "req-after",
            2.0,
        ),
    );

    let output = run_ccusage(
        &fixture,
        &[
            "session",
            "--until",
            "20260911",
            "--timezone",
            "UTC",
            "--mode",
            "display",
            "--offline",
            "--json",
        ],
        None,
    );
    let json: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(json["totals"]["totalCost"], 1.0, "{output}");
}

fn write_block_chain(
    fixture: &Fixture,
    last_entry: Instant,
    entries: u32,
) -> Vec<std::path::PathBuf> {
    let timestamps = (0..entries)
        .rev()
        .map(|back| last_entry.minus(HOUR * 4 * back))
        .collect::<Vec<_>>();
    let mut files = Vec::new();
    let mut chunks = vec![&timestamps[..1]];
    chunks.extend(timestamps[1..].chunks(2));
    for (index, chunk) in chunks.into_iter().enumerate() {
        let lines = chunk
            .iter()
            .map(|&timestamp| {
                let ms = timestamp.millis();
                usage_line(
                    &timestamp.rfc3339_millis(),
                    "session-chain",
                    &format!("msg-{ms}"),
                    &format!("req-{ms}"),
                    1.0,
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let file = fixture.write_file(format!("projects/chain/part-{index:03}.jsonl"), lines);
        set_modified(
            &file,
            *chunk.last().expect("the log batch has a last instant"),
        );
        files.push(file);
    }
    files
}

#[test]
fn bounded_blocks_keep_anchors_from_older_files() {
    let fixture = Fixture::new();
    let files = write_block_chain(&fixture, instant("2026-09-11T21:00:00Z"), 71);

    assert_output_ignores_mtimes(
        || claude_command(&fixture),
        &files,
        instant(NOW),
        &[
            "claude",
            "blocks",
            "--since",
            "20260911",
            "--timezone",
            "UTC",
            "--mode",
            "display",
            "--offline",
            "--json",
        ],
        None,
    );
}

const NOW: &str = "2026-09-12T12:00:00Z";
const HOUR: Duration = Duration::from_secs(60 * 60);

fn claude_command_at_now(fixture: &Fixture) -> std::process::Command {
    let mut command = claude_command(fixture);
    command.env("CCUSAGE_TEST_NOW", NOW);
    command
}

#[test]
fn block_window_excludes_future_sessions_from_active_results_even_in_the_same_hour() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/a/session.jsonl",
        [
            usage_line("2026-09-12T12:00:00.001Z", "session", "a", "req-a", 1.0),
            usage_line("2026-09-12T20:30:00Z", "session", "b", "req-b", 2.0),
        ]
        .join("\n"),
    );
    let args = ["claude", "blocks", "--offline", "--json"];
    let all = run_command(claude_command_at_now(&fixture), &args, None);
    let all: serde_json::Value = serde_json::from_str(&all).unwrap();
    let blocks = all["blocks"].as_array().unwrap();
    assert_eq!(blocks.iter().filter(|b| b["isGap"] == false).count(), 2);
    assert!(blocks.iter().all(|b| b["isActive"] == false), "{blocks:?}");
    let active = run_command(
        claude_command_at_now(&fixture),
        &[&args[..], &["--active"]].concat(),
        None,
    );
    let active: serde_json::Value = serde_json::from_str(&active).unwrap();
    assert_eq!(active["blocks"], serde_json::json!([]));
}

#[test]
fn block_window_includes_the_first_entry_when_a_short_session_would_already_be_over() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/a/session.jsonl",
        usage_line("2026-09-12T11:53:00Z", "session", "a", "req-a", 1.0),
    );
    let args = [
        "claude",
        "blocks",
        "--offline",
        "--json",
        "--session-length",
        "0.25",
    ];
    let output = run_command(claude_command_at_now(&fixture), &args, None);
    let report: serde_json::Value = serde_json::from_str(&output).unwrap();
    let block = &report["blocks"][0];
    assert_eq!(block["isActive"], true, "{block}");
    assert_eq!(block["startTime"], "2026-09-12T11:53:00.000Z");
    assert_eq!(block["endTime"], "2026-09-12T12:08:00.000Z");
}

#[test]
fn no_cost_hides_active_block_rates_and_projections_but_keeps_token_rates() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/demo/session.jsonl",
        [
            usage_line("2026-09-12T10:00:00Z", "session", "msg-1", "req-1", 1.0),
            usage_line("2026-09-12T11:00:00Z", "session", "msg-2", "req-2", 2.0),
        ]
        .join("\n"),
    );
    let report = |extra: &[&str]| {
        let mut command = support::hermetic_command_with_tools(fixture.root(), &["jq"]);
        command
            .env("CLAUDE_CONFIG_DIR", fixture.root())
            .env("CCUSAGE_TEST_NOW", NOW);
        let mut args = vec![
            "claude",
            "blocks",
            "--active",
            "--mode",
            "display",
            "--offline",
            "--timezone",
            "UTC",
        ];
        args.extend_from_slice(extra);
        let output = run_command(command, &args, None);
        serde_json::from_str::<serde_json::Value>(&output).unwrap()
    };
    let priced = report(&["--json"]);
    let hidden = report(&["--no-cost", "--json"]);
    assert_eq!(
        report(&[
            "--no-cost",
            "--jq",
            ".blocks[0].burnRate | has(\"costPerHour\")"
        ]),
        false
    );
    let block = &priced["blocks"][0];
    let redacted = &hidden["blocks"][0];
    assert_eq!(block["costUSD"], 3);
    assert_eq!(block["burnRate"]["costPerHour"], 3.0);
    assert_eq!(block["projection"]["totalCost"], 12.0);
    for path in ["/costUSD", "/projection/totalCost", "/burnRate/costPerHour"] {
        assert!(redacted.pointer(path).is_none(), "{path} in {hidden}");
    }
    for path in ["/burnRate/tokensPerMinute", "/projection/totalTokens"] {
        assert!(
            block
                .pointer(path)
                .is_some_and(serde_json::Value::is_number)
        );
        assert_eq!(redacted.pointer(path), block.pointer(path));
    }
}

#[test]
fn statusline_charges_a_replayed_request_to_the_session_with_the_winning_usage() {
    let fixture = Fixture::new();
    for (session, tokens) in [("a", 1), ("b", 2)] {
        fixture.write_file(
            format!("projects/p/{session}.jsonl"),
            serde_json::json!({
                "timestamp": NOW, "sessionId": session, "requestId": "r", "costUSD": tokens,
                "message": {"id": "m", "usage": {"input_tokens": tokens, "output_tokens": 1}},
            })
            .to_string(),
        );
    }
    for (session, expected) in [("a", "$0.00"), ("b", "$2.00")] {
        let transcript = fixture.path(format!("projects/p/{session}.jsonl"));
        let output = run_command(
            claude_command_at_now(&fixture),
            &[
                "statusline",
                "--offline",
                "--no-cache",
                "--cost-source",
                "ccusage",
                "--timezone",
                "UTC",
            ],
            Some(&statusline_hook(session, &transcript)),
        );
        assert!(
            output.contains(&format!("{expected} session / $2.00 today / $2.00 block")),
            "{session}: {output}"
        );
    }
}

const STATUSLINE_ARGS: [&str; 7] = [
    "statusline",
    "--offline",
    "--no-cache",
    "--cost-source",
    "cc",
    "--timezone",
    "UTC",
];

fn statusline_hook(session: &str, transcript: &std::path::Path) -> String {
    serde_json::json!({
        "session_id": session,
        "transcript_path": transcript,
        "model": {"display_name": "Model"},
        "cost": {"total_cost_usd": 0},
        "context_window": {"total_input_tokens": 1, "context_window_size": 100},
    })
    .to_string()
}

#[test]
fn statusline_uses_the_same_cost_mode_for_today_and_the_block_with_hook_cost() {
    let fixture = Fixture::new();
    let transcript = fixture.write_file(
        "projects/project/s.jsonl",
        serde_json::json!({
            "timestamp": NOW, "sessionId": "s", "costUSD": 7.25,
            "message": {
                "id": "m", "model": "fixture-model",
                "usage": {"input_tokens": 100_000, "output_tokens": 20_000},
            },
        })
        .to_string(),
    );
    let hook = statusline_hook("s", &transcript);
    for (mode, amount) in [
        ("display", "$7.25"),
        ("calculate", "$0.60"),
        ("auto", "$7.25"),
    ] {
        for direct in [false, true] {
            let mut defaults = serde_json::json!({
                "pricingOverrides": {"fixture-model": {
                    "inputCostPerToken": 0.000003,
                    "outputCostPerToken": 0.000015
                }}
            });
            let mut args = Vec::new();
            if direct {
                args.extend(["--mode", mode]);
            } else {
                defaults["mode"] = mode.into();
            }
            let config = fixture.write_file(
                "ccusage.json",
                serde_json::json!({"defaults": defaults}).to_string(),
            );
            args.extend(STATUSLINE_ARGS);
            args.extend(["--config", config.to_str().unwrap()]);
            let output = run_command(claude_command_at_now(&fixture), &args, Some(&hook));
            assert!(
                output.contains(&format!("$0.00 session / {amount} today / {amount} block")),
                "{args:?}: {output}"
            );
        }
    }
}

#[test]
fn statusline_active_block_keeps_anchors_from_older_files() {
    let fixture = Fixture::new();
    let files = write_block_chain(&fixture, instant(NOW).minus(HOUR), 71);
    let hook = statusline_hook("session-chain", files.last().unwrap());

    let output = assert_output_ignores_mtimes(
        || claude_command_at_now(&fixture),
        &files,
        instant(NOW),
        &STATUSLINE_ARGS,
        Some(&hook),
    );
    assert_eq!(
        output,
        "🤖 Model | 💰 $0.00 session / $3.00 today / $1.00 block (4h 0m left) | 🧠 1 (1%)\n"
    );
}

#[test]
fn bounded_unified_reports_still_detect_claude_with_only_stale_files() {
    let fixture = Fixture::new();
    let old = fixture.write_file(
        "projects/project-a/old.jsonl",
        usage_line(
            "2026-09-01T12:00:00.000Z",
            "session-old",
            "msg-old",
            "req-old",
            1.0,
        ),
    );

    set_modified(&old, instant("2026-09-01T12:00:00Z"));

    let output = assert_output_ignores_mtimes(
        || claude_command(&fixture),
        &[old],
        instant(NOW),
        &[
            "daily",
            "--since",
            "20260910",
            "--timezone",
            "UTC",
            "--mode",
            "display",
            "--offline",
        ],
        None,
    );
    assert!(output.contains("Detected: Claude"), "{output}");
}

#[test]
fn a_future_window_outside_the_clock_range_cannot_hide_the_active_block() {
    let fixture = Fixture::new();
    let future = "9999-12-30T21:00:00.000Z";
    let transcript = fixture.write_file(
        "projects/project-a/session-now.jsonl",
        [
            usage_line(
                "2026-09-12T11:00:00.000Z",
                "session-now",
                "now",
                "req-1",
                1.0,
            ),
            usage_line(
                "2026-09-12T12:30:00.000Z",
                "session-now",
                "later",
                "req-3",
                2.0,
            ),
            usage_line(future, "session-now", "future", "req-2", 9.0),
        ]
        .join("\n"),
    );
    let hook = statusline_hook("session-now", &transcript);
    for source in ["cc", "ccusage", "both", "auto"] {
        let mut args = STATUSLINE_ARGS;
        args[4] = source;
        let output = run_command(claude_command_at_now(&fixture), &args, Some(&hook));
        assert!(
            output.contains("$3.00 today / $3.00 block (4h 0m left)"),
            "{source}: {output}"
        );
    }

    let report = claude_command_at_now(&fixture)
        .args(["claude", "blocks", "--offline", "--json"])
        .output()
        .unwrap();
    assert!(!report.status.success());
    assert!(report.stdout.is_empty());
    let error = String::from_utf8_lossy(&report.stderr);
    assert!(error.contains(future), "{error}");
    assert!(error.contains("18000000 ms"), "{error}");
}

#[test]
fn statusline_keeps_the_current_block_before_future_dated_entries() {
    let fixture = Fixture::new();
    let now = instant(NOW);
    let transcript = fixture.write_file(
        "projects/project-a/session-now.jsonl",
        [
            usage_line(
                &now.minus(HOUR).rfc3339_millis(),
                "session-now",
                "msg-now",
                "req-now",
                1.0,
            ),
            usage_line(
                &now.plus(HOUR * 8).rfc3339_millis(),
                "session-now",
                "msg-future",
                "req-future",
                9.0,
            ),
        ]
        .join("\n"),
    );
    let hook = statusline_hook("session-now", &transcript);

    let output = run_command(
        claude_command_at_now(&fixture),
        &STATUSLINE_ARGS,
        Some(&hook),
    );
    assert_eq!(
        output,
        "🤖 Model | 💰 $0.00 session / $10.00 today / $1.00 block (4h 0m left) | 🧠 1 (1%)\n"
    );
}

#[test]
fn bounded_reports_dedupe_replays_filed_under_another_session_directory() {
    let fixture = Fixture::new();
    let parent = fixture.write_file(
        "projects/project-a/session-a.jsonl",
        usage_line(
            "2026-09-01T12:00:00.000Z",
            "session-a",
            "msg-parent",
            "req-parent",
            1.0,
        ),
    );
    let workflow = fixture.write_file(
        "projects/project-a/session-b/subagents/workflows/wf_1/agent-a.jsonl",
        [
            sidechain_line(
                "2026-09-11T12:00:00.000Z",
                "session-a",
                "msg-parent",
                "req-replay",
                2.0,
            ),
            sidechain_line(
                "2026-09-11T12:05:00.000Z",
                "session-a",
                "msg-answer",
                "req-answer",
                1.0,
            ),
        ]
        .join("\n"),
    );

    set_modified(&parent, instant("2026-09-01T12:00:00Z"));
    set_modified(&workflow, instant("2026-09-11T12:05:00Z"));

    let output = assert_output_ignores_mtimes(
        || claude_command(&fixture),
        &[parent, workflow],
        instant(NOW),
        &[
            "claude",
            "daily",
            "--since",
            "20260910",
            "--timezone",
            "UTC",
            "--mode",
            "display",
            "--offline",
            "--json",
        ],
        None,
    );
    let json: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(json["totals"]["totalCost"], 1.0, "{output}");
}

fn requestless_line(
    timestamp: &str,
    session: &str,
    message: &str,
    input_tokens: u64,
    cache_read_tokens: u64,
    is_sidechain: bool,
) -> String {
    format!(
        r#"{{"timestamp":"{timestamp}","sessionId":"{session}","isSidechain":{is_sidechain},"message":{{"id":"{message}","model":"claude-sonnet-4-20250514","usage":{{"input_tokens":{input_tokens},"output_tokens":2,"cache_read_input_tokens":{cache_read_tokens}}}}}}}"#
    )
}

fn claude_report_totals(fixture: &Fixture) -> Vec<(&'static str, u64)> {
    ["daily", "weekly", "monthly", "session", "blocks"]
        .into_iter()
        .map(|command| {
            let output = run_ccusage(
                fixture,
                &[
                    "claude",
                    command,
                    "--since",
                    "20260901",
                    "--until",
                    "20260930",
                    "--timezone",
                    "UTC",
                    "--mode",
                    "display",
                    "--offline",
                    "--json",
                ],
                None,
            );
            let json: serde_json::Value =
                serde_json::from_str(&output).expect("ccusage emitted JSON");
            let total = if command == "blocks" {
                json["blocks"]
                    .as_array()
                    .expect("blocks report lists blocks")
                    .iter()
                    .map(|block| {
                        block["totalTokens"]
                            .as_u64()
                            .expect("block has total tokens")
                    })
                    .sum()
            } else {
                json["totals"]["totalTokens"]
                    .as_u64()
                    .expect("report has total tokens")
            };
            (command, total)
        })
        .collect()
}

struct ChainedLine<'a> {
    uuid: &'a str,
    parent: Option<&'a str>,
    timestamp: &'a str,
    message: &'a str,
    input_tokens: u64,
    tool_use: Option<&'a str>,
}

fn chained_requestless_line(line: ChainedLine<'_>) -> String {
    let parent = line
        .parent
        .map_or_else(|| "null".to_string(), |parent| format!(r#""{parent}""#));
    let content = line.tool_use.map_or_else(
        || r#"[{"type":"text","text":"ok"}]"#.to_string(),
        |id| format!(r#"[{{"type":"tool_use","id":"{id}","name":"Read","input":{{}}}}]"#),
    );
    format!(
        r#"{{"parentUuid":{parent},"type":"assistant","uuid":"{uuid}","timestamp":"{timestamp}","sessionId":"session-a","message":{{"id":"{message}","model":"claude-sonnet-4-20250514","role":"assistant","content":{content},"usage":{{"input_tokens":{input_tokens},"output_tokens":2,"cache_read_input_tokens":0}}}}}}"#,
        uuid = line.uuid,
        timestamp = line.timestamp,
        message = line.message,
        input_tokens = line.input_tokens,
    )
}

fn tool_result_line(uuid: &str, parent: &str, tool_use_id: &str) -> String {
    format!(
        r#"{{"parentUuid":"{parent}","type":"user","uuid":"{uuid}","timestamp":"2026-09-11T12:00:00.250Z","sessionId":"session-a","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"{tool_use_id}","content":"ok"}}]}}}}"#
    )
}

fn prompt_line(uuid: &str, parent: &str) -> String {
    format!(
        r#"{{"parentUuid":"{parent}","type":"user","uuid":"{uuid}","timestamp":"2026-09-11T12:00:00.250Z","sessionId":"session-a","message":{{"role":"user","content":"next question"}}}}"#
    )
}

fn two_block_response(message: &str) -> [String; 2] {
    [
        chained_requestless_line(ChainedLine {
            uuid: "a1",
            parent: None,
            timestamp: "2026-09-11T12:00:00.000Z",
            message,
            input_tokens: 100,
            tool_use: None,
        }),
        chained_requestless_line(ChainedLine {
            uuid: "a2",
            parent: Some("a1"),
            timestamp: "2026-09-11T12:00:00.500Z",
            message,
            input_tokens: 100,
            tool_use: None,
        }),
    ]
}

#[test]
fn requestless_sidechain_replays_are_counted_once_in_every_report() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/project-a/session-a.jsonl",
        requestless_line(
            "2026-09-11T12:00:00.000Z",
            "session-a",
            "msg-parent",
            10,
            20,
            false,
        ),
    );
    fixture.write_file(
        "projects/project-a/session-a/subagents/agent-a.jsonl",
        requestless_line(
            "2026-09-11T12:05:00.000Z",
            "session-a",
            "msg-parent",
            10,
            50_000,
            true,
        ),
    );

    for (command, total) in claude_report_totals(&fixture) {
        assert_eq!(total, 32, "claude {command}");
    }
}

#[test]
fn gateway_responses_reusing_one_message_id_are_counted_in_every_report() {
    let fixture = Fixture::new();
    let lines = Vec::from_fn(3, |minute| {
        requestless_line(
            &format!("2026-09-1{}T12:0{minute}:00.000Z", minute + 1),
            "session-a",
            "ocgo",
            100,
            0,
            false,
        )
    });
    fixture.write_file("projects/project-a/session-a.jsonl", lines.join("\n"));

    for (command, total) in claude_report_totals(&fixture) {
        assert_eq!(total, 306, "claude {command}");
    }
}

#[test]
fn requestless_anthropic_message_id_content_blocks_are_counted_once_in_every_report() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/project-a/session-a.jsonl",
        two_block_response("msg_01AbC2DeF3").join("\n"),
    );

    for (command, total) in claude_report_totals(&fixture) {
        assert_eq!(total, 102, "claude {command}");
    }
}

#[test]
fn requestless_response_message_id_content_blocks_are_counted_once_in_every_report() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/project-a/session-a.jsonl",
        two_block_response("resp_0123456789abcdef").join("\n"),
    );

    for (command, total) in claude_report_totals(&fixture) {
        assert_eq!(total, 102, "claude {command}");
    }
}

#[test]
fn requestless_proxy_message_id_content_blocks_are_counted_once_in_every_report() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/project-a/session-a.jsonl",
        two_block_response("gateway-7f3a").join("\n"),
    );

    for (command, total) in claude_report_totals(&fixture) {
        assert_eq!(total, 102, "claude {command}");
    }
}

#[test]
fn requestless_content_blocks_around_their_own_tool_results_are_counted_once_in_every_report() {
    let fixture = Fixture::new();
    let lines = [
        chained_requestless_line(ChainedLine {
            uuid: "a1",
            parent: None,
            timestamp: "2026-09-11T12:00:00.000Z",
            message: "gateway-7f3a",
            input_tokens: 100,
            tool_use: Some("toolu_1"),
        }),
        tool_result_line("u1", "a1", "toolu_1"),
        chained_requestless_line(ChainedLine {
            uuid: "a2",
            parent: Some("u1"),
            timestamp: "2026-09-11T12:00:00.500Z",
            message: "gateway-7f3a",
            input_tokens: 100,
            tool_use: Some("toolu_2"),
        }),
    ];
    fixture.write_file("projects/project-a/session-a.jsonl", lines.join("\n"));

    for (command, total) in claude_report_totals(&fixture) {
        assert_eq!(total, 102, "claude {command}");
    }
}

#[test]
fn requestless_message_id_reused_after_a_tool_result_with_new_input_is_counted_twice_in_every_report()
 {
    let fixture = Fixture::new();
    let lines = [
        chained_requestless_line(ChainedLine {
            uuid: "a1",
            parent: None,
            timestamp: "2026-09-11T12:00:00.000Z",
            message: "msg_01AbC2DeF3",
            input_tokens: 100,
            tool_use: Some("toolu_1"),
        }),
        tool_result_line("u1", "a1", "toolu_1"),
        chained_requestless_line(ChainedLine {
            uuid: "a2",
            parent: Some("u1"),
            timestamp: "2026-09-11T12:00:01.000Z",
            message: "msg_01AbC2DeF3",
            input_tokens: 150,
            tool_use: None,
        }),
    ];
    fixture.write_file("projects/project-a/session-a.jsonl", lines.join("\n"));

    for (command, total) in claude_report_totals(&fixture) {
        assert_eq!(total, 254, "claude {command}");
    }
}

#[test]
fn requestless_content_blocks_whose_tool_input_holds_a_uuid_are_counted_once_in_every_report() {
    let fixture = Fixture::new();
    let [first, second] = two_block_response("msg_01AbC2DeF3");
    let first = first
        .replace(
            r#""content":[{"type":"text","text":"ok"}]"#,
            r#""content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{"path":"a","uuid":"x"}}]"#,
        );
    fixture.write_file(
        "projects/project-a/session-a.jsonl",
        [first, second].join("\n"),
    );

    for (command, total) in claude_report_totals(&fixture) {
        assert_eq!(total, 102, "claude {command}");
    }
}

#[test]
fn requestless_message_id_reused_after_a_user_prompt_is_counted_twice_in_every_report() {
    let fixture = Fixture::new();
    let lines = [
        chained_requestless_line(ChainedLine {
            uuid: "a1",
            parent: None,
            timestamp: "2026-09-11T12:00:00.000Z",
            message: "msg_01AbC2DeF3",
            input_tokens: 100,
            tool_use: None,
        }),
        prompt_line("u1", "a1"),
        chained_requestless_line(ChainedLine {
            uuid: "a2",
            parent: Some("u1"),
            timestamp: "2026-09-11T12:00:01.000Z",
            message: "msg_01AbC2DeF3",
            input_tokens: 100,
            tool_use: None,
        }),
    ];
    fixture.write_file("projects/project-a/session-a.jsonl", lines.join("\n"));

    for (command, total) in claude_report_totals(&fixture) {
        assert_eq!(total, 204, "claude {command}");
    }
}

#[test]
fn requestless_anthropic_message_id_keeps_largest_usage_across_days_and_sessions() {
    let fixture = Fixture::new();
    let line = |uuid: &str, parent: &str, timestamp: &str, session: &str, output_tokens: u64| {
        format!(
            r#"{{"uuid":"{uuid}","parentUuid":{parent},"timestamp":"{timestamp}","sessionId":"{session}","message":{{"id":"msg_01AbC2DeF3","model":"claude-sonnet-4-20250514","usage":{{"input_tokens":100,"output_tokens":{output_tokens}}}}}}}"#
        )
    };
    let session_a = [
        line("a1", "null", "2026-09-11T23:59:59.900Z", "session-a", 5),
        line("a2", r#""a1""#, "2026-09-12T00:00:00.100Z", "session-a", 50),
    ];
    fixture.write_file("projects/project-a/session-a.jsonl", session_a.join("\n"));
    fixture.write_file(
        "projects/project-a/session-b.jsonl",
        line("b1", "null", "2026-09-12T01:00:00.000Z", "session-b", 5),
    );

    for (command, total) in claude_report_totals(&fixture) {
        assert_eq!(total, 150 + 105, "claude {command}");
    }
}

#[test]
fn auto_mode_breakdowns_report_the_stored_part_of_cost() {
    let fixture = Fixture::new();
    let lines = [
        r#"{"timestamp":"2026-09-15T12:00:00.000Z","sessionId":"session-a","requestId":"request-a","message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":1000,"output_tokens":100}}}"#,
        r#"{"timestamp":"2026-09-15T12:01:00.000Z","sessionId":"session-a","requestId":"request-b","costUSD":0.5,"message":{"id":"message-b","model":"claude-sonnet-4-20250514","usage":{"input_tokens":500,"output_tokens":10}}}"#,
    ];
    fixture.write_file("projects/project-a/session-a/chat.jsonl", lines.join("\n"));

    let breakdown = |args: &[&str], pointer: &str| -> serde_json::Value {
        let base = ["--json", "--offline", "--timezone", "UTC"];
        let args = args.iter().chain(&base).copied().collect::<Vec<_>>();
        let json: serde_json::Value =
            serde_json::from_str(&run_ccusage(&fixture, &args, None)).unwrap();
        json.pointer(pointer).unwrap().clone()
    };
    let reports = [
        (&["claude", "daily"][..], "/daily/0/modelBreakdowns/0"),
        (&["claude", "weekly"][..], "/weekly/0/modelBreakdowns/0"),
        (&["claude", "session"][..], "/sessions/0/modelBreakdowns/0"),
        (
            &["claude", "session", "--id", "session-a"][..],
            "/modelBreakdowns/0",
        ),
        (&["claude", "monthly"][..], "/monthly/0/modelBreakdowns/0"),
        (
            &["daily", "--by-agent"][..],
            "/daily/0/agents/0/modelBreakdowns/0",
        ),
    ];

    for (args, pointer) in reports {
        let auto = breakdown(args, pointer);
        assert_eq!(auto["storedCost"], 0.5, "{args:?}: {auto}");
        assert!(auto["cost"].as_f64().unwrap() > 0.5, "{args:?}: {auto}");

        for mode in ["calculate", "display"] {
            let args = args
                .iter()
                .copied()
                .chain(["--mode", mode])
                .collect::<Vec<_>>();
            let other = breakdown(&args, pointer);
            assert!(other.get("storedCost").is_none(), "{args:?}: {other}");
        }

        let args = args
            .iter()
            .copied()
            .chain(["--no-cost"])
            .collect::<Vec<_>>();
        let stripped = breakdown(&args, pointer);
        assert!(stripped.get("cost").is_none(), "{args:?}: {stripped}");
        assert!(stripped.get("storedCost").is_none(), "{args:?}: {stripped}");
    }
}

#[test]
fn breakdowns_report_one_hour_cache_creation_tokens_only_for_models_with_a_split() {
    let fixture = Fixture::new();
    let lines = [
        r#"{"timestamp":"2026-09-15T12:00:00.000Z","sessionId":"session-a","requestId":"request-a","message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":400,"cache_creation":{"ephemeral_5m_input_tokens":100,"ephemeral_1h_input_tokens":300}}}}"#,
        r#"{"timestamp":"2026-09-15T12:01:00.000Z","sessionId":"session-a","requestId":"request-b","message":{"id":"message-b","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":50}}}"#,
        r#"{"timestamp":"2026-09-15T12:02:00.000Z","sessionId":"session-a","requestId":"request-c","message":{"id":"message-c","model":"claude-haiku-4-5-20251001","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":70}}}"#,
        r#"{"timestamp":"2026-09-16T12:00:00.000Z","sessionId":"session-a","requestId":"request-d","message":{"id":"message-d","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":100,"cache_creation":{"ephemeral_5m_input_tokens":20,"ephemeral_1h_input_tokens":80}}}}"#,
        r#"{"timestamp":"2026-09-16T12:01:00.000Z","sessionId":"session-a","requestId":"request-e","message":{"id":"message-e","model":"claude-haiku-4-5-20251001","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":30}}}"#,
    ];
    fixture.write_file("projects/project-a/session-a/chat.jsonl", lines.join("\n"));

    let first_day = (450, 300, 70);
    let both_days = (550, 380, 100);
    let reports = [
        (
            &["claude", "daily"][..],
            "/daily/0/modelBreakdowns",
            first_day,
        ),
        (
            &["claude", "weekly"][..],
            "/weekly/0/modelBreakdowns",
            both_days,
        ),
        (
            &["claude", "monthly"][..],
            "/monthly/0/modelBreakdowns",
            both_days,
        ),
        (
            &["claude", "session"][..],
            "/sessions/0/modelBreakdowns",
            both_days,
        ),
        (&["daily"][..], "/daily/0/modelBreakdowns", first_day),
        (&["weekly"][..], "/weekly/0/modelBreakdowns", both_days),
        (&["monthly"][..], "/monthly/0/modelBreakdowns", both_days),
        (&["session"][..], "/session/0/modelBreakdowns", both_days),
        (
            &["daily", "--by-agent"][..],
            "/daily/0/agents/0/modelBreakdowns",
            first_day,
        ),
    ];
    for (args, pointer, (sonnet_cache, sonnet_1h, haiku_cache)) in reports {
        let until: &[&str] = if pointer.starts_with("/daily") {
            &["--until", "2026-09-15"]
        } else {
            &[]
        };
        let args = args
            .iter()
            .chain(&["--json", "--offline", "--timezone", "UTC"])
            .chain(until)
            .copied()
            .collect::<Vec<_>>();
        let json: serde_json::Value =
            serde_json::from_str(&run_ccusage(&fixture, &args, None)).unwrap();
        let breakdowns = json.pointer(pointer).unwrap().as_array().unwrap();
        let model = |name: &str| {
            breakdowns
                .iter()
                .find(|b| b["modelName"] == name)
                .unwrap_or_else(|| panic!("{args:?}: no {name} in {breakdowns:?}"))
        };

        let sonnet = model("claude-sonnet-4-20250514");
        assert_eq!(
            sonnet["cacheCreationTokens"], sonnet_cache,
            "{args:?}: {sonnet}"
        );
        assert_eq!(
            sonnet["cacheCreation1hTokens"], sonnet_1h,
            "{args:?}: {sonnet}"
        );

        let haiku = model("claude-haiku-4-5-20251001");
        assert_eq!(
            haiku["cacheCreationTokens"], haiku_cache,
            "{args:?}: {haiku}"
        );
        assert!(
            haiku.get("cacheCreation1hTokens").is_none(),
            "{args:?}: {haiku}"
        );
    }
}

#[test]
fn breakdowns_keep_the_one_hour_split_from_an_otherwise_equal_duplicate() {
    let unsplit = r#"{"timestamp":"2026-09-15T12:00:00.000Z","sessionId":"session-a","requestId":"request-a","message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":400}}}"#;
    let split = r#"{"timestamp":"2026-09-15T12:00:00.000Z","sessionId":"session-a","requestId":"request-a","message":{"id":"message-a","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":400,"cache_creation":{"ephemeral_5m_input_tokens":100,"ephemeral_1h_input_tokens":300}}}}"#;

    for lines in [[unsplit, split], [split, unsplit]] {
        let fixture = Fixture::new();
        fixture.write_file("projects/project-a/session-a/chat.jsonl", lines.join("\n"));

        let mut costs = Vec::new();
        for (report, pointer) in [("daily", "/daily/0"), ("session", "/sessions/0")] {
            let args = [
                "claude",
                report,
                "--json",
                "--offline",
                "--mode",
                "calculate",
                "--timezone",
                "UTC",
            ];
            let json: serde_json::Value =
                serde_json::from_str(&run_ccusage(&fixture, &args, None)).unwrap();
            let row = json.pointer(pointer).unwrap();
            let breakdown = &row["modelBreakdowns"][0];

            assert_eq!(breakdown["cacheCreationTokens"], 400, "{args:?}: {row}");
            assert_eq!(breakdown["cacheCreation1hTokens"], 300, "{args:?}: {row}");
            costs.push(row["totalCost"].as_f64().unwrap());
        }
        assert_eq!(costs[0], costs[1], "daily and session cost: {costs:?}");
    }
}

#[test]
fn advisor_turns_count_the_cache_writes_of_every_message_iteration_in_every_report() {
    let fixture = Fixture::new();
    let line = r#"{"isSidechain":false,"message":{"model":"claude-sonnet-4-20250514","id":"msg_advisor","type":"message","role":"assistant","content":[{"type":"text","text":"placeholder"}],"stop_reason":"tool_use","stop_sequence":null,"usage":{"input_tokens":4,"cache_creation_input_tokens":12323,"cache_read_input_tokens":140030,"output_tokens":244,"service_tier":"standard","cache_creation":{"ephemeral_1h_input_tokens":11142,"ephemeral_5m_input_tokens":0},"iterations":[{"input_tokens":2,"output_tokens":58,"cache_read_input_tokens":64444,"cache_creation_input_tokens":11142,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":11142},"type":"message"},{"input_tokens":77025,"output_tokens":3427,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":0},"type":"advisor_message","model":"claude-opus-5"},{"input_tokens":2,"output_tokens":186,"cache_read_input_tokens":75586,"cache_creation_input_tokens":1181,"cache_creation":{"ephemeral_5m_input_tokens":1181,"ephemeral_1h_input_tokens":0},"type":"message"}],"speed":"standard"}},"requestId":"req_advisor","type":"assistant","uuid":"00000000-0000-4000-8000-000000000002","timestamp":"2026-09-15T12:00:00.000Z","cwd":"/tmp/demo","sessionId":"session-a","version":"2.1.323"}"#;
    fixture.write_file("projects/project-a/session-a.jsonl", line);

    let mut costs = Vec::new();
    for (report, pointer) in [
        ("daily", "/daily/0"),
        ("weekly", "/weekly/0"),
        ("monthly", "/monthly/0"),
        ("session", "/sessions/0"),
    ] {
        let args = [
            "claude",
            report,
            "--json",
            "--offline",
            "--mode",
            "calculate",
            "--timezone",
            "UTC",
        ];
        let json: serde_json::Value =
            serde_json::from_str(&run_ccusage(&fixture, &args, None)).unwrap();
        let row = json.pointer(pointer).unwrap();
        let sonnet = row["modelBreakdowns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["modelName"] == "claude-sonnet-4-20250514")
            .unwrap_or_else(|| panic!("{args:?}: no main model in {row}"));

        assert_eq!(sonnet["cacheCreationTokens"], 12323, "{args:?}: {row}");
        assert_eq!(sonnet["cacheCreation1hTokens"], 11142, "{args:?}: {row}");
        assert_eq!(row["cacheCreationTokens"], 12323, "{args:?}: {row}");
        costs.push(row["totalCost"].as_f64().unwrap());
    }

    let blocks: serde_json::Value = serde_json::from_str(&run_ccusage(
        &fixture,
        &[
            "claude",
            "blocks",
            "--json",
            "--offline",
            "--mode",
            "calculate",
            "--timezone",
            "UTC",
        ],
        None,
    ))
    .unwrap();
    let block = blocks.pointer("/blocks/0").unwrap();
    assert_eq!(
        block["tokenCounts"]["cacheCreationInputTokens"], 12323,
        "{block}"
    );
    costs.push(block["costUSD"].as_f64().unwrap());

    assert!(
        costs
            .windows(2)
            .all(|pair| (pair[0] - pair[1]).abs() < 1e-9),
        "report costs differ: {costs:?}"
    );
}

const COMPACTED_ORIGINAL: &str = r#"{"isSidechain":false,"message":{"model":"claude-sonnet-4-20250514","id":"msg_compacted","type":"message","role":"assistant","content":[{"type":"text","text":"placeholder"}],"usage":{"input_tokens":2,"cache_creation_input_tokens":7765,"cache_read_input_tokens":239131,"output_tokens":1637,"service_tier":"standard","cache_creation":{"ephemeral_1h_input_tokens":7765,"ephemeral_5m_input_tokens":0},"iterations":[{"input_tokens":2,"output_tokens":1637,"cache_read_input_tokens":239131,"cache_creation_input_tokens":7765,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":7765},"type":"message"}],"speed":"standard"}},"requestId":"req_compacted","type":"assistant","uuid":"00000000-0000-4000-8000-000000000003","timestamp":"2026-01-01T00:00:00.000Z","cwd":"/tmp/demo","sessionId":"session-original","version":"2.1.321"}"#;

const COMPACTION_COPY: &str = r#"{"isSidechain":false,"message":{"model":"claude-sonnet-4-20250514","id":"msg_compacted","type":"message","role":"assistant","content":[{"type":"text","text":"placeholder"}],"usage":{"input_tokens":0,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"output_tokens":0,"service_tier":"standard","cache_creation":{"ephemeral_1h_input_tokens":7765,"ephemeral_5m_input_tokens":0},"iterations":[{"input_tokens":2,"output_tokens":1637,"cache_read_input_tokens":239131,"cache_creation_input_tokens":7765,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":7765},"type":"message"}],"speed":"standard"}},"requestId":"req_compacted","type":"assistant","uuid":"00000000-0000-4000-8000-000000000003","timestamp":"2026-01-01T00:00:00.000Z","cwd":"/tmp/demo","sessionId":"session-continued","version":"2.1.321"}"#;

#[test]
fn a_compaction_copy_beside_its_original_counts_the_cache_writes_once() {
    let fixture = Fixture::new();
    fixture.write_file("projects/p/a-continued.jsonl", COMPACTION_COPY);
    fixture.write_file("projects/p/b-original.jsonl", COMPACTED_ORIGINAL);

    let args = [
        "claude",
        "daily",
        "--json",
        "--offline",
        "--mode",
        "calculate",
        "--timezone",
        "UTC",
    ];
    let json: serde_json::Value =
        serde_json::from_str(&run_ccusage(&fixture, &args, None)).unwrap();

    assert_eq!(json["totals"]["cacheCreationTokens"], 7765, "{json}");
    assert_eq!(json["totals"]["outputTokens"], 1637, "{json}");
}

#[test]
fn a_compaction_copy_with_zeroed_counters_counts_no_cache_writes_without_its_original() {
    let fixture = Fixture::new();
    fixture.write_file("projects/p/session-continued.jsonl", COMPACTION_COPY);

    for (report, pointer) in [
        ("daily", "/totals"),
        ("weekly", "/totals"),
        ("monthly", "/totals"),
        ("session", "/totals"),
    ] {
        let args = [
            "claude",
            report,
            "--json",
            "--offline",
            "--mode",
            "calculate",
            "--timezone",
            "UTC",
        ];
        let json: serde_json::Value =
            serde_json::from_str(&run_ccusage(&fixture, &args, None)).unwrap();
        let totals = json.pointer(pointer).unwrap();

        assert_eq!(totals["cacheCreationTokens"], 0, "{args:?}: {json}");
        assert_eq!(totals["totalCost"], 0.0, "{args:?}: {json}");
    }

    let blocks: serde_json::Value = serde_json::from_str(&run_ccusage(
        &fixture,
        &[
            "claude",
            "blocks",
            "--json",
            "--offline",
            "--mode",
            "calculate",
            "--timezone",
            "UTC",
        ],
        None,
    ))
    .unwrap();
    let blocks = blocks["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 1, "{blocks:?}");
    for block in blocks {
        assert_eq!(block["entries"], 1, "{block}");
        assert_eq!(
            block["tokenCounts"]["cacheCreationInputTokens"], 0,
            "{block}"
        );
        assert_eq!(block["costUSD"], 0.0, "{block}");
    }
}

const ADVISOR_COMPACTED_ORIGINAL: &str = r#"{"isSidechain":false,"message":{"model":"claude-sonnet-4-20250514","id":"msg_advisor_compacted","type":"message","role":"assistant","content":[{"type":"text","text":"placeholder"}],"usage":{"input_tokens":4,"cache_creation_input_tokens":1000,"cache_read_input_tokens":100,"output_tokens":50,"service_tier":"standard","cache_creation":{"ephemeral_1h_input_tokens":0,"ephemeral_5m_input_tokens":1000},"iterations":[{"input_tokens":4,"output_tokens":50,"cache_read_input_tokens":100,"cache_creation_input_tokens":1000,"cache_creation":{"ephemeral_5m_input_tokens":1000,"ephemeral_1h_input_tokens":0},"type":"message"},{"input_tokens":500,"output_tokens":200,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":0},"type":"advisor_message","model":"claude-opus-5"}],"speed":"standard"}},"requestId":"req_advisor_compacted","type":"assistant","uuid":"00000000-0000-4000-8000-000000000004","timestamp":"2026-01-01T00:00:00.000Z","cwd":"/tmp/demo","sessionId":"session-original","version":"2.1.321"}"#;

const ADVISOR_COMPACTION_COPY: &str = r#"{"isSidechain":false,"message":{"model":"claude-sonnet-4-20250514","id":"msg_advisor_compacted","type":"message","role":"assistant","content":[{"type":"text","text":"placeholder"}],"usage":{"input_tokens":0,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"output_tokens":0,"service_tier":"standard","cache_creation":{"ephemeral_1h_input_tokens":0,"ephemeral_5m_input_tokens":1000},"iterations":[{"input_tokens":4,"output_tokens":50,"cache_read_input_tokens":100,"cache_creation_input_tokens":1000,"cache_creation":{"ephemeral_5m_input_tokens":1000,"ephemeral_1h_input_tokens":0},"type":"message"},{"input_tokens":500,"output_tokens":200,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":0},"type":"advisor_message","model":"claude-opus-5"}],"speed":"standard"}},"requestId":"req_advisor_compacted","type":"assistant","uuid":"00000000-0000-4000-8000-000000000004","timestamp":"2026-01-01T00:00:00.000Z","cwd":"/tmp/demo","sessionId":"session-continued","version":"2.1.321"}"#;

fn input_and_output_tokens_per_report(fixture: &Fixture) -> Vec<(&'static str, u64, u64)> {
    let run = |report| -> serde_json::Value {
        serde_json::from_str(&run_ccusage(
            fixture,
            &[
                "claude",
                report,
                "--json",
                "--offline",
                "--mode",
                "calculate",
                "--timezone",
                "UTC",
            ],
            None,
        ))
        .unwrap()
    };
    let mut counts = Vec::new();
    for report in ["daily", "weekly", "monthly", "session"] {
        let totals = &run(report)["totals"];
        counts.push((
            report,
            totals["inputTokens"].as_u64().unwrap(),
            totals["outputTokens"].as_u64().unwrap(),
        ));
    }
    let blocks = run("blocks");
    let blocks = blocks["blocks"].as_array().unwrap();
    counts.push((
        "blocks",
        blocks
            .iter()
            .map(|block| block["tokenCounts"]["inputTokens"].as_u64().unwrap())
            .sum(),
        blocks
            .iter()
            .map(|block| block["tokenCounts"]["outputTokens"].as_u64().unwrap())
            .sum(),
    ));
    counts
}

const AGENT_SDK_PARENT_LINE: &str = r#"{"type":"assistant","timestamp":"2026-01-01T00:00:00.000Z","sessionId":"session-parent","message":{"id":"msg_parent","model":"claude-sonnet-4-20250514","usage":{"input_tokens":100,"output_tokens":10}}}"#;
const AGENT_SDK_FORK_COPY_LINE: &str = r#"{"type":"assistant","timestamp":"2026-01-01T00:00:00.000Z","sessionId":"session-fork","forkedFrom":{"sessionId":"session-parent","messageUuid":"uuid-parent"},"message":{"id":"msg_parent","model":"claude-sonnet-4-20250514","usage":{"input_tokens":100,"output_tokens":10}}}"#;
const AGENT_SDK_FORK_NEW_LINE: &str = r#"{"type":"assistant","timestamp":"2026-01-01T00:00:01.000Z","sessionId":"session-fork","message":{"id":"msg_fork","model":"claude-sonnet-4-20250514","usage":{"input_tokens":20,"output_tokens":4}}}"#;

#[test]
fn agent_sdk_fork_copies_count_only_the_fork_own_usage_in_every_report() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/p/session-fork.jsonl",
        [AGENT_SDK_FORK_COPY_LINE, AGENT_SDK_FORK_NEW_LINE].join("\n"),
    );
    fixture.write_file("projects/p/session-parent.jsonl", AGENT_SDK_PARENT_LINE);

    for (report, input, output) in input_and_output_tokens_per_report(&fixture) {
        assert_eq!((input, output), (100 + 20, 10 + 4), "{report}");
    }
}

#[test]
fn agent_sdk_fork_copies_render_every_report_table() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/p/session-fork.jsonl",
        [AGENT_SDK_FORK_COPY_LINE, AGENT_SDK_FORK_NEW_LINE].join("\n"),
    );
    fixture.write_file("projects/p/session-parent.jsonl", AGENT_SDK_PARENT_LINE);
    for report in ["daily", "weekly", "monthly", "session", "blocks"] {
        let render = |enabled: bool, json: bool| {
            let mut command = claude_command(&fixture);
            command.env("COLUMNS", "200");
            if matches!(report, "daily" | "weekly" | "monthly") {
                command.env("CCUSAGE_TEST_NOW", "2099-05-20T12:00:00Z");
                command.env("CCUSAGE_TEST_CACHE_SECONDS", "4102444800");
            }
            if enabled {
                command.env("CCUSAGE_CLAUDE_DAILY_CACHE", "1");
            }
            command.args([
                "claude",
                report,
                "--offline",
                "--mode",
                "calculate",
                "--timezone",
                "UTC",
            ]);
            if json {
                command.arg("--json");
            }
            run_command(command, &[], None)
        };
        let table = render(false, false);
        insta::assert_snapshot!(format!("agent_sdk_fork_copies_{report}_table"), table);
        #[cfg(unix)]
        if matches!(report, "daily" | "weekly" | "monthly") {
            let reference = render(false, true);
            assert_eq!(render(true, true), reference);
            let path = fixture.path("tmp/ccusage-semaphore/claude-days.bin");
            let saved = std::fs::read(&path).unwrap();
            assert_eq!(render(true, false), table);
            assert_eq!(render(true, true), reference);
            assert_eq!(std::fs::read(&path).unwrap(), saved);
        }
    }
}

#[test]
fn a_compaction_copy_with_zeroed_counters_counts_no_advisor_usage_without_its_original() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/p/session-continued.jsonl",
        ADVISOR_COMPACTION_COPY,
    );

    for (report, input, output) in input_and_output_tokens_per_report(&fixture) {
        assert_eq!((input, output), (0, 0), "{report}");
    }
}

#[test]
fn copied_advisors_stay_unbilled_when_a_message_count_is_out_of_range_or_repeated() {
    for fields in [
        r#""input_tokens":18446744073709551616"#,
        r#""output_tokens":1e30"#,
        r#""cache_creation":{"ephemeral_1h_input_tokens":4,"ephemeral_5m_input_tokens":7,"ephemeral_5m_input_tokens":1}"#,
    ] {
        let fixture = Fixture::new();
        fixture.write_file(
            "projects/p/session-continued.jsonl",
            format!(
                r#"{{"timestamp":"2026-01-01T00:00:00Z","sessionId":"session-continued","message":{{"model":"claude-sonnet-4-20250514","usage":{{"input_tokens":0,"output_tokens":0,"cache_creation_input_tokens":0,"iterations":[{{"type":"message",{fields}}},{{"type":"advisor_message","model":"claude-opus-5","input_tokens":8,"output_tokens":1}}]}}}}}}"#
            ),
        );
        for (report, input, output) in input_and_output_tokens_per_report(&fixture) {
            assert_eq!((input, output), (0, 0), "{report} {fields}");
        }
    }
}

#[test]
fn a_compaction_copy_beside_its_original_counts_the_advisor_usage_once() {
    let fixture = Fixture::new();
    fixture.write_file("projects/p/a-continued.jsonl", ADVISOR_COMPACTION_COPY);
    fixture.write_file("projects/p/b-original.jsonl", ADVISOR_COMPACTED_ORIGINAL);

    for (report, input, output) in input_and_output_tokens_per_report(&fixture) {
        assert_eq!((input, output), (4 + 500, 50 + 200), "{report}");
    }
}

#[test]
fn compaction_copies_render_every_report_table() {
    for (case, files) in [
        (
            "alone",
            &[
                ("projects/p/a-continued.jsonl", COMPACTION_COPY),
                ("projects/p/b-continued.jsonl", ADVISOR_COMPACTION_COPY),
            ][..],
        ),
        (
            "beside_originals",
            &[
                ("projects/p/a-continued.jsonl", COMPACTION_COPY),
                ("projects/p/b-original.jsonl", COMPACTED_ORIGINAL),
                ("projects/p/c-continued.jsonl", ADVISOR_COMPACTION_COPY),
                ("projects/p/d-original.jsonl", ADVISOR_COMPACTED_ORIGINAL),
            ][..],
        ),
    ] {
        let fixture = Fixture::new();
        for (path, contents) in files {
            fixture.write_file(path, contents);
        }
        for report in ["daily", "weekly", "monthly", "session", "blocks"] {
            let mut command = claude_command(&fixture);
            command.env("COLUMNS", "200");
            let table = run_command(
                command,
                &[
                    "claude",
                    report,
                    "--offline",
                    "--mode",
                    "calculate",
                    "--timezone",
                    "UTC",
                ],
                None,
            );
            insta::assert_snapshot!(format!("compaction_copies_{case}_{report}_table"), table);
        }
    }
}

const COUNTED_BESIDE_OVERFLOW: &str = r#"{"timestamp":"2026-09-15T12:00:00.000Z","sessionId":"session-a","requestId":"req-counted","message":{"id":"msg-counted","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":40,"cache_creation":{"ephemeral_5m_input_tokens":40,"ephemeral_1h_input_tokens":0}}}}"#;

const ITERATIONS_OVERFLOW_WITHOUT_TOTAL: &str = r#"{"timestamp":"2026-09-15T12:01:00.000Z","sessionId":"session-a","requestId":"req-overflow","message":{"id":"msg-overflow","model":"claude-sonnet-4-20250514","usage":{"input_tokens":0,"output_tokens":0,"iterations":[{"type":"message","cache_creation":{"ephemeral_5m_input_tokens":18446744073709551615,"ephemeral_1h_input_tokens":0}},{"type":"message","cache_creation":{"ephemeral_5m_input_tokens":1,"ephemeral_1h_input_tokens":0}}]}}}"#;

const ITERATIONS_OVERFLOW_BELOW_TOTAL: &str = r#"{"timestamp":"2026-09-15T12:00:00.000Z","sessionId":"session-a","requestId":"req-total","message":{"id":"msg-total","model":"claude-sonnet-4-20250514","usage":{"input_tokens":10,"output_tokens":2,"cache_creation_input_tokens":100,"iterations":[{"type":"message","cache_creation":{"ephemeral_5m_input_tokens":18446744073709551615,"ephemeral_1h_input_tokens":30}},{"type":"message","cache_creation":{"ephemeral_5m_input_tokens":1,"ephemeral_1h_input_tokens":0}}]}}}"#;

fn calculated_report(fixture: &Fixture, report: &str) -> (serde_json::Value, String) {
    let output = run_ccusage_output(
        fixture,
        &[
            "claude",
            report,
            "--json",
            "--offline",
            "--mode",
            "calculate",
            "--timezone",
            "UTC",
            "--debug",
        ],
        None,
    );
    (
        serde_json::from_slice(&output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

const SUMMARY_REPORTS: [&str; 4] = ["daily", "weekly", "monthly", "session"];

#[test]
fn message_iterations_overflowing_without_a_total_are_refused_in_every_report() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/project-a/session-a.jsonl",
        [COUNTED_BESIDE_OVERFLOW, ITERATIONS_OVERFLOW_WITHOUT_TOTAL].join("\n"),
    );
    let refused = |report: &str, stderr: &str| {
        assert!(
            stderr.contains("skipped 1 record in 1 input (invalid data)"),
            "{report}: {stderr}"
        );
        assert!(
            stderr.contains("Claude token counts exceed the u64 range"),
            "{report}: {stderr}"
        );
    };

    for report in SUMMARY_REPORTS {
        let (json, stderr) = calculated_report(&fixture, report);
        refused(report, &stderr);
        let totals = &json["totals"];
        assert_eq!(totals["inputTokens"], 10, "{report}: {json}");
        assert_eq!(totals["outputTokens"], 2, "{report}: {json}");
        assert_eq!(totals["cacheCreationTokens"], 40, "{report}: {json}");
        assert_eq!(totals["totalTokens"], 52, "{report}: {json}");
    }

    let (json, stderr) = calculated_report(&fixture, "blocks");
    refused("blocks", &stderr);
    let blocks = json["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 1, "{json}");
    let block = &blocks[0];
    assert_eq!(block["entries"], 1, "{block}");
    assert_eq!(block["tokenCounts"]["inputTokens"], 10, "{block}");
    assert_eq!(block["tokenCounts"]["outputTokens"], 2, "{block}");
    assert_eq!(
        block["tokenCounts"]["cacheCreationInputTokens"], 40,
        "{block}"
    );
}

#[test]
fn message_iterations_overflowing_below_a_total_keep_the_total_and_its_one_hour_share() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/project-a/session-a.jsonl",
        ITERATIONS_OVERFLOW_BELOW_TOTAL,
    );

    let mut costs = Vec::new();
    for (report, pointer) in
        SUMMARY_REPORTS
            .into_iter()
            .zip(["/daily/0", "/weekly/0", "/monthly/0", "/sessions/0"])
    {
        let (json, stderr) = calculated_report(&fixture, report);
        assert!(!stderr.contains("skipped"), "{report}: {stderr}");
        let row = json.pointer(pointer).unwrap();
        let breakdown = &row["modelBreakdowns"][0];
        assert_eq!(row["cacheCreationTokens"], 100, "{report}: {row}");
        assert_eq!(breakdown["cacheCreationTokens"], 100, "{report}: {row}");
        assert_eq!(breakdown["cacheCreation1hTokens"], 30, "{report}: {row}");
        costs.push(row["totalCost"].as_f64().unwrap());
    }

    let (json, stderr) = calculated_report(&fixture, "blocks");
    assert!(!stderr.contains("skipped"), "blocks: {stderr}");
    let block = json.pointer("/blocks/0").unwrap();
    assert_eq!(
        block["tokenCounts"]["cacheCreationInputTokens"], 100,
        "{block}"
    );
    costs.push(block["costUSD"].as_f64().unwrap());

    assert!(
        costs
            .windows(2)
            .all(|pair| (pair[0] - pair[1]).abs() < 1e-9),
        "report costs differ: {costs:?}"
    );
}

#[test]
fn message_iteration_overflows_render_every_report_table() {
    for (case, contents) in [
        (
            "refused_without_total",
            [COUNTED_BESIDE_OVERFLOW, ITERATIONS_OVERFLOW_WITHOUT_TOTAL].join("\n"),
        ),
        (
            "kept_below_total",
            ITERATIONS_OVERFLOW_BELOW_TOTAL.to_string(),
        ),
    ] {
        let fixture = Fixture::new();
        fixture.write_file("projects/project-a/session-a.jsonl", contents);
        for report in ["daily", "weekly", "monthly", "session", "blocks"] {
            let mut command = claude_command(&fixture);
            command.env("COLUMNS", "200");
            let table = run_command(
                command,
                &[
                    "claude",
                    report,
                    "--offline",
                    "--mode",
                    "calculate",
                    "--timezone",
                    "UTC",
                ],
                None,
            );
            insta::assert_snapshot!(
                format!("message_iteration_overflow_{case}_{report}_table"),
                table
            );
        }
    }
}

fn run_with_user_config(fixture: &Fixture, claude_config_dir: Option<&str>) -> serde_json::Value {
    let mut command = support::hermetic_command(fixture.root());
    command.args(["claude", "daily", "--offline", "--mode", "display"]);
    if let Some(claude_config_dir) = claude_config_dir {
        command.env("CLAUDE_CONFIG_DIR", claude_config_dir);
    }
    let output = command.output().expect("failed to run ccusage");
    assert!(
        output.status.success(),
        "ccusage claude daily failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout)
        .expect("the user ccusage.json should switch the report to JSON")
}

const JSON_USER_CONFIG: &str = r#"{ "defaults": { "json": true } }"#;

#[test]
fn block_table_and_active_detail_follow_the_report_timezone() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/p/session-a.jsonl",
        usage_line(
            "2026-01-02T23:00:00Z",
            "session-a",
            "message-a",
            "request-a",
            1.0,
        ),
    );
    for (flags, expected) in [
        (vec![], "1/3/2026, 8:00:00 AM"),
        (vec!["--active"], "2026-01-03 08:00:00"),
    ] {
        let output = claude_command(&fixture)
            .env("COLUMNS", "200")
            .env("CCUSAGE_TEST_NOW", "2026-01-03T00:00:00Z")
            .args(["claude", "blocks", "--offline", "--timezone", "Asia/Tokyo"])
            .args(flags)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains(expected),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}

#[test]
fn colored_blocks_right_align_assumptions_like_plain_blocks() {
    let fixture = Fixture::new();
    fixture.write_file(
        "projects/p/session-a.jsonl",
        [
            usage_line(
                "2026-01-02T23:00:00Z",
                "session-a",
                "message-a",
                "request-a",
                1.0,
            ),
            usage_line(
                "2026-01-02T23:30:00Z",
                "session-a",
                "message-b",
                "request-b",
                1.0,
            ),
        ]
        .join("\n"),
    );
    let assumptions = |flag| {
        let output = claude_command(&fixture)
            .env_remove("NO_COLOR")
            .env("COLUMNS", "200")
            .env("CCUSAGE_TEST_NOW", "2026-01-03T00:00:00Z")
            .args([
                "claude",
                "blocks",
                "--offline",
                "--timezone",
                "UTC",
                "--token-limit",
                "100",
                flag,
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter(|line| line.contains("(assuming "))
            .map(|line| line.split('│').nth(1).unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let plain = assumptions("--no-color");
    let colored = assumptions("--color");
    assert_eq!(plain.len(), 2);
    assert!(plain[0].starts_with("  "));
    assert!(colored.iter().all(|cell| cell.contains("\x1b[90m")));
    assert_eq!(
        colored
            .iter()
            .map(|cell| cell.replace("\x1b[90m", "").replace("\x1b[0m", ""))
            .collect::<Vec<_>>(),
        plain
    );
}

#[test]
fn blocks_reject_unrepresentable_session_lengths() {
    let fixture = Fixture::new();
    write_two_model_session(&fixture);
    for (value, reason) in [
        ("NaN", "Session length"),
        ("inf", "Session length"),
        ("1e300", "Session length"),
        (
            "2562047788015",
            "block end outside the supported timestamp range",
        ),
        (
            "100000000",
            "block end outside the supported timestamp range",
        ),
    ] {
        let output = claude_command(&fixture)
            .args([
                "claude",
                "blocks",
                "--offline",
                "--json",
                "--session-length",
                value,
            ])
            .output()
            .unwrap();
        assert!(!output.status.success(), "accepted {value}");
        assert!(output.stdout.is_empty(), "partial output for {value}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{value}"
        );
    }
}

#[test]
fn config_warnings_follow_log_level() {
    let fixture = Fixture::new();
    write_two_model_session(&fixture);
    fixture.write_file("ccusage.json", r#"{"defaults":{"json":true,"jsoon":true}}"#);
    for (level, expected) in [("0", false), ("1", true)] {
        let output = claude_command(&fixture)
            .env("LOG_LEVEL", level)
            .args(["claude", "daily", "--offline"])
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr).contains("defaults.jsoon"),
            expected
        );
        assert!(serde_json::from_slice::<serde_json::Value>(&output.stdout).is_ok());
    }
}

#[test]
fn configured_project_filters_focused_and_unified_claude_reports() {
    let fixture = project_filter_fixture();
    for report in ["daily", "weekly", "monthly", "session"] {
        for config in project_filter_configs(report) {
            for command in [&[report][..], &["claude", report]] {
                let json = report_with_project_config(&fixture, command, &config);
                assert_eq!(json["totals"]["totalCost"], 1.25, "{command:?}: {config}");
            }
        }
    }
}

#[test]
fn configured_project_filters_claude_blocks() {
    let fixture = project_filter_fixture();
    for config in project_filter_configs("blocks") {
        for command in [&["blocks"][..], &["claude", "blocks"]] {
            let json = report_with_project_config(&fixture, command, &config);
            let costs = json["blocks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|block| block["costUSD"].as_f64().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(costs, [1.25], "{command:?}: {config}");
        }
    }
}

#[test]
fn legacy_blocks_use_claude_config_for_project_and_token_limit() {
    let fixture = Fixture::new();
    for (project, cost) in [("a", 1.25), ("b", 2.5)] {
        fixture.write_file(
            format!("projects/{project}/session.jsonl"),
            [
                usage_line("2026-09-15T12:00:00Z", project, project, "first", cost),
                usage_line("2026-09-15T12:30:00Z", project, project, "second", 0.0),
            ]
            .join("\n"),
        );
    }
    let config = serde_json::from_str(
        r#"{"claude":{"commands":{"blocks":{"project":"a","tokenLimit":1000}}}}"#,
    )
    .unwrap();
    let json = report_with_project_config(&fixture, &["blocks"], &config);
    let blocks = json["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0]["costUSD"], 1.25);
    assert_eq!(blocks[0]["tokenLimitStatus"]["limit"], 1000);
}

#[test]
fn explicit_claude_session_id_ignores_configured_project() {
    let fixture = project_filter_fixture();
    fixture.write_file(
        "projects/project-b/target.jsonl",
        usage_line("2026-09-15T12:00:00Z", "target", "target", "target", 4.0),
    );
    let config = serde_json::json!({"claude": {"defaults": {"project": "project-a"}}});
    for command in [
        &["session", "--id=target"][..],
        &["claude", "session", "-i", "target"],
        &["session", "--project=project-a", "--id=target"],
        &["claude", "session", "--id", "target", "-p", "project-a"],
    ] {
        let json = report_with_project_config(&fixture, command, &config);
        assert_eq!(json["totalCost"], 4.0, "{command:?}");
    }
}

#[test]
fn legacy_session_id_uses_claude_report_config() {
    let fixture = project_filter_fixture();
    let config = serde_json::json!({"claude": {"commands": {"session": {"since": "20260916"}}}});
    let json = report_with_project_config(&fixture, &["session", "-i", "session"], &config);
    assert!(json.is_null(), "{json}");
}

#[test]
fn unified_project_filter_preserves_other_agents_and_explains_its_scope() {
    let fixture = project_filter_fixture();
    fixture.write_file(
        "grok/sessions/other-project/grok-session/updates.jsonl",
        r#"{"timestamp":1789473600,"params":{"sessionId":"grok-session","update":{"sessionUpdate":"turn_completed","usage":{"inputTokens":20,"outputTokens":10,"modelUsage":{"grok-4.5-build":{"inputTokens":20,"outputTokens":10}}}},"_meta":{"eventId":"grok-event"}}}"#,
    );
    let path = fixture.write_file("config.json", r#"{"defaults":{"project":"project-a"}}"#);
    let note = "The project filter applies only to Claude Code usage.";
    for report in ["daily", "weekly", "monthly", "session"] {
        let mut cmd = claude_command(&fixture);
        cmd.env("GROK_HOME", fixture.path("grok"));
        let output = run_command(
            cmd,
            &[
                report,
                "--offline",
                "--json",
                "--config",
                path.to_str().unwrap(),
            ],
            None,
        );
        let json: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(json["totals"]["totalTokens"], 42, "{report}: {json}");
        assert_eq!(json["notes"], serde_json::json!([note]), "{report}: {json}");
    }

    let args = [
        "weekly",
        "--sections",
        "monthly,session",
        "--offline",
        "--config",
        path.to_str().unwrap(),
    ];
    let table = run_ccusage_output(&fixture, &args, None);
    assert_eq!(
        String::from_utf8_lossy(&table.stderr).matches(note).count(),
        1
    );
    let json = run_ccusage(&fixture, &[&args[..], &["--json"]].concat(), None);
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(json["notes"], serde_json::json!([note]));
}

#[test]
fn project_flag_overrides_configured_project_in_usage_reports() {
    let fixture = project_filter_fixture();
    let config = serde_json::json!({"claude": {"defaults": {"project": "project-a"}}});
    for command in [
        &["claude", "daily", "--project", "project-b"][..],
        &["claude", "weekly", "-p", "project-b"],
        &["claude", "monthly", "--project=project-b"],
        &["claude", "session", "--project", "project-b"],
        &["session", "--project", "project-b"],
    ] {
        let json = report_with_project_config(&fixture, command, &config);
        assert_eq!(json["totals"]["totalCost"], 2.5, "{command:?}: {json}");
    }
}

#[test]
fn project_flag_overrides_configured_project_in_blocks() {
    let fixture = project_filter_fixture();
    let config = serde_json::json!({"claude": {"commands": {"blocks": {"project": "project-a"}}}});
    for command in [
        &["claude", "blocks", "--project=project-b"][..],
        &["blocks", "-p", "project-b"],
    ] {
        let json = report_with_project_config(&fixture, command, &config);
        let blocks = json["blocks"].as_array().unwrap();
        assert_eq!(blocks.len(), 1, "{command:?}: {json}");
        assert_eq!(blocks[0]["costUSD"], 2.5, "{command:?}: {json}");
    }
}

fn project_filter_fixture() -> Fixture {
    let fixture = Fixture::new();
    for (suffix, cost) in [("a", 1.25), ("b", 2.5)] {
        fixture.write_file(
            format!("projects/project-{suffix}/session.jsonl"),
            usage_line(
                "2026-09-15T12:00:00Z",
                "session",
                &format!("message-{suffix}"),
                &format!("request-{suffix}"),
                cost,
            ),
        );
    }
    fixture
}

fn project_filter_configs(report: &str) -> [serde_json::Value; 6] {
    use serde_json::json;

    [
        json!({"defaults": {"project": "project-a"}}),
        json!({"claude": {"defaults": {"project": "project-a"}}}),
        json!({"commands": {report: {"project": "project-a"}}}),
        json!({
            "defaults": {"project": "project-b"},
            "commands": {report: {"project": "project-a"}}
        }),
        json!({"commands": {
            (format!("claude {report}")): {"project": "project-b"},
            (format!("claude:{report}")): {"project": "project-a"}
        }}),
        json!({"claude": {
            "defaults": {"project": "project-b"},
            "commands": {report: {"project": "project-a"}}
        }}),
    ]
}

fn report_with_project_config(
    fixture: &Fixture,
    command: &[&str],
    config: &serde_json::Value,
) -> serde_json::Value {
    let path = fixture.write_file("config.json", config.to_string());
    let args = [
        command,
        &[
            "--offline",
            "--json",
            "--mode",
            "display",
            "--config",
            path.to_str().unwrap(),
        ],
    ]
    .concat();
    let mut cmd = claude_command(fixture);
    cmd.env("CCUSAGE_TEST_NOW", "2026-09-15T13:00:00Z");
    serde_json::from_str(&run_command(cmd, &args, None)).unwrap()
}

#[test]
fn user_config_beside_the_logs_in_xdg_config_home_is_loaded() {
    let fixture = Fixture::new();
    fixture.write_file(
        "xdg-config/claude/projects/project-a/session-a.jsonl",
        usage_line(
            "2026-09-15T12:00:00.000Z",
            "session-a",
            "message-a",
            "request-a",
            1.0,
        ),
    );
    fixture.write_file("xdg-config/claude/ccusage.json", JSON_USER_CONFIG);

    let json = run_with_user_config(&fixture, None);

    assert_eq!(json["totals"]["totalCost"], 1.0);
}

#[test]
fn user_config_in_a_tilde_claude_config_dir_entry_is_loaded() {
    let fixture = Fixture::new();
    fixture.write_file(
        "home/claude-a/projects/project-a/session-a.jsonl",
        usage_line(
            "2026-09-15T12:00:00.000Z",
            "session-a",
            "message-a",
            "request-a",
            1.0,
        ),
    );
    fixture.write_file("home/claude-b/ccusage.json", JSON_USER_CONFIG);

    let json = run_with_user_config(&fixture, Some("~/claude-a,~/claude-b"));

    assert_eq!(json["totals"]["totalCost"], 1.0);
}

#[test]
fn weekly_and_monthly_reports_count_each_in_range_request_once() {
    let fixture = Fixture::new();
    let line = |time: &str, id: &str, model: &str, input: u64, output: u64, cost: f64| {
        serde_json::json!({
            "timestamp": time, "sessionId": "session-a", "requestId": id, "costUSD": cost,
            "message": {"id": id, "model": model, "usage": {"input_tokens": input, "output_tokens": output}},
        })
        .to_string()
    };
    let sonnet = "claude-sonnet-4-20250514";
    let opus = "claude-opus-4-20250514";
    fixture.write_file(
        "projects/project-a/session-a.jsonl",
        [
            line("2026-09-06T23:30:00Z", "before", sonnet, 100, 10, 8.0),
            line("2026-09-07T00:30:00Z", "m1", sonnet, 10, 2, 1.0),
            line("2026-09-07T00:30:01Z", "m1", sonnet, 10, 2, 1.0),
            line("2026-09-12T23:30:00Z", "m2", opus, 30, 4, 2.0),
            line("2026-09-13T00:30:00Z", "m3", opus, 5, 1, 0.5),
            line("2026-10-01T00:30:00Z", "m4", sonnet, 7, 3, 0.75),
        ]
        .join("\n"),
    );

    let report = |command: &str| {
        serde_json::from_str::<serde_json::Value>(&run_ccusage(
            &fixture,
            &[
                "claude",
                command,
                "--since",
                "20260907",
                "--until",
                "20261001",
                "--timezone",
                "UTC",
                "--json",
                "--offline",
                "--mode",
                "display",
            ],
            None,
        ))
        .unwrap()
    };

    let weekly = report("weekly");
    let weeks = weekly["weekly"].as_array().unwrap();
    assert_eq!(weeks.len(), 3, "{weekly}");
    assert_eq!(weeks[0]["week"], "2026-09-06");
    assert_eq!(weeks[0]["totalTokens"], 46);
    assert_eq!(weeks[0]["totalCost"], 3.0);
    assert_eq!(weeks[1]["week"], "2026-09-13");
    assert_eq!(weeks[1]["totalTokens"], 6);
    assert_eq!(weeks[1]["totalCost"], 0.5);
    assert_eq!(weeks[2]["week"], "2026-09-27");
    assert_eq!(weeks[2]["totalTokens"], 10);
    assert_eq!(weeks[2]["totalCost"], 0.75);
    assert_eq!(weekly["totals"]["totalTokens"], 62);
    assert_eq!(weekly["totals"]["totalCost"], 4.25);

    let monthly = report("monthly");
    let months = monthly["monthly"].as_array().unwrap();
    assert_eq!(months.len(), 2, "{monthly}");
    assert_eq!(months[0]["month"], "2026-09");
    assert_eq!(months[0]["totalTokens"], 52);
    assert_eq!(months[0]["totalCost"], 3.5);
    assert_eq!(months[1]["month"], "2026-10");
    assert_eq!(months[1]["totalTokens"], 10);
    assert_eq!(months[1]["totalCost"], 0.75);
    assert_eq!(monthly["totals"]["totalTokens"], 62);
    assert_eq!(monthly["totals"]["totalCost"], 4.25);
}
