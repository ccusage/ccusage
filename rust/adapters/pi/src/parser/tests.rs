use ccusage_core::pricing::MatchKind;

use super::*;
use ccusage_test_support::fs_fixture;
use std::path::Path;

fn read_session_file(
    path: &Path,
    tz: &JiffTimeZone,
    mode: CostMode,
    pricing: PriceTable<'_>,
) -> crate::Result<Vec<PiLoadedEntry>> {
    read_session_file_data_for_store_with_diagnostics(
        path,
        path.parent().and_then(Path::parent).unwrap(),
        tz,
        mode,
        pricing,
        "pi",
        &Diagnostics::new("pi"),
    )
    .map(|data| data.entries)
    .map_err(|error| ccusage_core::cli_error(error.to_string()))
}

fn read_session_file_for_store(
    path: &Path,
    store_root: &Path,
    tz: &JiffTimeZone,
    mode: CostMode,
    pricing: PriceTable<'_>,
    store_name: &str,
) -> crate::Result<Vec<PiLoadedEntry>> {
    read_session_file_data_for_store_with_diagnostics(
        path,
        store_root,
        tz,
        mode,
        pricing,
        store_name,
        &Diagnostics::new("pi"),
    )
    .map(|data| data.entries)
    .map_err(|error| ccusage_core::cli_error(error.to_string()))
}

fn pricing_for_cost_tests() -> ccusage_core::PricingMap {
    ccusage_test_support::install_pricing_snapshots();
    let mut pricing = ccusage_core::PricingMap::default();
    pricing.load_json(
        r#"{
                "[pi] test-model": {
                    "input_cost_per_token": 0.000002,
                    "output_cost_per_token": 0.000008
                },
                "[omp] test-model": {
                    "input_cost_per_token": 0.000002,
                    "output_cost_per_token": 0.000008
                }
            }"#,
    );
    pricing
}

fn usage_for_cost_tests() -> crate::TokenUsageRaw {
    crate::TokenUsageRaw {
        input_tokens: 1000,
        output_tokens: 2000,
        ..crate::TokenUsageRaw::default()
    }
}

fn pricing_with_override(model: &str) -> ccusage_core::PricingMap {
    let model = model.to_string();
    let override_value = crate::cli::PricingOverride {
        input_cost_per_token: Some(0.001),
        output_cost_per_token: Some(0.002),
        ..Default::default()
    };
    ccusage_core::PricingMap::load_with_overrides(true, false, [(&model, &override_value)])
}

#[test]
fn default_store_auto_uses_pricing_override_over_recorded_cost() {
    ccusage_test_support::install_pricing_snapshots();
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"my-custom-model","usage":{"input":1000,"output":2000,"cost":{"total":0}}}}"#,
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let pricing = pricing_with_override("[pi] my-custom-model");

    let auto = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Auto,
        PriceTable::Auto(&pricing),
    )
    .unwrap();
    assert_eq!(auto[0].cost, 5.0);
    assert_eq!(auto[0].recorded_cost, Some(0.0));
    assert_eq!(auto[0].missing_pricing_model, None);

    let display = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
    )
    .unwrap();
    assert_eq!(display[0].cost, 0.0);
}

#[test]
fn named_store_auto_uses_pricing_override_over_recorded_cost() {
    ccusage_test_support::install_pricing_snapshots();
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"my-custom-model","usage":{"input":1000,"output":2000,"cost":{"total":0}}}}"#,
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let pricing = pricing_with_override("[omp] my-custom-model");

    let auto = read_session_file_for_store(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Auto,
        PriceTable::Auto(&pricing),
        "omp",
    )
    .unwrap();
    assert_eq!(auto[0].cost, 5.0);
    assert_eq!(auto[0].recorded_cost, Some(0.0));
    assert_eq!(auto[0].missing_pricing_model, None);

    let display = read_session_file_for_store(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
        "omp",
    )
    .unwrap();
    assert_eq!(display[0].cost, 0.0);
}

#[test]
fn bare_model_override_applies_to_default_and_named_stores() {
    ccusage_test_support::install_pricing_snapshots();
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"my-custom-model","usage":{"input":1000,"output":2000,"cost":{"total":0}}}}"#,
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let pricing = pricing_with_override("my-custom-model");

    let default = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Auto,
        PriceTable::Auto(&pricing),
    )
    .unwrap();
    assert_eq!(default[0].cost, 5.0);
    assert_eq!(default[0].missing_pricing_model, None);

    let named = read_session_file_for_store(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Auto,
        PriceTable::Auto(&pricing),
        "omp",
    )
    .unwrap();
    assert_eq!(named[0].cost, 5.0);
    assert_eq!(named[0].missing_pricing_model, None);
}

#[test]
fn skips_and_diagnoses_token_counts_that_exceed_the_u64_range() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": concat!(
            r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"gpt-5","usage":{"input":18446744073709551615,"output":1}}}"#,
            "\n",
            r#"{"type":"message","timestamp":"2026-01-02T00:00:01.000Z","message":{"role":"assistant","model":"gpt-5","usage":{"input":10,"output":1}}}"#,
            "\n",
        ),
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let diagnostics = Diagnostics::new("pi");

    let data = read_session_file_data_for_store_with_diagnostics(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
        "pi",
        &diagnostics,
    )
    .unwrap();

    assert_eq!(data.entries.len(), 1);
    assert_eq!(data.entries[0].entry.usage.input_tokens, 10);
    assert_eq!(diagnostics.skipped(SkipKind::InvalidData), 1);
}

