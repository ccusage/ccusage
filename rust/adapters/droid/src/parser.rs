use ccusage_core::{
    Diagnostics,
    cost::{PriceTable, UsageGranularity, price_resolved_entry},
    pricing::{MatchKind, PricingHandle, PricingMap},
};
use std::{collections::VecDeque, ops::ControlFlow, path::Path};

use ccusage_adapter_common::{
    billing::{billing_route, host_provider},
    jsonl::{self, ReadPolicy},
    units::{DocumentReader, UnitError},
};
use serde_json::Value;

use crate::{Result, TokenUsageRaw, json_value_u64, parse_ts_timestamp};
use ccusage_core::AdditionalTokens;

#[derive(Clone)]
pub(super) struct DroidEntry {
    pub(super) timestamp: crate::TimestampMs,

    pricing_timestamp: Option<crate::TimestampMs>,
    pub(super) session_id: String,
    pub(super) model: String,
    logged_model: Option<String>,
    provider: String,
    provider_locked: bool,
    pub(super) usage: TokenUsageRaw,
    pub(super) additional: AdditionalTokens,
}

#[derive(Default)]
struct DroidTokenUsage {
    usage: TokenUsageRaw,
    additional: AdditionalTokens,
}

pub(super) fn load_settings_file(
    path: &Path,
    diagnostics: &Diagnostics,
) -> std::result::Result<Option<DroidEntry>, UnitError> {
    let value = DocumentReader::counting(diagnostics).read_json::<Value>(path)?;
    let Some(settings) = value.as_object() else {
        return Ok(None);
    };
    let Some(usage) = parse_token_usage(settings.get("tokenUsage"))? else {
        return Ok(None);
    };
    let provider = normalize_droid_provider(string_field(settings, "providerLock").as_deref());
    let provider_locked = provider != "unknown";
    let logged_model = match settings
        .get("model")
        .and_then(Value::as_str)
        .filter(|model| !model.trim().is_empty())
    {
        Some(model) => Some(model.to_string()),
        None => extract_model_from_sidecar_jsonl(path, diagnostics)?,
    };
    let model = logged_model
        .as_deref()
        .map(normalize_droid_model_name)
        .filter(|model| !model.is_empty())
        .unwrap_or_else(|| default_model_from_provider(&provider).to_string());
    let logged_model = logged_model.filter(|logged| logged != &model);
    let provider = if provider == "unknown" {
        infer_droid_provider_from_model(&model).to_string()
    } else {
        provider
    };
    let (timestamp, pricing_timestamp) = settings_timestamp(settings, path).ok_or_else(|| {
        UnitError::new(
            ccusage_core::SkipKind::InvalidTimestamp,
            "Droid settings have no valid timestamp or file modification time",
        )
    })?;
    let session_id = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(".settings.json"))
        .unwrap_or("unknown")
        .to_string();
    Ok(Some(DroidEntry {
        timestamp,

        pricing_timestamp,
        session_id,
        model,
        logged_model,
        provider,
        provider_locked,
        usage: usage.usage,
        additional: usage.additional,
    }))
}

fn parse_token_usage(
    value: Option<&Value>,
) -> std::result::Result<Option<DroidTokenUsage>, UnitError> {
    let Some(usage) = value.and_then(Value::as_object) else {
        return Ok(None);
    };
    let raw_usage = TokenUsageRaw {
        input_tokens: json_value_u64(usage.get("inputTokens")),
        output_tokens: json_value_u64(usage.get("outputTokens")),
        cache_creation_input_tokens: json_value_u64(usage.get("cacheCreationTokens")),
        cache_read_input_tokens: json_value_u64(usage.get("cacheReadTokens")),
        speed: None,
        cache_creation: None,
    };
    let thinking_tokens = json_value_u64(usage.get("thinkingTokens"));
    let total_tokens = json_value_u64(usage.get("totalTokens"));
    let additional = AdditionalTokens::from_total(raw_usage, thinking_tokens, total_tokens);
    let Some(counted_tokens) =
        ccusage_core::checked_total_usage_tokens(raw_usage, additional.total())
    else {
        return Err(UnitError::new(
            ccusage_core::SkipKind::InvalidData,
            "Droid token counts exceed the u64 range",
        ));
    };
    Ok((counted_tokens > 0).then_some(DroidTokenUsage {
        usage: raw_usage,
        additional,
    }))
}

