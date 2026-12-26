#![cfg(test)]

use ccusage_test_support::Fixture;

mod support;

fn droid_and_hermes() -> Fixture {
    let fixture = Fixture::new();
    let root = fixture.root();
    let droid = root.join("droid");
    let hermes = root.join("hermes");
    std::fs::create_dir(&droid).unwrap();
    std::fs::create_dir(&hermes).unwrap();
    let model = "deepinfra/zai-org/GLM-4.7-Flash";
    std::fs::write(
        droid.join("test.settings.json"),
        serde_json::json!({
            "model": model,
            "providerLock": "deepinfra",
            "providerLockTimestamp": "2026-11-17T10:00:00Z",
            "tokenUsage": {"inputTokens": 1_000_000, "outputTokens": 1_000_000}
        })
        .to_string(),
    )
    .unwrap();
    sqlite::open(hermes.join("state.db"))
        .unwrap()
        .execute(format!(
            "CREATE TABLE sessions (id TEXT, model TEXT, billing_provider TEXT, started_at REAL,
             message_count INTEGER, input_tokens INTEGER, output_tokens INTEGER, cache_read_tokens INTEGER,
             cache_write_tokens INTEGER, reasoning_tokens INTEGER, estimated_cost_usd REAL, actual_cost_usd REAL);
             INSERT INTO sessions (id, model, started_at, message_count, input_tokens, output_tokens)
             VALUES ('test', '{model}', 1794909600, 0, 999998, 1000000);
             INSERT INTO sessions (id, model, started_at, message_count, input_tokens, output_tokens)
             VALUES ('test-null', '{model}', 1794909601, NULL, 1, 0), ('test-fraction', '{model}', 1794909602, -0.5, 1, 0);"
        ))
        .unwrap();

    fixture
}

fn unified(args: &[&str]) -> serde_json::Value {
    let fixture = droid_and_hermes();
    let output = support::hermetic_command(fixture.root())
        .env("DROID_SESSIONS_DIR", fixture.path("droid"))
        .env("HERMES_HOME", fixture.path("hermes"))
        .args(args)
        .args(["--json", "--offline", "--mode", "calculate"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn unified_session_preserves_zero_and_missing_hermes_message_counts() {
    let report = unified(&["session"]);
    let sessions = report["session"].as_array().unwrap();
    let row = |agent: &str, period: &str| {
        sessions
            .iter()
            .find(|row| row["agent"] == agent && row["period"] == period)
            .unwrap()
    };
    assert_eq!(
        row("hermes", "test")["metadata"]["messageCount"],
        0,
        "{report}"
    );
    assert!(
        row("hermes", "test-null")["metadata"]
            .get("messageCount")
            .is_none(),
        "{report}"
    );
    assert!(
        row("hermes", "test-fraction")["metadata"]
            .get("messageCount")
            .is_none(),
        "{report}"
    );
    let droid = sessions.iter().find(|row| row["agent"] == "droid").unwrap();
    assert!(droid["metadata"].get("messageCount").is_none(), "{report}");
}

#[test]
fn unified_calculate_uses_the_logged_host_listing_for_droid_and_hermes() {
    let report = unified(&["daily", "--by-agent"]);
    let day = report["daily"].as_array().unwrap().first().unwrap();
    let rows = day["agents"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{report}");
    let total = day["totalCost"].as_f64().unwrap();
    for agent in ["droid", "hermes"] {
        let row = rows.iter().find(|row| row["agent"] == agent).unwrap();
        let cost = row["totalCost"].as_f64().unwrap();
        assert!(
            (cost - 0.46).abs() < 1e-12,
            "{agent} billed ${cost}: {report}"
        );
    }
    assert!((total - 0.92).abs() < 1e-12, "{report}");
}