#[test]
fn diagnoses_assistant_usage_without_a_valid_timestamp() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": concat!(
            r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"gpt-5","usage":{"input":10,"output":1}}}"#,
            "\n",
            r#"{"type":"message","timestamp":"SECRET_CANARY","message":{"role":"assistant","model":"gpt-5","usage":{"input":10,"output":1}}}"#,
            "\n",
            r#"{"type":"message","message":{"role":"assistant","model":"gpt-5","usage":{"input":10,"output":1}}}"#,
            "\n",
            r#"{"type":"message","message":{"role":"assistant","model":"gpt-5","usage":{"input":0,"output":0}}}"#,
            "\n",
        ),
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let diagnostics = Diagnostics::new("pi");

    let data = read_session_file_data_for_store_with_diagnostics(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
        "pi",
        &diagnostics,
    )
    .unwrap();

    assert_eq!(data.entries.len(), 1);
    assert_eq!(diagnostics.skipped(SkipKind::InvalidTimestamp), 2);
    let warnings = diagnostics
        .warnings(&crate::cli::SharedArgs {
            debug: true,
            ..Default::default()
        })
        .join("\n");
    assert!(warnings.contains("agent_session-a.jsonl:2"));
    assert!(warnings.contains("agent_session-a.jsonl:3"));
    assert!(!warnings.contains("SECRET_CANARY"));
}

#[test]
fn keeps_total_only_usage_out_of_output_tokens() {
    let pricing = pricing_for_cost_tests();
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"test-model","usage":{"totalTokens":333}}}"#,
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");

    let entries = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Calculate,
        PriceTable::Calculate(&pricing),
    )
    .unwrap();

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].usage.output_tokens, 0);
    assert_eq!(entries[0].extra_total_tokens, 333);
    assert_eq!(entries[0].cost, 0.0);
}

#[test]
fn sets_missing_pricing_model_when_model_not_in_pricing() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"unknown-model-xyz","usage":{"input":100,"output":200}}}"#,
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");

    let pricing = ccusage_core::PricingMap::default();
    let entries = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Calculate,
        PriceTable::Calculate(&pricing),
    )
    .unwrap();

    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].missing_pricing_model.as_deref(),
        Some("unknown-model-xyz")
    );
}

#[test]
fn named_store_name_does_not_price_unknown_models() {
    ccusage_test_support::install_pricing_snapshots();
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"totally-unknown-model","usage":{"input":1000000,"output":1000000}}}"#,
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let mut pricing = ccusage_core::PricingMap::default();
    pricing.load_json(
        r#"{
                "o3": {
                    "input_cost_per_token": 0.000002,
                    "output_cost_per_token": 0.000008
                }
            }"#,
    );

    let entries = read_session_file_for_store(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Calculate,
        PriceTable::Calculate(&pricing),
        "o3",
    )
    .unwrap();

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].cost, 0.0);
    assert_eq!(
        entries[0].missing_pricing_model.as_deref(),
        Some("totally-unknown-model")
    );
}

#[test]
fn named_store_name_does_not_outmatch_real_model_pricing() {
    ccusage_test_support::install_pricing_snapshots();
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"o3","usage":{"input":1000,"output":2000}}}"#,
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let mut pricing = ccusage_core::PricingMap::default();
    pricing.load_json(
        r#"{
                "o3": {
                    "input_cost_per_token": 0.000002,
                    "output_cost_per_token": 0.000008
                },
                "deepseek-chat": {
                    "input_cost_per_token": 0.001,
                    "output_cost_per_token": 0.001
                }
            }"#,
    );

    let entries = read_session_file_for_store(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Calculate,
        PriceTable::Calculate(&pricing),
        "deepseek-chat",
    )
    .unwrap();

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].cost, 0.018000000000000002);
    assert_eq!(entries[0].missing_pricing_model, None);
}

#[test]
fn named_store_prefixed_pricing_override_wins_before_unprefixed_lookup() {
    ccusage_test_support::install_pricing_snapshots();
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"gpt-5.4","usage":{"input":1000,"output":2000}}}"#,
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let mut pricing = ccusage_core::PricingMap::default();
    pricing.load_json(
        r#"{
                "gpt-5.4": {
                    "input_cost_per_token": 0.001,
                    "output_cost_per_token": 0.001
                },
                "[omp] gpt-5.4": {
                    "input_cost_per_token": 0.000002,
                    "output_cost_per_token": 0.000008
                }
            }"#,
    );

    let entries = read_session_file_for_store(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Calculate,
        PriceTable::Calculate(&pricing),
        "omp",
    )
    .unwrap();

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].cost, 0.018000000000000002);
    assert_eq!(entries[0].missing_pricing_model, None);
}

#[test]
fn no_missing_pricing_model_in_display_mode() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"unknown-model-xyz","usage":{"input":100,"output":200}}}"#,
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");

    let entries = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
    )
    .unwrap();

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].missing_pricing_model, None);
}

#[test]
fn no_missing_pricing_model_when_auto_mode_has_display_cost() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"unknown-model-xyz","usage":{"input":100,"output":200,"cost":{"total":0.05}}}}"#,
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");

    let pricing = ccusage_core::PricingMap::default();
    let entries = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Auto,
        PriceTable::Auto(&pricing),
    )
    .unwrap();

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].missing_pricing_model, None);
}

#[test]
fn keeps_record_when_cost_is_not_an_object() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"gpt-5","usage":{"input":100,"output":200,"cost":0}}}"#,
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");

    let entries = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
    )
    .unwrap();

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].usage.input_tokens, 100);
    assert_eq!(entries[0].usage.output_tokens, 200);
}

#[test]
fn prefixes_named_store_models_with_store_name() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"gpt-5","usage":{"input":100,"output":200}}}"#,
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");

    let entries = read_session_file_for_store(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
        "omp",
    )
    .unwrap();

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].model.as_deref(), Some("[omp] gpt-5"));
    assert_eq!(entries[0].model.as_deref(), Some("[omp] gpt-5"));
}

#[test]
fn includes_named_store_in_dedupe_identity() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"gpt-5","usage":{"input":100,"output":200}}}"#,
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");

    let pi = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
    )
    .unwrap()
    .pop()
    .unwrap();
    let omp = read_session_file_for_store(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
        "omp",
    )
    .unwrap()
    .pop()
    .unwrap();

    assert_ne!(entry_id(&pi), entry_id(&omp));
}