fn settings_timestamp(
    settings: &serde_json::Map<String, Value>,
    path: &Path,
) -> Option<(crate::TimestampMs, Option<crate::TimestampMs>)> {
    if let Some(timestamp_text) = string_field(settings, "providerLockTimestamp")
        && let Some(timestamp) = parse_ts_timestamp(&timestamp_text)
    {
        return Some((timestamp, Some(timestamp)));
    }
    let timestamp = ccusage_adapter_common::timestamps::file_mtime(path)?;
    Some((timestamp, None))
}

const MAX_CACHED_PRICES: usize = 32;

struct CachedPrice {
    model: String,
    logged_model: Option<String>,
    provider: String,
    provider_locked: bool,
    handle: Option<PricingHandle>,
}

pub(super) struct DroidPrices<'a> {
    table: PriceTable<'a>,
    handles: VecDeque<CachedPrice>,
}

impl<'a> DroidPrices<'a> {
    pub(super) fn new(table: PriceTable<'a>) -> Self {
        Self {
            table,
            handles: VecDeque::new(),
        }
    }

    pub(super) fn price(&mut self, entry: &DroidEntry) -> (f64, Option<String>, bool) {
        let Some(map) = self.table.as_map() else {
            return (0.0, None, false);
        };
        let handle = if let Some(cached) = self.handles.iter().rev().find(|cached| {
            cached.model == entry.model
                && cached.logged_model == entry.logged_model
                && cached.provider == entry.provider
                && cached.provider_locked == entry.provider_locked
        }) {
            cached.handle
        } else {
            let handle = resolve_droid(entry, map);
            if self.handles.len() == MAX_CACHED_PRICES {
                self.handles.pop_front();
            }
            self.handles.push_back(CachedPrice {
                model: entry.model.clone(),
                logged_model: entry.logged_model.clone(),
                provider: entry.provider.clone(),
                provider_locked: entry.provider_locked,
                handle,
            });
            handle
        };
        let usage = TokenUsageRaw {
            output_tokens: entry
                .usage
                .output_tokens
                .saturating_add(entry.additional.reasoning),
            ..entry.usage
        };
        let (cost, missing) = price_resolved_entry(
            &entry.model,
            usage,
            entry.pricing_timestamp,
            UsageGranularity::Aggregate,
            handle.as_ref(),
        );
        (
            cost,
            missing,
            handle.is_some_and(|handle| handle.is_estimate()),
        )
    }
}

fn resolve_droid(entry: &DroidEntry, map: &PricingMap) -> Option<PricingHandle> {
    let (direct, reseller) = provider_prefixes(&entry.provider);
    let logged = entry.logged_model.as_deref().unwrap_or(&entry.model);
    let locked: Vec<_> = direct
        .iter()
        .filter(|_| entry.provider_locked)
        .map(|prefix| format!("{prefix}{logged}"))
        .collect();
    let direct: Vec<_> = direct
        .into_iter()
        .map(|prefix| format!("{prefix}{}", entry.model))
        .collect();
    let reseller = reseller.map(|prefix| format!("{prefix}{}", entry.model));
    let candidates: Vec<_> = locked
        .iter()
        .map(|name| (name.as_str(), MatchKind::StrictExact))
        .chain(
            entry
                .logged_model
                .as_deref()
                .map(|name| (name, MatchKind::Exact)),
        )
        .chain(
            direct
                .iter()
                .filter(|_| entry.provider_locked && entry.logged_model.is_some())
                .map(|name| (name.as_str(), MatchKind::StrictExact)),
        )
        .chain(std::iter::once((entry.model.as_str(), MatchKind::Fuzzy)))
        .chain(
            direct
                .iter()
                .chain(&reseller)
                .map(|name| (name.as_str(), MatchKind::Fuzzy)),
        )
        .collect();
    let recorded_provider = entry.provider_locked.then_some(entry.provider.as_str());
    let reported = Some(entry.model.as_str());
    match billing_route(recorded_provider) {
        Some(route) => map.resolve_handle_on_route(reported, &candidates, route),
        None => map.resolve_handle(reported, &candidates),
    }
    .map(|(_, handle)| handle)
}

