use super::*;
use crate::CodexServiceTier;
use serde_json::json;

#[test]
fn report_totals_list_unpriced_codex_models_only_when_present() {
    ccusage_test_support::install_pricing_snapshots();
    let mut group = CodexGroup {
        input_tokens: 100,
        output_tokens: 5,
        total_tokens: 105,
        ..CodexGroup::default()
    };
    group.models.insert(
        "gpt-unknown-preview".to_string(),
        CodexModelUsage {
            total_tokens: 105,
            ..CodexModelUsage::from_buckets(
                crate::CodexUsageBucket {
                    input_tokens: 100,
                    output_tokens: 5,
                    ..Default::default()
                },
                Default::default(),
            )
        },
    );
    let groups = BTreeMap::from([("2026-08-20".to_string(), group)]);

    let report = report_from_groups(
        &groups,
        AgentReportKind::Daily,
        Some(&PricingMap::default()),
        CodexSpeedPolicy::Forced(CodexServiceTier::Standard),
        CostMode::Calculate,
        None,
    );
    assert_eq!(
        report["totals"]["unpricedModels"],
        json!(["gpt-unknown-preview"])
    );
    assert_eq!(
        report["daily"][0]["models"]["gpt-unknown-preview"]["missingPricing"],
        true
    );

    let mut pricing = PricingMap::default();
    pricing.load_json(
        r#"{ "gpt-free": { "litellm_provider": "openai", "input_cost_per_token": 0, "output_cost_per_token": 0 } }"#,
    );
    let mut free_group = CodexGroup {
        input_tokens: 100,
        output_tokens: 5,
        total_tokens: 105,
        ..CodexGroup::default()
    };
    free_group.models.insert(
        "gpt-free".to_string(),
        CodexModelUsage {
            total_tokens: 105,
            ..CodexModelUsage::from_buckets(
                crate::CodexUsageBucket {
                    input_tokens: 100,
                    output_tokens: 5,
                    ..Default::default()
                },
                Default::default(),
            )
        },
    );
    let free = BTreeMap::from([("2026-08-20".to_string(), free_group)]);
    let report = report_from_groups(
        &free,
        AgentReportKind::Daily,
        Some(&pricing),
        CodexSpeedPolicy::Forced(CodexServiceTier::Fast),
        CostMode::Calculate,
        None,
    );
    assert_eq!(report["totals"]["costUSD"], 0.0);
    assert!(
        report["totals"].get("unpricedModels").is_none(),
        "a zero-rate price is a price"
    );
    assert!(
        report["daily"][0]["models"]["gpt-free"]
            .get("missingPricing")
            .is_none()
    );

    let mut pricing = PricingMap::default();
    pricing.load_json(
        r#"{ "gpt-priced": { "input_cost_per_token": 0.000002, "output_cost_per_token": 0.000008 } }"#,
    );
    let mut priced_group = CodexGroup {
        input_tokens: 100,
        output_tokens: 5,
        total_tokens: 105,
        ..CodexGroup::default()
    };
    priced_group.models.insert(
        "gpt-priced".to_string(),
        CodexModelUsage {
            total_tokens: 105,
            ..CodexModelUsage::from_buckets(
                crate::CodexUsageBucket {
                    input_tokens: 100,
                    output_tokens: 5,
                    ..Default::default()
                },
                Default::default(),
            )
        },
    );
    let priced = BTreeMap::from([("2026-08-20".to_string(), priced_group)]);
    let report = report_from_groups(
        &priced,
        AgentReportKind::Daily,
        Some(&pricing),
        CodexSpeedPolicy::Forced(CodexServiceTier::Standard),
        CostMode::Calculate,
        None,
    );
    assert!(report["totals"]["costUSD"].as_f64().unwrap() > 0.0);
    assert!(report["totals"].get("unpricedModels").is_none());
}

#[test]
fn display_mode_ignores_even_supplied_pricing_and_omits_price_metadata() {
    ccusage_test_support::install_pricing_snapshots();
    let mut group = CodexGroup::default();
    group.models.insert(
        "gpt-unknown-preview".to_string(),
        CodexModelUsage {
            total_tokens: 100,
            ..CodexModelUsage::from_buckets(
                crate::CodexUsageBucket {
                    input_tokens: 100,
                    ..Default::default()
                },
                Default::default(),
            )
        },
    );
    let groups = BTreeMap::from([("2026-08-20".to_string(), group)]);
    let mut pricing = PricingMap::default();
    pricing.load_json(
        r#"{"gpt-unknown-preview":{"input_cost_per_token":1,"output_cost_per_token":2}}"#,
    );

    let report = report_from_groups(
        &groups,
        AgentReportKind::Daily,
        Some(&pricing),
        CodexSpeedPolicy::Forced(CodexServiceTier::Standard),
        CostMode::Display,
        None,
    );

    assert!(report["totals"].get("unpricedModels").is_none());
    assert_eq!(report["totals"]["costUSD"], 0.0);
    assert_eq!(report["daily"][0]["costUSD"], 0.0);
    assert!(
        report["daily"][0]["models"]["gpt-unknown-preview"]
            .get("missingPricing")
            .is_none()
    );
}