#[test]
fn classifies_the_parent_session_of_a_header() {
    let header = |parent: &str| {
        let line =
            format!(r#"{{"type":"session","timestamp":"2026-01-01T00:00:00.000Z"{parent}}}"#);
        parse_session_header(line.as_bytes())
            .unwrap()
            .parent_session
    };

    assert_eq!(header(""), ParentSession::Absent);
    assert_eq!(header(r#","parentSession":null"#), ParentSession::Malformed);
    assert_eq!(header(r#","parentSession":5"#), ParentSession::Malformed);
    assert_eq!(header(r#","parentSession":"  ""#), ParentSession::Malformed);
    assert_eq!(
        header(r#","parentSession":" /a/b.jsonl ""#),
        ParentSession::Path(PathBuf::from("/a/b.jsonl"))
    );
}

#[test]
fn reads_the_session_header_after_a_leading_title_line() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": [
            r#"{"type":"title","v":1,"title":"repro","updatedAt":"2026-01-01T10:00:00.000Z","pad":"        "}"#,
            r#"{"type":"session","version":3,"id":"session-a","timestamp":"2026-01-01T00:00:00.000Z","parentSession":"parent"}"#,
            r#"{"type":"message","id":"u1","timestamp":"2026-01-01T00:00:01.000Z","message":{"role":"user","content":"hello"}}"#,
            r#"{"type":"message","id":"a1","parentId":"u1","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"test-model","usage":{"input":1000,"output":2000}}}"#,
        ]
        .join("\n"),
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");

    let header = read_session_header(&file, &Diagnostics::new("pi"))
        .unwrap()
        .header
        .unwrap();
    assert_eq!(header.session_id.as_deref(), Some("session-a"));
    assert_eq!(
        header.parent_session,
        ParentSession::Path(PathBuf::from("parent"))
    );

    let data = read_session_file_data_for_store_with_diagnostics(
        &file,
        &fixture.path("sessions"),
        &JiffTimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
        "omp",
        &Diagnostics::new("omp"),
    )
    .unwrap();
    assert_eq!(
        data.header.unwrap().parent_session,
        ParentSession::Path(PathBuf::from("parent"))
    );
    assert!(matches!(data.entry_links, PiEntryLinks::Linked(_)));
    assert_eq!(data.entries.len(), 1);
}

#[test]
fn auto_recalculates_negative_but_keeps_zero_source_cost_for_default_and_named_stores() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": [
            r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"test-model","usage":{"input":1000,"output":2000,"cost":{"total":-1.25}}}}"#,
            r#"{"type":"message","timestamp":"2026-01-02T00:01:00.000Z","message":{"role":"assistant","model":"test-model","usage":{"input":1000,"output":2000,"cost":{"total":0}}}}"#,
        ]
        .join("\n"),
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let pricing = pricing_for_cost_tests();
    let expected_cost = 0.018000000000000002;

    let default_entries = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Auto,
        PriceTable::Auto(&pricing),
    )
    .unwrap();
    assert_eq!(default_entries.len(), 2);
    assert_eq!(default_entries[0].cost, expected_cost);
    assert_eq!(default_entries[0].recorded_cost, Some(-1.25));
    assert_eq!(default_entries[1].cost, 0.0);
    assert_eq!(default_entries[1].recorded_cost, Some(0.0));

    let named_entries = read_session_file_for_store(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Auto,
        PriceTable::Auto(&pricing),
        "omp",
    )
    .unwrap();
    assert_eq!(named_entries.len(), 2);
    assert_eq!(named_entries[0].cost, expected_cost);
    assert_eq!(named_entries[0].recorded_cost, Some(-1.25));
    assert_eq!(named_entries[1].cost, 0.0);
    assert_eq!(named_entries[1].recorded_cost, Some(0.0));
}

#[test]
fn auto_recalculates_non_finite_source_cost_while_display_preserves_it() {
    let pricing = pricing_for_cost_tests();
    let usage = usage_for_cost_tests();
    let candidates = [("test-model", MatchKind::Fuzzy)];
    let cost = |stored_cost, mode| {
        price_entry(
            EntryPricing {
                granularity: UsageGranularity::Request,
                usage,
                reasoning_tokens: 0,
                reported_model: None,
                candidates: &candidates,
                stored_cost,
                timestamp: None,
            },
            PriceTable::for_map(mode, &pricing),
        )
        .cost
    };
    assert!(cost(Some(f64::NAN), CostMode::Display).is_nan());
    assert_eq!(
        cost(
            source_cost_for_mode(Some(f64::INFINITY), CostMode::Auto, false),
            CostMode::Auto,
        ),
        0.018000000000000002
    );
    assert_eq!(
        cost(Some(f64::NEG_INFINITY), CostMode::Calculate),
        0.018000000000000002
    );
}

#[test]
fn auto_reports_missing_pricing_for_invalid_source_cost() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"unknown-model","usage":{"input":1000,"output":2000,"cost":{"total":-1.25}}}}"#,
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let pricing = ccusage_core::PricingMap::default();

    let default_entry = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Auto,
        PriceTable::Auto(&pricing),
    )
    .unwrap()
    .pop()
    .unwrap();
    assert_eq!(default_entry.cost, 0.0);
    assert_eq!(
        default_entry.missing_pricing_model.as_deref(),
        Some("unknown-model")
    );

    let named_entry = read_session_file_for_store(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Auto,
        PriceTable::Auto(&pricing),
        "omp",
    )
    .unwrap()
    .pop()
    .unwrap();
    assert_eq!(named_entry.cost, 0.0);
    assert_eq!(
        named_entry.missing_pricing_model.as_deref(),
        Some("unknown-model")
    );
}