fn provider_prefixes(provider: &str) -> (Vec<String>, Option<String>) {
    let (direct, reseller): (&[&str], &str) = match provider {
        "anthropic" => (&["anthropic/"], "openrouter/anthropic/"),
        "openai" => (&["openai/"], "openrouter/openai/"),
        "google" => (&["google/", "vertex_ai/"], "openrouter/google/"),
        "vertex_ai" => (&["vertex_ai/"], "openrouter/google/"),
        "xai" => (&["xai/"], "openrouter/x-ai/"),
        "unknown" => return (Vec::new(), None),
        provider => {
            return (
                vec![format!("{provider}/")],
                Some(format!("openrouter/{provider}/")),
            );
        }
    };
    (
        direct.iter().map(|prefix| (*prefix).to_owned()).collect(),
        Some(reseller.to_owned()),
    )
}

fn string_field(record: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    let value = record.get(key)?.as_str()?.trim();
    (!value.is_empty()).then(|| value.to_string())
}

pub(crate) fn normalize_droid_model_name(model: &str) -> String {
    let raw = model.trim_prefix("custom:");
    let mut without_brackets = String::new();
    let mut bracket_depth = 0_u32;
    for ch in raw.chars() {
        match ch {
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            _ if bracket_depth == 0 => without_brackets.push(ch),
            _ => {}
        }
    }
    let lower = without_brackets
        .trim()
        .trim_end_matches('-')
        .to_ascii_lowercase();
    let mut normalized = String::new();
    let mut previous_dash = false;
    for ch in lower.chars() {
        let next = if ch == '.' || ch.is_whitespace() || ch == '-' {
            '-'
        } else {
            ch
        };
        if next == '-' {
            if !previous_dash {
                normalized.push('-');
                previous_dash = true;
            }
        } else {
            normalized.push(next);
            previous_dash = false;
        }
    }
    normalized.trim_matches('-').to_string()
}

fn normalize_droid_provider(value: Option<&str>) -> String {
    let Some(value) = value else {
        return "unknown".to_string();
    };
    if let Some(host) = host_provider(value) {
        return host.to_string();
    }
    let normalized = value.trim().to_ascii_lowercase().replace('-', "_");
    match normalized.as_str() {
        "" => "unknown".to_string(),
        "claude" | "anthropic" => "anthropic".to_string(),
        "openai" => "openai".to_string(),
        "google" | "google_ai" | "gemini" => "google".to_string(),
        "xai" | "x_ai" | "grok" => "xai".to_string(),
        value => value.to_string(),
    }
}

fn infer_droid_provider_from_model(model: &str) -> &'static str {
    if model.contains("claude")
        || model.contains("opus")
        || model.contains("sonnet")
        || model.contains("haiku")
    {
        "anthropic"
    } else if model.starts_with("gpt-")
        || model.contains("-gpt-")
        || model.contains("chatgpt")
        || model.starts_with('o') && model.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
    {
        "openai"
    } else if model.contains("gemini") {
        "google"
    } else if model.contains("grok") {
        "xai"
    } else {
        "unknown"
    }
}

fn default_model_from_provider(provider: &str) -> &'static str {
    match provider {
        "anthropic" => "claude-unknown",
        "openai" => "gpt-unknown",
        "google" | "vertex_ai" => "gemini-unknown",
        "xai" => "grok-unknown",
        "unknown" => "unknown",
        _ => "unknown",
    }
}

fn extract_model_from_sidecar_jsonl(
    settings_path: &Path,
    diagnostics: &Diagnostics,
) -> Result<Option<String>> {
    let Some(file_name) = settings_path.file_name().and_then(|name| name.to_str()) else {
        return Ok(None);
    };
    let Some(prefix) = file_name.strip_suffix(".settings.json") else {
        return Ok(None);
    };
    let sidecar = settings_path.with_file_name(format!("{prefix}.jsonl"));
    let mut model = None;
    let result = jsonl::read(
        &sidecar,
        Some(diagnostics),
        ReadPolicy::PLAIN,
        |line, _, _| {
            let Ok(text) = std::str::from_utf8(line.bytes()) else {
                return ControlFlow::Break(());
            };
            if line.index < 500 && model.is_none() {
                model = extract_droid_model_from_line(
                    text.strip_suffix('\r')
                        .filter(|_| !line.unterminated())
                        .unwrap_or(text),
                );
            }
            ControlFlow::Continue(())
        },
    );
    if !matches!(result, Ok(None)) {
        return Ok(None);
    }
    Ok(model)
}

fn extract_droid_model_from_line(line: &str) -> Option<String> {
    let tail = line.split_once("Model:")?.1;
    let raw = tail
        .split(['"', '\\', '['])
        .next()
        .unwrap_or_default()
        .trim();
    if raw.is_empty() {
        return None;
    }
    Some(raw.to_string())
}

