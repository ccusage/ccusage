#![cfg(test)]

use ccusage_test_support::Fixture;

mod support;

#[cfg(unix)]
#[test]
fn a_file_linked_from_another_root_is_counted_once_in_either_order() {
    for (agent, key, relative, data) in [
        (
            "amp",
            "AMP_DATA_DIR",
            "threads/t.json",
            r#"{"id":"t1","messages":[{"role":"assistant","model":"gpt-5","timestamp":"2026-05-01T01:02:03Z","usage":{"inputTokens":100,"outputTokens":50}}]}"#,
        ),
        (
            "gemini",
            "GEMINI_DATA_DIR",
            "chats/a.jsonl",
            r#"{"type":"gemini","timestamp":"2026-05-17T11:07:32.000Z","model":"gemini-3-flash-preview","tokens":{"input":100,"output":20}}"#,
        ),
        (
            "claude",
            "CLAUDE_CONFIG_DIR",
            "projects/p/a.jsonl",
            r#"{"timestamp":"2026-05-01T01:02:03.000Z","sessionId":"s1","message":{"model":"claude-sonnet-4-20250514","usage":{"input_tokens":100,"output_tokens":50}}}"#,
        ),
        (
            "opencode",
            "OPENCODE_DATA_DIR",
            "storage/message/s/a.json",
            r#"{"sessionID":"s1","providerID":"openai","modelID":"gpt-5","time":{"created":1767312000000},"tokens":{"input":100,"output":20}}"#,
        ),
        (
            "codebuff",
            "CODEBUFF_DATA_DIR",
            "projects/p/chats/2026-05-01T01-02-03.000Z/chat-messages.json",
            r#"[{"id":"m","role":"assistant","timestamp":"2026-05-01T01:02:03Z","metadata":{"model":"gpt-5","usage":{"inputTokens":100,"outputTokens":50}}}]"#,
        ),
        (
            "qwen",
            "QWEN_DATA_DIR",
            "projects/sample/chats/a.jsonl",
            r#"{"type":"assistant","timestamp":"2026-05-01T01:02:03Z","model":"gpt-5","usageMetadata":{"promptTokenCount":100,"candidatesTokenCount":50,"totalTokenCount":150}}"#,
        ),
        (
            "kimi",
            "KIMI_DATA_DIR",
            "sessions/p/sample/wire.jsonl",
            r#"{"timestamp":1767312000,"message":{"type":"StatusUpdate","payload":{"token_usage":{"input_other":100,"output":50},"message_id":"m"}}}"#,
        ),
        (
            "openclaw",
            "OPENCLAW_DIR",
            "agents/main/sessions/sample.jsonl",
            r#"{"type":"message","id":"m","message":{"id":"m","role":"assistant","model":"gpt-5","provider":"openai","usage":{"input":100,"output":50},"timestamp":"2026-05-01T01:02:03Z"}}"#,
        ),
        (
            "dsh",
            "DSH_HOME",
            "sessions/p/sample/session.v4.jsonl",
            r#"{"type":"session","version":4,"createdAt":1767312000000,"cwd":"/work/p"}
{"type":"request/header","seq":1,"time":1767312000000,"data":{"header":{"config":{"model":"deepseek-v4-pro"}},"reason":"initial"}}
{"type":"assistant/message","seq":2,"time":1767312001000,"data":{"turn":1,"step":1,"message":{"role":"assistant","content":[]},"usage":{"inputTokens":100,"outputTokens":50,"totalTokens":150}}}"#,
        ),
    ] {
        let fixture = Fixture::new();
        let real = fixture.create_dir_all("real");
        let linked = fixture.create_dir_all("linked");
        fixture.write_file(format!("real/{relative}"), format!("{data}\n"));
        let alias = linked.join(relative.replace("sample", "alias"));
        std::fs::create_dir_all(alias.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(real.join(relative), alias).unwrap();
        for kind in ["daily", "session"] {
            let load = |roots: String| {
                let output = support::hermetic_command(fixture.root())
                    .env(key, roots)
                    .args([agent, kind, "--json", "--offline"])
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{agent} {kind}");
                let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
                assert_eq!(report["totals"]["inputTokens"], 100, "{agent} {kind}");
                report
            };
            let original = load(real.display().to_string());
            load(linked.display().to_string());
            for (first, second) in [(&real, &linked), (&linked, &real)] {
                let actual = load(format!("{},{}", first.display(), second.display()));
                assert_eq!(actual, original, "{agent} {kind}");
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn a_configured_kimi_store_owns_its_sessions_even_through_two_links() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let first = fixture.path("first");
    let second = fixture.path("outer/inner");
    fixture.write_file("first/config.json", r#"{"model":"first-model"}"#);
    fixture.write_file("second/config.json", r#"{"model":"second-model"}"#);
    fixture.write_file(
        "second/sessions/group/s/wire.jsonl",
        r#"{"timestamp":1767312000,"message":{"type":"StatusUpdate","payload":{"token_usage":{"input_other":100}}}}"#,
    );
    symlink(
        fixture.path("second/sessions/group"),
        fixture.create_dir_all("first/sessions").join("group"),
    )
    .unwrap();
    symlink(fixture.create_dir_all("bridge"), fixture.path("outer")).unwrap();
    symlink(fixture.path("second"), &second).unwrap();
    let load = |roots: String| {
        let output = support::hermetic_command(fixture.root())
            .env("KIMI_DATA_DIR", roots)
            .args(["kimi", "daily", "--json", "--offline"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["totals"]["inputTokens"], 100);
        report
    };
    let original = load(second.display().to_string());
    assert_ne!(load(first.display().to_string()), original);
    for (a, b) in [(&first, &second), (&second, &first)] {
        assert_eq!(load(format!("{},{}", a.display(), b.display())), original);
    }
}

#[test]
fn debug_reports_missing_home_once_for_every_default_root_reader() {
    let fixture = Fixture::new();
    for agent in ["zcode", "goose", "antigravity"] {
        let output = support::hermetic_command(fixture.root())
            .env_remove("HOME")
            .env_remove("USERPROFILE")
            .env_remove("XDG_CONFIG_HOME")
            .env("LOG_LEVEL", "0")
            .args([agent, "daily", "--debug", "--offline", "--json"])
            .output()
            .unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(
            stderr
                .matches("Unable to resolve default data roots: home directory is not set")
                .count(),
            1,
            "{agent}: {stderr}"
        );
    }
}