#[test]
fn a_raw_id_override_beats_a_configured_alias_for_a_labeled_model() {
    ccusage_test_support::install_pricing_snapshots();
    let _aliases = ccusage_core::model_aliases::set_model_aliases_for_tests([(
        "pi-alias-source",
        "pi-alias-target",
    )]);
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"pi-alias-source","usage":{"input":1000,"output":2000}}}"#,
    });
    let mut pricing = ccusage_core::PricingMap::default();
    pricing.load_json(
        r#"{"pi-alias-target": {"input_cost_per_token": 0.1, "output_cost_per_token": 0.1}}"#,
    );
    let model = "pi-alias-source".to_owned();
    let rates = crate::cli::PricingOverride {
        input_cost_per_token: Some(0.001),
        output_cost_per_token: Some(0.002),
        ..Default::default()
    };
    let pricing = pricing.with_user_overrides([(&model, &rates)]);
    let entries = read_session_file(
        &fixture.path("sessions/project-a/agent_session-a.jsonl"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Auto,
        PriceTable::Auto(&pricing),
    )
    .unwrap();
    assert_eq!(entries[0].cost, 5.0);
}

#[test]
fn counts_omp_model_usage_entries_with_their_own_model_and_cost() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": [
            r#"{"type":"model_usage","id":"m1","parentId":null,"timestamp":"2026-01-02T00:00:00.000Z","purpose":"title","role":"tiny","api":"openai-responses","provider":"openai","model":"test-model","usage":{"input":1000,"output":2000,"cacheRead":0,"cacheWrite":0,"totalTokens":3000,"cost":{"total":0.5}},"stopReason":"stop"}"#,
            r#"{"type":"model_usage","id":"m2","parentId":"m1","timestamp":"2026-01-02T00:01:00.000Z","purpose":"judgment","api":"openai-responses","provider":"openai","model":"test-model","usage":{"input":1000,"output":2000,"totalTokens":3000},"stopReason":"stop"}"#,
        ]
        .join("\n"),
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let pricing = pricing_for_cost_tests();
    let calculated = 0.018000000000000002;
    let costs = |mode, table| {
        read_session_file_for_store(
            &file,
            &fixture.path("sessions"),
            &jiff::tz::TimeZone::UTC,
            mode,
            table,
            "omp",
        )
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry.model.clone(),
                entry.usage.input_tokens,
                entry.usage.output_tokens,
                entry.cost,
            )
        })
        .collect::<Vec<_>>()
    };
    let model = || Some("[omp] test-model".to_string());

    assert_eq!(
        costs(CostMode::Display, PriceTable::Display),
        [(model(), 1000, 2000, 0.5), (model(), 1000, 2000, 0.0)]
    );
    assert_eq!(
        costs(CostMode::Auto, PriceTable::Auto(&pricing)),
        [
            (model(), 1000, 2000, 0.5),
            (model(), 1000, 2000, calculated)
        ]
    );
    assert_eq!(
        costs(CostMode::Calculate, PriceTable::Calculate(&pricing)),
        [
            (model(), 1000, 2000, calculated),
            (model(), 1000, 2000, calculated)
        ]
    );
}

#[test]
fn counts_pi_usage_entries_tool_results_and_summaries() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": [
            r#"{"type":"message","id":"a1","parentId":null,"timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","provider":"openai","model":"main-model","usage":{"input":1,"output":1,"cost":{"total":0.1}}}}"#,
            r#"{"type":"usage","id":"w1","parentId":"a1","timestamp":"2026-01-02T00:00:01.000Z","kind":"cache_warm","provider":"openai","model":"side-model","usage":{"input":2,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":3,"cost":{"total":0.2}}}"#,
            r#"{"type":"message","id":"t1","parentId":"w1","timestamp":"2026-01-02T00:00:02.000Z","message":{"role":"toolResult","toolCallId":"call-1","toolName":"advisor","content":[],"isError":false,"usage":{"input":3,"output":1,"cost":{"total":0.3}}}}"#,
            r#"{"type":"compaction","id":"c1","parentId":"t1","timestamp":"2026-01-02T00:00:03.000Z","summary":"s","firstKeptEntryId":"t1","tokensBefore":10,"usage":{"input":4,"output":1,"cost":{"total":0.4}}}"#,
            r#"{"type":"branch_summary","id":"b1","parentId":"c1","timestamp":"2026-01-02T00:00:04.000Z","fromId":"c1","summary":"s","usage":{"input":5,"output":1,"cost":{"total":0.5}}}"#,
        ]
        .join("\n"),
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");

    let entries = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
    )
    .unwrap();

    assert_eq!(
        entries
            .iter()
            .map(|entry| (entry.model.as_deref(), entry.usage.input_tokens, entry.cost))
            .collect::<Vec<_>>(),
        [
            (Some("[pi] main-model"), 1, 0.1),
            (Some("[pi] side-model"), 2, 0.2),
            (None, 3, 0.3),
            (None, 4, 0.4),
            (None, 5, 0.5),
        ]
    );
}

#[test]
fn diagnoses_malformed_pi_usage_carriers() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": [
            r#"{"type":"usage","timestamp":"2026-01-02T00:00:00.000Z","model":"side-model","usage":"SECRET_CANARY"}"#,
            r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"toolResult","usage":"SECRET_CANARY"}}"#,
            r#"{"type":"compaction","timestamp":"2026-01-02T00:00:00.000Z","usage":"SECRET_CANARY"}"#,
            r#"{"type":"branch_summary","timestamp":"2026-01-02T00:00:00.000Z","usage":"SECRET_CANARY"}"#,
            r#"{"type":"custom","timestamp":"2026-01-02T00:00:00.000Z","usage":"SECRET_CANARY"}"#,
        ]
        .join("\n"),
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let diagnostics = Diagnostics::new("pi");

    read_session_file_data_for_store_with_diagnostics(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
        "pi",
        &diagnostics,
    )
    .unwrap();

    assert_eq!(diagnostics.skipped(SkipKind::InvalidData), 4);
}