#[cfg(test)]
mod tests {
    fn pricing_entry(model: &str) -> DroidEntry {
        DroidEntry {
            timestamp: crate::TimestampMs::from_millis(0),
            pricing_timestamp: None,
            session_id: "session".into(),
            model: model.into(),
            logged_model: None,
            provider: "unknown".into(),
            provider_locked: false,
            usage: TokenUsageRaw::default(),
            additional: AdditionalTokens::default(),
        }
    }

    #[test]
    fn reused_prices_keep_the_provider_and_the_original_model() {
        ccusage_test_support::install_pricing_snapshots();
        let mut pricing = ccusage_core::PricingMap::default();
        pricing.load_json(
            r#"{
                "sample":{"input_cost_per_token":1,"output_cost_per_token":1},
                "x/sample":{"input_cost_per_token":2,"output_cost_per_token":1},
                "y/sample":{"input_cost_per_token":3,"output_cost_per_token":1},
                "x/revision":{"input_cost_per_token":4,"output_cost_per_token":1}
            }"#,
        );
        let mut prices = DroidPrices::new(PriceTable::Calculate(&pricing));
        for (provider, locked, logged, expected) in [
            ("x", true, None, 2.0),
            ("x", false, None, 1.0),
            ("y", true, None, 3.0),
            ("x", true, Some("revision"), 4.0),
            ("x", true, None, 2.0),
        ] {
            let entry = DroidEntry {
                logged_model: logged.map(str::to_owned),
                provider: provider.into(),
                provider_locked: locked,
                usage: TokenUsageRaw {
                    input_tokens: 1,
                    ..Default::default()
                },
                ..pricing_entry("sample")
            };
            assert_eq!(prices.price(&entry), (expected, None, false));
        }
        assert_eq!(prices.handles.len(), 4);
    }

    #[test]
    fn zero_rates_stop_candidate_fallback() {
        ccusage_test_support::install_pricing_snapshots();
        let entry = DroidEntry {
            timestamp: crate::parse_ts_timestamp("2026-05-19T00:00:00Z").unwrap(),

            pricing_timestamp: None,
            session_id: "s".into(),
            model: "sample".into(),
            logged_model: None,
            provider: "vendor".into(),
            provider_locked: false,
            usage: TokenUsageRaw {
                input_tokens: 100,
                ..TokenUsageRaw::default()
            },
            additional: AdditionalTokens::default(),
        };
        let mut pricing = ccusage_core::PricingMap::default();
        pricing.load_json(r#"{"sample":{"litellm_provider": "openai", "input_cost_per_token":0,"output_cost_per_token":0},"vendor/sample":{"input_cost_per_token":1,"output_cost_per_token":1}}"#);
        assert_eq!(
            DroidPrices::new(PriceTable::Calculate(&pricing)).price(&entry),
            (0.0, None, false)
        );
    }

    use super::*;

    #[test]
    fn diagnoses_settings_without_a_usable_timestamp_or_file_mtime() {
        let fixture = ccusage_test_support::fs_fixture!({
            "session.settings.json": r#"{"tokenUsage":{"inputTokens":1}}"#
        });
        let path = fixture.path("session.settings.json");
        std::fs::File::open(&path)
            .unwrap()
            .set_times(
                std::fs::FileTimes::new()
                    .set_modified(std::time::UNIX_EPOCH - std::time::Duration::from_secs(1)),
            )
            .unwrap();
        let error = load_settings_file(&path, &ccusage_core::Diagnostics::new("droid"))
            .err()
            .expect("missing timestamp must be diagnosed");
        let diagnostics = ccusage_core::Diagnostics::new("droid");
        error.record(&path, &diagnostics);
        assert_eq!(
            diagnostics.skipped(ccusage_core::SkipKind::InvalidTimestamp),
            1
        );
    }

    fn deepseek_pricing() -> ccusage_core::PricingMap {
        ccusage_test_support::install_pricing_snapshots();
        let mut pricing = ccusage_core::PricingMap::default();
        pricing.load_json(
            r#"{
                "deepseek-v4-flash": {
                    "litellm_provider": "deepseek",
                    "input_cost_per_token": 0.00000014,
                    "output_cost_per_token": 0.00000028
                }
            }"#,
        );
        pricing
    }

    #[test]
    fn reused_prices_apply_each_lock_time_and_ignore_file_times() {
        let timestamp = parse_ts_timestamp("2026-08-17T01:00:00Z").unwrap();
        let mut entry = DroidEntry {
            timestamp,
            pricing_timestamp: None,
            session_id: "session".to_string(),
            model: "deepseek-v4-flash".to_string(),
            logged_model: None,
            provider: "deepseek".to_string(),
            provider_locked: false,
            usage: TokenUsageRaw {
                input_tokens: 1_000_000,
                ..TokenUsageRaw::default()
            },
            additional: AdditionalTokens::default(),
        };

        let map = deepseek_pricing();
        let mut prices = DroidPrices::new(PriceTable::Auto(&map));
        for (time, expected) in [
            (None, 0.14),
            (Some(timestamp), 0.44),
            (
                Some(parse_ts_timestamp("2026-08-17T05:00:00Z").unwrap()),
                0.22,
            ),
            (None, 0.14),
        ] {
            entry.pricing_timestamp = time;
            assert_eq!(prices.price(&entry), (expected, None, false));
        }
        assert_eq!(prices.handles.len(), 1);
    }

    #[test]
    fn cached_misses_and_aggregate_rates_use_the_current_usage() {
        ccusage_test_support::install_pricing_snapshots();
        let mut map = PricingMap::default();
        map.load_json(r#"{"sample":{"input_cost_per_token":1,"output_cost_per_token":2,
            "input_cost_per_token_above_200k_tokens":5,"output_cost_per_token_above_200k_tokens":6}}"#);
        let mut prices = DroidPrices::new(PriceTable::Calculate(&map));
        let mut entry = pricing_entry("absent");
        assert_eq!(prices.price(&entry), (0.0, None, false));
        entry.additional.reasoning = 7;
        assert_eq!(prices.price(&entry), (0.0, Some("absent".into()), false));
        entry.model = "sample".into();
        assert_eq!(prices.price(&entry), (14.0, None, false));
        entry.usage.input_tokens = 300_000;
        entry.usage.output_tokens = 5;
        assert_eq!(prices.price(&entry), (300_024.0, None, false));
        assert_eq!(prices.handles.len(), 2);
        for index in 0..MAX_CACHED_PRICES * 2 {
            entry.model = format!("unpriced-{index}");
            assert_eq!(
                prices.price(&entry),
                (0.0, Some(entry.model.clone()), false)
            );
        }
        assert_eq!(prices.handles.len(), MAX_CACHED_PRICES);
        entry.model = "sample".into();
        assert_eq!(prices.price(&entry), (300_024.0, None, false));
    }

    #[test]
    fn estimated_pricing_survives_a_cache_hit() {
        ccusage_test_support::install_pricing_snapshots();
        let pricing = PricingMap::load_embedded();
        let mut prices = DroidPrices::new(PriceTable::Calculate(&pricing));
        let mut entry = pricing_entry("kyma/glm-4.7-flash");
        for (input, expected) in [(1_000_000, 0.08), (2_000_000, 0.16)] {
            entry.usage.input_tokens = input;
            let (cost, missing, estimated) = prices.price(&entry);
            assert!(estimated);
            assert!(missing.is_none());
            assert!((cost - expected).abs() < 1e-12);
        }
    }

    #[test]
    fn preserves_provider_lock_timestamp_for_pricing() {
        let fixture = ccusage_test_support::fs_fixture!({
            "session.settings.json": r#"{
                "providerLockTimestamp": "2026-08-17T01:00:00Z",
                "tokenUsage": {"inputTokens": 1}
            }"#
        });

        let entry = load_settings_file(
            &fixture.path("session.settings.json"),
            &ccusage_core::Diagnostics::new("droid"),
        )
        .unwrap()
        .unwrap();

        assert_eq!(
            entry.pricing_timestamp,
            Some(parse_ts_timestamp("2026-08-17T01:00:00Z").unwrap())
        );
    }

    #[test]
    fn leaves_pricing_timestamp_empty_when_only_file_metadata_is_available() {
        let fixture = ccusage_test_support::fs_fixture!({
            "session.settings.json": r#"{
                "tokenUsage": {"inputTokens": 1}
            }"#
        });

        let entry = load_settings_file(
            &fixture.path("session.settings.json"),
            &ccusage_core::Diagnostics::new("droid"),
        )
        .unwrap()
        .unwrap();

        assert_eq!(entry.pricing_timestamp, None);
    }
}