#[test]
fn non_cached_input_tokens_excludes_cache_reads_and_creation() {
    assert_eq!(non_cached_input_tokens(100, 60, 30), 10);
    assert_eq!(non_cached_input_tokens(100, 90, 20), 0);
    assert_eq!(non_cached_input_tokens(u64::MAX, u64::MAX, 1), 0);
    assert_eq!(non_cached_input_tokens(u64::MAX, u64::MAX - 2, 1), 1);
}

#[test]
fn focused_report_marks_a_free_vendor_model_billed_through_a_paid_host_as_estimated() {
    ccusage_test_support::install_pricing_snapshots();
    let pricing = PricingMap::load_embedded();
    let usage = || CodexModelUsage {
        total_tokens: 105,
        ..CodexModelUsage::from_buckets(
            crate::CodexUsageBucket {
                input_tokens: 100,
                output_tokens: 5,
                ..Default::default()
            },
            Default::default(),
        )
    };
    let mut group = CodexGroup {
        input_tokens: 200,
        output_tokens: 10,
        total_tokens: 210,
        ..CodexGroup::default()
    };
    group
        .models
        .insert("kyma/glm-4.7-flash".to_string(), usage());
    group.models.insert("gpt-5.5".to_string(), usage());
    let groups = BTreeMap::from([("2026-08-20".to_string(), group)]);

    let report = report_from_groups(
        &groups,
        AgentReportKind::Daily,
        Some(&pricing),
        CodexSpeedPolicy::Forced(CodexServiceTier::Standard),
        CostMode::Calculate,
        None,
    );
    let models = &report["daily"][0]["models"];
    assert_eq!(models["kyma/glm-4.7-flash"]["estimatedPricing"], true);
    assert!(models["gpt-5.5"].get("estimatedPricing").is_none());
    assert_eq!(
        report["totals"]["estimatedModels"],
        json!(["kyma/glm-4.7-flash"])
    );

    let display = report_from_groups(
        &groups,
        AgentReportKind::Daily,
        Some(&pricing),
        CodexSpeedPolicy::Forced(CodexServiceTier::Standard),
        CostMode::Display,
        None,
    );
    assert!(display["totals"].get("estimatedModels").is_none());
    assert!(
        display["daily"][0]["models"]["kyma/glm-4.7-flash"]
            .get("estimatedPricing")
            .is_none()
    );
}

#[test]
fn report_rows_follow_the_report_order() {
    ccusage_test_support::install_pricing_snapshots();
    let mut pricing = PricingMap::default();
    pricing.load_json(
        r#"{ "gpt-priced": { "input_cost_per_token": 0.001, "output_cost_per_token": 0 } }"#,
    );
    let group = |input_tokens: u64| {
        let mut group = CodexGroup {
            input_tokens,
            total_tokens: input_tokens,
            ..CodexGroup::default()
        };
        group.models.insert(
            "gpt-priced".to_string(),
            CodexModelUsage {
                total_tokens: input_tokens,
                ..CodexModelUsage::from_buckets(
                    crate::CodexUsageBucket {
                        input_tokens,
                        ..Default::default()
                    },
                    Default::default(),
                )
            },
        );
        group
    };
    let groups = BTreeMap::from([
        ("a".to_string(), group(10)),
        ("b".to_string(), group(30)),
        ("c".to_string(), group(20)),
    ]);
    let labels = |kind, order| {
        let report = report_from_groups(
            &groups,
            kind,
            Some(&pricing),
            CodexSpeedPolicy::Forced(CodexServiceTier::Standard),
            CostMode::Calculate,
            order,
        );
        let key = match kind {
            AgentReportKind::Session => "sessionId",
            AgentReportKind::Daily => "date",
            AgentReportKind::Weekly => "week",
            AgentReportKind::Monthly => "month",
        };
        report[rows_key(kind)]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row[key].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };

    assert_eq!(labels(AgentReportKind::Session, None), ["b", "c", "a"]);
    assert_eq!(
        labels(AgentReportKind::Session, Some(SortOrder::Asc)),
        ["a", "c", "b"]
    );
    assert_eq!(labels(AgentReportKind::Daily, None), ["a", "b", "c"]);
    assert_eq!(
        labels(AgentReportKind::Daily, Some(SortOrder::Desc)),
        ["c", "b", "a"]
    );
}