#[test]
fn ignores_usage_on_records_pi_does_not_count() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": [
            r#"{"type":"custom","timestamp":"2026-01-02T00:00:00.000Z","model":"test-model","usage":{"input":1000,"output":2000}}"#,
            r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"user","model":"test-model","usage":{"input":1000,"output":2000}}}"#,
            r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","model":"test-model","usage":{"input":1000,"output":2000},"message":{"role":"assistant","model":"test-model","usage":{"input":7,"output":3}}}"#,
        ]
        .join("\n"),
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");

    let entries = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
    )
    .unwrap();

    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.usage.input_tokens)
            .collect::<Vec<_>>(),
        [7]
    );
}

#[test]
fn keeps_zero_token_usage_with_a_positive_recorded_cost() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": [
            r#"{"type":"usage","id":"w1","parentId":null,"timestamp":"2026-01-02T00:00:00.000Z","kind":"extension","provider":"openai","model":"side-model","usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":0,"cost":{"total":0.25}}}"#,
            r#"{"type":"usage","id":"w2","parentId":"w1","timestamp":"2026-01-02T00:00:01.000Z","kind":"extension","provider":"openai","model":"side-model","usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":0,"cost":{"total":0}}}"#,
        ]
        .join("\n"),
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let pricing = pricing_for_cost_tests();

    for (mode, costs) in [
        (CostMode::Display, vec![0.25]),
        (CostMode::Auto, vec![0.25]),
        (CostMode::Calculate, vec![]),
    ] {
        let entries = read_session_file(
            &file,
            &jiff::tz::TimeZone::UTC,
            mode,
            PriceTable::for_map(mode, &pricing),
        )
        .unwrap();

        assert_eq!(
            entries.iter().map(|entry| entry.cost).collect::<Vec<_>>(),
            costs,
            "mode={mode:?}"
        );
    }
}

#[test]
fn prices_tokens_in_auto_when_the_cost_object_has_no_total() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"test-model","usage":{"input":1000,"output":2000,"cost":{"cacheRead":0}}}}"#,
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let pricing = pricing_for_cost_tests();

    let auto = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Auto,
        PriceTable::Auto(&pricing),
    )
    .unwrap();
    assert!(
        (auto[0].cost - 0.018).abs() < 1e-12,
        "cost={}",
        auto[0].cost
    );
    assert_eq!(auto[0].recorded_cost, None);

    let display = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
    )
    .unwrap();
    assert_eq!(display[0].cost, 0.0);
    assert_eq!(display[0].recorded_cost, None);
}

#[test]
fn ignores_an_outer_usage_field_on_an_assistant_message() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","usage":"unrelated","message":{"role":"assistant","model":"test-model","usage":{"input":7,"output":3}}}"#,
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let diagnostics = Diagnostics::new("pi");

    let entries = read_session_file_data_for_store_with_diagnostics(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
        "pi",
        &diagnostics,
    )
    .unwrap()
    .entries;

    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.usage.input_tokens)
            .collect::<Vec<_>>(),
        [7]
    );
    assert_eq!(diagnostics.skipped(SkipKind::InvalidData), 0);
}

#[test]
fn ignores_a_malformed_usage_object_on_the_carrier_pi_does_not_read() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": [
            r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","usage":{"input":1,"input":2},"message":{"role":"assistant","model":"test-model","usage":{"input":7,"output":3}}}"#,
            r#"{"type":"message","timestamp":"2026-01-02T00:00:01.000Z","usage":{"input":1e400},"message":{"role":"assistant","model":"test-model","usage":{"input":8,"output":3}}}"#,
            r#"{"type":"usage","timestamp":"2026-01-02T00:00:02.000Z","model":"side-model","usage":{"input":9,"output":3},"message":{"usage":{"input":1,"input":2}}}"#,
            r#"{"type":"usage","timestamp":"2026-01-02T00:00:03.000Z","model":"side-model","usage":{"input":10,"output":3},"message":{"usage":{"input":1e400}}}"#,
        ]
        .join("\n"),
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let diagnostics = Diagnostics::new("pi");

    let entries = read_session_file_data_for_store_with_diagnostics(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
        "pi",
        &diagnostics,
    )
    .unwrap()
    .entries;

    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.usage.input_tokens)
            .collect::<Vec<_>>(),
        [7, 8, 9, 10]
    );
    assert_eq!(diagnostics.skipped(SkipKind::InvalidData), 0);
    assert_eq!(diagnostics.skipped(SkipKind::UndecodedUsage), 0);
}

#[test]
fn diagnoses_a_malformed_usage_object_on_the_carrier_pi_reads() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": [
            r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"test-model","usage":{"input":1,"input":2}}}"#,
            r#"{"type":"message","timestamp":"2026-01-02T00:00:01.000Z","message":{"role":"assistant","model":"test-model","usage":{"input":1e400}}}"#,
            r#"{"type":"usage","timestamp":"2026-01-02T00:00:02.000Z","model":"side-model","usage":{"input":1,"input":2}}"#,
            r#"{"type":"usage","timestamp":"2026-01-02T00:00:03.000Z","model":"side-model","usage":{"input":1e400}}"#,
        ]
        .join("\n"),
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let diagnostics = Diagnostics::new("pi");

    let entries = read_session_file_data_for_store_with_diagnostics(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
        "pi",
        &diagnostics,
    )
    .unwrap()
    .entries;

    assert!(entries.is_empty());
    assert_eq!(diagnostics.skipped(SkipKind::InvalidData), 4);
}