#[cfg(test)]
mod pricing_identity_tests {
    use super::*;

    #[test]
    fn locked_glm_uses_the_reported_model_override() {
        ccusage_test_support::install_pricing_snapshots();
        let model = "glm-4.7".to_owned();
        let rates = ccusage_core::cli::PricingOverride {
            input_cost_per_token: Some(0.00005),
            output_cost_per_token: Some(0.00005),
            ..ccusage_core::cli::PricingOverride::default()
        };
        let pricing =
            ccusage_core::PricingMap::load_embedded().with_user_overrides([(&model, &rates)]);
        let fixture = ccusage_test_support::fs_fixture!({
            "input.settings.json": r#"{"model":"glm-4.7","providerLock":"zai","providerLockTimestamp":"2026-11-17T10:00:00Z","tokenUsage":{"inputTokens":1000}}"#,
            "output.settings.json": r#"{"model":"glm-4.7","providerLock":"zai","providerLockTimestamp":"2026-11-17T10:00:00Z","tokenUsage":{"outputTokens":1000}}"#,
            "context.settings.json": r#"{"model":"glm-4.7","providerLock":"zai","providerLockTimestamp":"2026-11-17T10:00:00Z","tokenUsage":{"inputTokens":150000,"outputTokens":150000}}"#
        });
        for (name, expected) in [
            ("input.settings.json", 0.05),
            ("output.settings.json", 0.05),
            ("context.settings.json", 15.0),
        ] {
            let entry = load_settings_file(
                &fixture.path(name),
                &ccusage_core::Diagnostics::new("droid"),
            )
            .unwrap()
            .unwrap();
            let (cost, missing, _) =
                DroidPrices::new(PriceTable::Calculate(&pricing)).price(&entry);
            assert!((cost - expected).abs() < 1e-12, "{name}: {cost}");
            assert_eq!(missing, None);
        }
    }