#[test]
fn ignores_a_repeated_usage_key_on_the_carrier_pi_does_not_read() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": [
            r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","usage":1,"usage":2,"message":{"role":"assistant","model":"test-model","usage":{"input":7,"output":3}}}"#,
            r#"{"type":"usage","timestamp":"2026-01-02T00:00:01.000Z","model":"side-model","usage":{"input":9,"output":3},"message":{"usage":1,"usage":2}}"#,
        ]
        .join("\n"),
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let diagnostics = Diagnostics::new("pi");

    let entries = read_session_file_data_for_store_with_diagnostics(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
        "pi",
        &diagnostics,
    )
    .unwrap()
    .entries;

    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.usage.input_tokens)
            .collect::<Vec<_>>(),
        [7, 9]
    );
    assert_eq!(diagnostics.skipped(SkipKind::InvalidData), 0);
    assert_eq!(diagnostics.skipped(SkipKind::UndecodedUsage), 0);
}

#[test]
fn diagnoses_a_repeated_usage_key_on_the_carrier_pi_reads_and_keeps_following_lines() {
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": [
            r#"{"type":"message","timestamp":"2026-01-02T00:00:00.000Z","message":{"role":"assistant","model":"test-model","usage":{"input":1},"usage":{"input":2}}}"#,
            r#"{"type":"usage","timestamp":"2026-01-02T00:00:01.000Z","model":"side-model","usage":{"input":1},"usage":{"input":2}}"#,
            r#"{"type":"message","timestamp":"2026-01-02T00:00:02.000Z","message":{"role":"assistant","model":"test-model","usage":{"input":7,"output":3}}}"#,
        ]
        .join("\n"),
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let diagnostics = Diagnostics::new("pi");

    let entries = read_session_file_data_for_store_with_diagnostics(
        &file,
        &fixture.path("sessions"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
        "pi",
        &diagnostics,
    )
    .unwrap()
    .entries;

    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.usage.input_tokens)
            .collect::<Vec<_>>(),
        [7]
    );
    assert_eq!(diagnostics.skipped(SkipKind::InvalidData), 2);
    assert_eq!(diagnostics.skipped(SkipKind::UndecodedUsage), 0);
}

#[test]
fn calculate_mode_routes_direct_and_foreign_providers_across_scheduled_cutoff() {
    ccusage_test_support::install_pricing_snapshots();
    let pricing = ccusage_core::PricingMap::load_embedded();
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": [
            r#"{"type":"message","timestamp":"2026-07-29T12:00:00Z","message":{"role":"assistant","provider":"openai","model":"gpt-5.6-luna","usage":{"input":100000,"output":0,"cost":{"total":9.99}}}}"#,
            r#"{"type":"message","timestamp":"2026-07-29T12:01:00Z","message":{"role":"assistant","provider":"openai-codex","model":"gpt-5.6-luna","usage":{"input":100000,"output":0,"cost":{"total":9.99}}}}"#,
            r#"{"type":"message","timestamp":"2026-07-29T12:02:00Z","message":{"role":"assistant","provider":"openrouter","model":"gpt-5.6-luna","usage":{"input":100000,"output":0,"cost":{"total":9.99}}}}"#,
            r#"{"type":"message","timestamp":"2026-07-29T12:03:00Z","message":{"role":"assistant","provider":"boundless","model":"gpt-5.6-luna","usage":{"input":100000,"output":0,"cost":{"total":9.99}}}}"#,
            r#"{"type":"message","timestamp":"2026-07-29T12:04:00Z","message":{"role":"assistant","model":"gpt-5.6-luna","usage":{"input":100000,"output":0,"cost":{"total":9.99}}}}"#,
            r#"{"type":"message","timestamp":"2026-07-31T12:00:00Z","message":{"role":"assistant","provider":"openai-codex","model":"gpt-5.6-luna","usage":{"input":100000,"output":0,"cost":{"total":9.99}}}}"#,
            r#"{"type":"message","timestamp":"2026-10-06T12:00:00Z","message":{"role":"assistant","provider":"anthropic","model":"claude-sonnet-5-5","usage":{"input":0,"output":0,"cacheRead":100000,"cost":{"total":9.99}}}}"#,
            r#"{"type":"message","timestamp":"2026-10-06T12:01:00Z","message":{"role":"assistant","provider":"openrouter","model":"claude-sonnet-5-5","usage":{"input":0,"output":0,"cacheRead":100000,"cost":{"total":9.99}}}}"#,
        ]
        .join("\n"),
    });
    let entries = read_session_file(
        &fixture.path("sessions/project-a/agent_session-a.jsonl"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Calculate,
        PriceTable::Calculate(&pricing),
    )
    .unwrap();

    assert_eq!(entries.len(), 8);
    assert!(
        (entries[0].cost - 0.1).abs() < 1e-12,
        "openai direct before cutoff: {}",
        entries[0].cost
    );
    assert!(
        (entries[1].cost - 0.1).abs() < 1e-12,
        "openai-codex direct before cutoff: {}",
        entries[1].cost
    );
    assert!(
        (entries[2].cost - 0.02).abs() < 1e-12,
        "openrouter foreign stays flat: {}",
        entries[2].cost
    );
    assert!(
        (entries[3].cost - 0.02).abs() < 1e-12,
        "boundless foreign stays flat: {}",
        entries[3].cost
    );
    assert!(
        (entries[4].cost - 0.1).abs() < 1e-12,
        "missing provider keeps inferred schedule: {}",
        entries[4].cost
    );
    assert!(
        (entries[5].cost - 0.02).abs() < 1e-12,
        "openai-codex direct after cutoff: {}",
        entries[5].cost
    );
    assert!(
        (entries[6].cost - 0.02).abs() < 1e-12,
        "anthropic direct cacheRead before cutoff: {}",
        entries[6].cost
    );
    assert!(
        (entries[7].cost - 0.01).abs() < 1e-12,
        "openrouter foreign cacheRead stays flat: {}",
        entries[7].cost
    );
}

#[test]
fn top_level_provider_on_usage_and_model_usage_entries_controls_routing() {
    ccusage_test_support::install_pricing_snapshots();
    let pricing = ccusage_core::PricingMap::load_embedded();
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": [
            r#"{"type":"usage","timestamp":"2026-07-29T12:00:00Z","provider":"openrouter","model":"gpt-5.6-luna","usage":{"input":100000,"output":0}}"#,
            r#"{"type":"usage","timestamp":"2026-07-29T12:01:00Z","provider":"openai-codex","model":"gpt-5.6-luna","usage":{"input":100000,"output":0}}"#,
            r#"{"type":"model_usage","timestamp":"2026-07-29T12:02:00Z","provider":"openrouter","model":"gpt-5.6-luna","usage":{"input":100000,"output":0}}"#,
            r#"{"type":"model_usage","timestamp":"2026-07-29T12:03:00Z","provider":"openai","model":"gpt-5.6-luna","usage":{"input":100000,"output":0}}"#,
        ]
        .join("\n"),
    });
    let entries = read_session_file(
        &fixture.path("sessions/project-a/agent_session-a.jsonl"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Calculate,
        PriceTable::Calculate(&pricing),
    )
    .unwrap();

    assert_eq!(entries.len(), 4);
    assert!(
        (entries[0].cost - 0.02).abs() < 1e-12,
        "usage openrouter: {}",
        entries[0].cost
    );
    assert!(
        (entries[1].cost - 0.1).abs() < 1e-12,
        "usage openai-codex: {}",
        entries[1].cost
    );
    assert!(
        (entries[2].cost - 0.02).abs() < 1e-12,
        "model_usage openrouter: {}",
        entries[2].cost
    );
    assert!(
        (entries[3].cost - 0.1).abs() < 1e-12,
        "model_usage openai: {}",
        entries[3].cost
    );
}

#[test]
fn host_qualified_provider_candidate_matches_host_listing_without_double_prefixing() {
    ccusage_test_support::install_pricing_snapshots();
    let mut pricing = ccusage_core::PricingMap::default();
    pricing.load_json(
        r#"{
            "gemini-3-flash-preview": {
                "litellm_provider": "gemini",
                "input_cost_per_token": 0.000001,
                "output_cost_per_token": 0.000002
            },
            "vertex_ai/gemini-3-flash-preview": {
                "litellm_provider": "vertex_ai-language-models",
                "input_cost_per_token": 0.000005,
                "output_cost_per_token": 0.000010
            },
            "deepseek/deepseek-v4-pro": {
                "litellm_provider": "deepseek",
                "input_cost_per_token": 0.000001,
                "output_cost_per_token": 0.000002
            },
            "openrouter/deepseek/deepseek-v4-pro": {
                "litellm_provider": "openrouter",
                "input_cost_per_token": 0.000004,
                "output_cost_per_token": 0.000008
            },
            "claude-sonnet-5-5": {
                "litellm_provider": "anthropic",
                "input_cost_per_token": 0.000002,
                "output_cost_per_token": 0.000010
            },
            "bedrock/anthropic.claude-sonnet-5-5": {
                "litellm_provider": "bedrock",
                "input_cost_per_token": 0.000006,
                "output_cost_per_token": 0.000015
            }
        }"#,
    );
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": [
            r#"{"type":"message","timestamp":"2026-12-01T00:00:00Z","message":{"role":"assistant","provider":"google-vertex","model":"gemini-3-flash-preview","usage":{"input":1000000,"output":0}}}"#,
            r#"{"type":"message","timestamp":"2026-12-01T00:01:00Z","message":{"role":"assistant","provider":"google-vertex","model":"vertex_ai/gemini-3-flash-preview","usage":{"input":1000000,"output":0}}}"#,
            r#"{"type":"message","timestamp":"2026-12-01T00:02:00Z","message":{"role":"assistant","provider":"google-vertex","model":"google-vertex/gemini-3-flash-preview","usage":{"input":1000000,"output":0}}}"#,
            r#"{"type":"message","timestamp":"2026-12-01T00:03:00Z","message":{"role":"assistant","provider":"amazon-bedrock","model":"amazon-bedrock/anthropic.claude-sonnet-5-5","usage":{"input":1000000,"output":0}}}"#,
            r#"{"type":"message","timestamp":"2026-12-01T00:04:00Z","message":{"role":"assistant","provider":"openrouter","model":"deepseek/deepseek-v4-pro","usage":{"input":1000000,"output":0}}}"#,
            r#"{"type":"message","timestamp":"2026-12-01T00:05:00Z","message":{"role":"assistant","provider":"openrouter","model":"openrouter/deepseek/deepseek-v4-pro","usage":{"input":1000000,"output":0}}}"#,
        ]
        .join("\n"),
    });
    let entries = read_session_file(
        &fixture.path("sessions/project-a/agent_session-a.jsonl"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Calculate,
        PriceTable::Calculate(&pricing),
    )
    .unwrap();

    assert_eq!(entries.len(), 6);
    assert!(
        (entries[0].cost - 5.0).abs() < 1e-12,
        "google-vertex -> vertex_ai: {}",
        entries[0].cost
    );
    assert!(
        (entries[1].cost - 5.0).abs() < 1e-12,
        "already vertex_ai prefixed: {}",
        entries[1].cost
    );
    assert!(
        (entries[2].cost - 5.0).abs() < 1e-12,
        "already google-vertex alias prefixed: {}",
        entries[2].cost
    );
    assert!(
        (entries[3].cost - 6.0).abs() < 1e-12,
        "already amazon-bedrock alias prefixed: {}",
        entries[3].cost
    );
    assert!(
        (entries[4].cost - 4.0).abs() < 1e-12,
        "openrouter + owner/model: {}",
        entries[4].cost
    );
    assert!(
        (entries[5].cost - 4.0).abs() < 1e-12,
        "already openrouter prefixed: {}",
        entries[5].cost
    );
}