    #[test]
    fn lock_uses_the_provider_tier_ahead_of_a_reseller_guess() {
        ccusage_test_support::install_pricing_snapshots();
        let mut pricing = ccusage_core::PricingMap::default();
        pricing.load_json(
            r#"{
            "gpt-5.5": {
                "litellm_provider": "openai",
                "input_cost_per_token": 0.000005,
                "output_cost_per_token": 0.00003,
                "input_cost_per_token_above_200k_tokens": 0.00001
            },
            "openrouter/openai/gpt-5.5": {
                "litellm_provider": "openrouter",
                "input_cost_per_token": 0.000002,
                "output_cost_per_token": 0.00001
            }
        }"#,
        );
        let fixture = ccusage_test_support::fs_fixture!({
            "unlocked.settings.json": r#"{"model":"gpt-5.5","providerLockTimestamp":"2026-11-17T10:00:00Z","tokenUsage":{"inputTokens":300000,"outputTokens":1000}}"#,
            "locked.settings.json": r#"{"model":"gpt-5.5","providerLock":"openai","providerLockTimestamp":"2026-11-17T10:00:00Z","tokenUsage":{"inputTokens":300000,"outputTokens":1000}}"#,
        });
        for label in ["unlocked.settings.json", "locked.settings.json"] {
            let entry = load_settings_file(
                &fixture.path(label),
                &ccusage_core::Diagnostics::new("droid"),
            )
            .unwrap()
            .unwrap();
            let (cost, missing, _) =
                DroidPrices::new(PriceTable::Calculate(&pricing)).price(&entry);
            assert!((cost - 1.53).abs() < 1e-12, "{label}: {cost}");
            assert_eq!(missing, None);
        }
    }

    #[test]
    fn locked_model_prefers_a_primary_provider_rate() {
        ccusage_test_support::install_pricing_snapshots();
        let pricing = ccusage_core::PricingMap::load_embedded();
        for (case, model, provider, input_tokens, output_tokens, expected) in [
            ("locked_glm_base", "glm-4.7", "zai", 150_000, 0, 0.09),
            (
                "11_locked_gemini",
                "gemini-2.5-flash",
                "google",
                1_000,
                0,
                0.0003,
            ),
            ("40_unlocked_glm", "glm-4.7", "", 1_000, 1_000, 0.0028),
            (
                "41_locked_glm_context",
                "glm-4.7",
                "zai",
                300_000,
                1_000,
                0.1822,
            ),
            (
                "49_locked_free_flash",
                "glm-4.7-flash",
                "zai",
                1_000,
                1_000,
                0.0,
            ),
        ] {
            let lock = (!provider.is_empty()).then_some(provider);
            let fixture = ccusage_test_support::fs_fixture!({
                "s.settings.json": serde_json::json!({"model": model, "providerLock": lock,
                    "providerLockTimestamp": "2026-11-17T10:00:00Z",
                    "tokenUsage": {"inputTokens": input_tokens, "outputTokens": output_tokens}
                }).to_string()
            });
            let entry = load_settings_file(
                &fixture.path("s.settings.json"),
                &ccusage_core::Diagnostics::new("droid"),
            )
            .unwrap()
            .unwrap();
            let (cost, missing, _) =
                DroidPrices::new(PriceTable::Calculate(&pricing)).price(&entry);
            assert!((cost - expected).abs() < 1e-12, "{case}: {cost}");
            assert_eq!(missing, None, "{case}");
        }
    }

    #[test]
    fn a_report_label_override_still_wins_over_the_logged_catalogue_id() {
        ccusage_test_support::install_pricing_snapshots();
        let fixture = ccusage_test_support::fs_fixture!({
            "s.settings.json": r#"{"model":"host/Model.1","tokenUsage":{"inputTokens":100}}"#
        });
        let entry = load_settings_file(
            &fixture.path("s.settings.json"),
            &ccusage_core::Diagnostics::new("droid"),
        )
        .unwrap()
        .unwrap();
        let mut prices = ccusage_core::PricingMap::default();
        prices
            .load_json(r#"{"host/Model.1":{"input_cost_per_token":1,"output_cost_per_token":2}}"#);
        let prices = prices.with_user_overrides(&std::collections::BTreeMap::from([(
            entry.model.clone(),
            ccusage_core::cli::PricingOverride {
                input_cost_per_token: Some(5.0),
                ..Default::default()
            },
        )]));
        assert_eq!(
            DroidPrices::new(PriceTable::Calculate(&prices)).price(&entry),
            (500.0, None, false)
        );
    }

    #[test]
    fn prices_a_foreign_router_without_the_deepseek_schedule() {
        ccusage_test_support::install_pricing_snapshots();
        let pricing = ccusage_core::PricingMap::load_embedded();
        let fixture = ccusage_test_support::fs_fixture!({
            "router.settings.json": r#"{"model":"deepseek-v4-flash","providerLock":"openrouter","providerLockTimestamp":"2026-11-17T10:00:00Z","tokenUsage":{"inputTokens":1000,"outputTokens":1000}}"#,
            "deepseek.settings.json": r#"{"model":"deepseek-v4-flash","providerLock":"deepseek","providerLockTimestamp":"2026-11-17T10:00:00Z","tokenUsage":{"inputTokens":1000,"outputTokens":1000}}"#
        });
        for (name, expected) in [
            ("router.settings.json", 0.0015),
            ("deepseek.settings.json", 0.00075),
        ] {
            let entry = load_settings_file(
                &fixture.path(name),
                &ccusage_core::Diagnostics::new("droid"),
            )
            .unwrap()
            .unwrap();
            let (cost, missing, _) =
                DroidPrices::new(PriceTable::Calculate(&pricing)).price(&entry);
            assert!((cost - expected).abs() < 1e-12, "{name}: {cost}");
            assert_eq!(missing, None, "{name}");
        }
    }

    fn assert_openai_rates(
        settings: &serde_json::Value,
        pricing: &ccusage_core::PricingMap,
        expected: [f64; 2],
    ) {
        for (field, rate) in ["inputTokens", "outputTokens"].into_iter().zip(expected) {
            let mut settings = settings.clone();
            settings["tokenUsage"] = serde_json::json!({field: 1_000});
            let fixture = ccusage_test_support::fs_fixture!({
                "s.settings.json": settings.to_string()
            });
            let entry = load_settings_file(
                &fixture.path("s.settings.json"),
                &ccusage_core::Diagnostics::new("droid"),
            )
            .unwrap()
            .unwrap();
            assert_eq!(entry.provider, "openai");
            let (cost, missing, _) = DroidPrices::new(PriceTable::Calculate(pricing)).price(&entry);
            assert!(
                (cost - rate / 1_000.0).abs() < 1e-12,
                "{settings}: {cost} != {rate} / 1000"
            );
            assert_eq!(missing, None);
        }
    }

    #[test]
    fn an_inferred_provider_keeps_the_bedrock_rate_of_a_bedrock_id() {
        ccusage_test_support::install_pricing_snapshots();
        let mut pricing = ccusage_core::PricingMap::default();
        pricing.load_json(
            r#"{
                "gpt-5.6-sol": {
                    "litellm_provider": "openai",
                    "input_cost_per_token": 0.000005,
                    "output_cost_per_token": 0.00003
                },
                "us.openai.gpt-5.6-sol": {
                    "litellm_provider": "bedrock_converse",
                    "input_cost_per_token": 0.0000055,
                    "output_cost_per_token": 0.000033
                }
            }"#,
        );
        assert_openai_rates(
            &serde_json::json!({
                "model": "us.openai.gpt-5.6-sol",
                "providerLockTimestamp": "2026-12-17T10:00:00Z"
            }),
            &pricing,
            [5.5, 33.0],
        );
    }

    #[test]
    fn an_openai_lock_bills_the_price_of_its_day() {
        ccusage_test_support::install_pricing_snapshots();
        let pricing = ccusage_core::PricingMap::load_embedded();
        for (timestamp, expected) in [
            ("2026-07-29T23:59:59.999Z", [1.0, 6.0]),
            ("2026-07-30T00:00:00Z", [0.2, 1.2]),
        ] {
            assert_openai_rates(
                &serde_json::json!({
                    "model": "gpt-5.6-luna",
                    "providerLock": "openai",
                    "providerLockTimestamp": timestamp
                }),
                &pricing,
                expected,
            );
        }
    }

    #[test]
    fn adapter_pricing_identity() {
        ccusage_test_support::install_pricing_snapshots();
        let pricing = ccusage_core::PricingMap::load_embedded();
        for (raw, normalized, input, output) in [
            ("gpt-5.1", "gpt-5-1", 1.25, 10.0),
            ("gpt-5.1-codex", "gpt-5-1-codex", 1.25, 10.0),
            ("gpt-5.2", "gpt-5-2", 1.75, 14.0),
            ("gpt-5.3-spark", "gpt-5-3-spark", 1.75, 14.0),
            ("gpt-5.4", "gpt-5-4", 2.5, 15.0),
            ("gpt-5.5", "gpt-5-5", 5.0, 30.0),
            ("gpt-5.6", "gpt-5-6", 4.0, 20.0),
            ("gpt-4.1", "gpt-4-1", 2.0, 8.0),
            ("gemini-2.5-flash", "gemini-2-5-flash", 0.3, 2.5),
            ("gemini-3.5-flash", "gemini-3-5-flash", 1.5, 9.0),
            ("glm-4.7", "glm-4-7", 0.6, 2.2),
            ("o1", "o1", 15.0, 60.0),
            ("deepseek-v3.2", "deepseek-v3-2", 0.28, 0.42),
            (
                "deepseek-v3-2-251201",
                "deepseek-v3-2-251201",
                0.28985507,
                0.43478261,
            ),
        ] {
            let fixture = ccusage_test_support::fs_fixture!({
                "s.settings.json": serde_json::json!({"model":raw,"providerLockTimestamp":"2026-11-17T10:00:00Z","tokenUsage":{"inputTokens":1000,"outputTokens":1000}}).to_string()
            });
            let entry = load_settings_file(
                &fixture.path("s.settings.json"),
                &ccusage_core::Diagnostics::new("droid"),
            )
            .unwrap()
            .unwrap();
            assert_eq!(entry.model, normalized);
            let (cost, missing, _) =
                DroidPrices::new(PriceTable::Calculate(&pricing)).price(&entry);
            assert!(
                (cost - (input + output) / 1000.0).abs() < 1e-12,
                "{raw}: {cost}"
            );
            assert_eq!(missing, None);
        }
    }

    #[test]
    fn a_vertex_provider_lock_keeps_the_vertex_host() {
        for logged in [
            "vertex",
            "vertex_ai",
            "Vertex-AI",
            "google-vertex",
            "google_vertex",
        ] {
            let provider = super::normalize_droid_provider(Some(logged));
            assert_eq!(provider, "vertex_ai", "{logged}");
            let (direct, _) = super::provider_prefixes(&provider);
            assert_eq!(direct, ["vertex_ai/"], "{logged}");
            assert_eq!(
                super::default_model_from_provider(&provider),
                "gemini-unknown"
            );
        }
        assert_eq!(super::normalize_droid_provider(Some("gemini")), "google");
    }
}