#[test]
fn auto_mode_keeps_recorded_cost_but_routes_missing_cost_and_honors_overrides_with_provider() {
    ccusage_test_support::install_pricing_snapshots();
    let embedded = ccusage_core::PricingMap::load_embedded();
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": [
            r#"{"type":"message","timestamp":"2026-07-29T12:00:00Z","message":{"role":"assistant","provider":"openrouter","model":"gpt-5.6-luna","usage":{"input":100000,"output":0,"cost":{"total":0.42}}}}"#,
            r#"{"type":"message","timestamp":"2026-07-29T12:01:00Z","message":{"role":"assistant","provider":"openrouter","model":"gpt-5.6-luna","usage":{"input":100000,"output":0}}}"#,
            r#"{"type":"message","timestamp":"2026-07-29T12:02:00Z","message":{"role":"assistant","provider":"unknown","model":"gpt-5.6-luna","usage":{"input":100000,"output":0}}}"#,
        ]
        .join("\n"),
    });
    let entries = read_session_file(
        &fixture.path("sessions/project-a/agent_session-a.jsonl"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Auto,
        PriceTable::Auto(&embedded),
    )
    .unwrap();

    assert_eq!(entries.len(), 3);
    assert!(
        (entries[0].cost - 0.42).abs() < 1e-12,
        "recorded cost wins in auto: {}",
        entries[0].cost
    );
    assert_eq!(entries[0].stored_cost, Some(0.42));
    assert!(
        (entries[1].cost - 0.02).abs() < 1e-12,
        "missing cost routes foreign in auto: {}",
        entries[1].cost
    );
    assert_eq!(entries[1].stored_cost, None);
    assert!(
        (entries[2].cost - 0.1).abs() < 1e-12,
        "unknown provider keeps inferred route: {}",
        entries[2].cost
    );

    let overridden = pricing_with_override("gpt-5.6-luna");
    let override_entries = read_session_file(
        &fixture.path("sessions/project-a/agent_session-a.jsonl"),
        &jiff::tz::TimeZone::UTC,
        CostMode::Auto,
        PriceTable::Auto(&overridden),
    )
    .unwrap();
    assert!(
        (override_entries[0].cost - 100.0).abs() < 1e-9,
        "user override wins over recorded cost and foreign route: {}",
        override_entries[0].cost
    );
    assert_eq!(override_entries[0].stored_cost, None);
}

#[test]
fn provider_qualified_override_applies_across_modes_and_preserves_display_and_raw_precedence() {
    ccusage_test_support::install_pricing_snapshots();
    let fixture = fs_fixture!({
        "sessions/project-a/agent_session-a.jsonl": [
            r#"{"type":"message","timestamp":"2026-07-29T12:00:00Z","message":{"role":"assistant","provider":"openrouter","model":"custom-model","usage":{"input":1000,"output":2000,"cost":{"total":0}}}}"#,
            r#"{"type":"message","timestamp":"2026-07-29T12:01:00Z","message":{"role":"assistant","provider":"openrouter","model":"custom-model","usage":{"input":1000,"output":2000,"cost":{"total":0.42}}}}"#,
        ]
        .join("\n"),
    });
    let file = fixture.path("sessions/project-a/agent_session-a.jsonl");
    let qualified_only = pricing_with_override("openrouter/custom-model");

    let auto = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Auto,
        PriceTable::Auto(&qualified_only),
    )
    .unwrap();
    assert_eq!(auto.len(), 2);
    assert!((auto[0].cost - 5.0).abs() < 1e-12);
    assert_eq!(auto[0].recorded_cost, Some(0.0));
    assert_eq!(auto[0].stored_cost, None);
    assert!((auto[1].cost - 5.0).abs() < 1e-12);
    assert_eq!(auto[1].recorded_cost, Some(0.42));
    assert_eq!(auto[1].stored_cost, None);

    let calculate = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Calculate,
        PriceTable::Calculate(&qualified_only),
    )
    .unwrap();
    assert!((calculate[0].cost - 5.0).abs() < 1e-12);
    assert_eq!(calculate[0].stored_cost, None);
    assert!((calculate[1].cost - 5.0).abs() < 1e-12);
    assert_eq!(calculate[1].stored_cost, None);

    let display = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Display,
        PriceTable::Display,
    )
    .unwrap();
    assert!((display[0].cost - 0.0).abs() < 1e-12);
    assert_eq!(display[0].stored_cost, None);
    assert!((display[1].cost - 0.42).abs() < 1e-12);
    assert_eq!(display[1].stored_cost, None);

    let provider_key = "openrouter/custom-model".to_string();
    let raw_key = "custom-model".to_string();
    let display_key = "[pi] custom-model".to_string();
    let provider_rate = crate::cli::PricingOverride {
        input_cost_per_token: Some(0.001),
        output_cost_per_token: Some(0.002),
        ..Default::default()
    };
    let raw_rate = crate::cli::PricingOverride {
        input_cost_per_token: Some(0.01),
        output_cost_per_token: Some(0.02),
        ..Default::default()
    };
    let display_rate = crate::cli::PricingOverride {
        input_cost_per_token: Some(0.1),
        output_cost_per_token: Some(0.2),
        ..Default::default()
    };
    let raw_beats_provider = ccusage_core::PricingMap::load_with_overrides(
        true,
        false,
        [(&provider_key, &provider_rate), (&raw_key, &raw_rate)],
    );
    let raw_entries = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Auto,
        PriceTable::Auto(&raw_beats_provider),
    )
    .unwrap();
    assert!((raw_entries[0].cost - 50.0).abs() < 1e-12);
    assert_eq!(raw_entries[0].stored_cost, None);

    let display_beats_all = ccusage_core::PricingMap::load_with_overrides(
        true,
        false,
        [
            (&provider_key, &provider_rate),
            (&raw_key, &raw_rate),
            (&display_key, &display_rate),
        ],
    );
    let display_entries = read_session_file(
        &file,
        &jiff::tz::TimeZone::UTC,
        CostMode::Auto,
        PriceTable::Auto(&display_beats_all),
    )
    .unwrap();
    assert!((display_entries[0].cost - 500.0).abs() < 1e-12);
    assert_eq!(display_entries[0].stored_cost, None);
}
