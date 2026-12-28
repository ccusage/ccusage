use std::sync::Arc;

use ccusage_core::{
    TimestampMs, TokenUsageRaw,
    cost::{
        EntryPrice, EntryPricing, PriceTable, UsageGranularity, price_entry, price_entry_on_route,
        price_with_handle,
    },
    pricing::{
        BillingRoute, PricingHandle, PricingMap, direct_billing_vendor, host_billing_vendor,
    },
};

const UNKNOWN_PROVIDERS: &[&str] = &["", "unknown"];

// NOTE(2026-11-21, #2226): Agents log one host under several names: models.dev's `google-vertex` (https://models.dev/providers/google-vertex), LiteLLM's `vertex_ai` (https://docs.litellm.ai/docs/providers/vertex) and the shorter `vertex`. They all name Vertex AI, a host with its own listing, so they fold to LiteLLM's ID before an adapter builds a `provider/model` candidate or a billing route.
const HOST_ALIASES: &[(&str, &[&str])] = &[(
    "vertex_ai",
    &[
        "vertex",
        "vertex_ai",
        "vertexai",
        "google_vertex",
        "google_vertex_ai",
    ],
)];

/// The catalogue's provider ID for a logged name of a cloud host, such as
/// `vertex_ai` for `google-vertex`, or `None` when the name is not a known
/// host alias. Case, `-` and `_` do not matter.
pub fn host_provider(logged: &str) -> Option<&'static str> {
    let logged = logged.trim().to_ascii_lowercase().replace('-', "_");
    HOST_ALIASES
        .iter()
        .find(|(_, aliases)| aliases.contains(&logged.as_str()))
        .map(|(provider, _)| *provider)
}

/// Billing route for a provider ID recorded by an agent.
///
/// `Direct` names the vendor that billed the request itself, so that vendor's
/// dated schedules apply. `Foreign` means another provider billed it, so no
/// schedule does. `None` means the record does not name a provider, and the
/// caller keeps the inferred behavior.
pub fn billing_route(provider: Option<&str>) -> Option<BillingRoute> {
    let provider = provider?;
    let provider = host_provider(provider)
        .unwrap_or(provider)
        .trim()
        .to_ascii_lowercase()
        .replace('_', "-");
    if UNKNOWN_PROVIDERS.contains(&provider.as_str()) {
        return None;
    }
    Some(
        direct_billing_vendor(&provider)
            .map(BillingRoute::Direct)
            .or_else(|| host_billing_vendor(&provider).map(BillingRoute::Host))
            .unwrap_or(BillingRoute::Foreign),
    )
}

/// Prices an entry on the route its recorded provider implies.
///
/// A record with no provider keeps the inferred pricing behavior.
pub fn price_entry_for_provider<'a>(
    entry: EntryPricing<'a>,
    provider: Option<&str>,
    pricing: PriceTable<'_>,
) -> EntryPrice<'a> {
    match pricing
        .map_for_entry(entry.stored_cost)
        .and_then(|_| billing_route(provider))
    {
        Some(route) => price_entry_on_route(entry, route, pricing),
        None => price_entry(entry, pricing),
    }
}

struct CachedHandle {
    scope: Option<String>,
    variant: Option<&'static str>,
    model: String,
    handle: Option<PricingHandle>,
}

/// Per-worker cache of resolved [`PricingHandle`] values and interned static labels.
#[derive(Default)]
pub struct ModelPriceCache {
    entries: Vec<CachedHandle>,
    labels: Vec<(&'static str, Arc<str>)>,
}

impl ModelPriceCache {
    #[inline(never)]
    pub fn intern(&mut self, value: &'static str) -> Arc<str> {
        if let Some((_, cached)) = self.labels.iter().find(|(key, _)| *key == value) {
            return Arc::clone(cached);
        }
        let shared = Arc::<str>::from(value);
        self.labels.push((value, Arc::clone(&shared)));
        shared
    }

    #[inline(never)]
    pub fn price_request(
        &mut self,
        key: (&str, Option<&str>, Option<&'static str>),
        usage: TokenUsageRaw,
        reasoning_tokens: u64,
        timestamp: Option<TimestampMs>,
        pricing: PriceTable<'_>,
        resolve: &mut dyn FnMut(&PricingMap) -> Option<PricingHandle>,
    ) -> (f64, Option<String>, bool) {
        let Some(map) = pricing.map_for_entry(None) else {
            return (0.0, None, false);
        };
        let (model, scope, variant) = key;
        let handle = if let Some(entry) = self.entries.iter().find(|entry| {
            entry.model == model && entry.variant == variant && entry.scope.as_deref() == scope
        }) {
            entry.handle
        } else {
            let handle = resolve(map);
            self.entries.push(CachedHandle {
                scope: scope.map(str::to_owned),
                variant,
                model: model.to_owned(),
                handle,
            });
            handle
        };
        let (cost, missing, estimated) = price_with_handle(
            usage,
            UsageGranularity::Request,
            reasoning_tokens,
            timestamp,
            handle,
            true,
        );
        let missing_model =
            missing.then(|| ccusage_core::model_aliases::resolve_model_name(model).into_owned());
        (cost, missing_model, estimated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_vertex_spelling_is_the_vertex_host() {
        for logged in [
            "vertex",
            "vertex_ai",
            "vertex-ai",
            "Vertex-AI",
            "google-vertex",
            "google_vertex",
        ] {
            assert_eq!(host_provider(logged), Some("vertex_ai"), "{logged}");
            assert_eq!(
                billing_route(Some(logged)),
                Some(BillingRoute::Host("google")),
                "{logged}"
            );
        }
        for logged in ["google", "gemini", "openrouter"] {
            assert_eq!(host_provider(logged), None, "{logged}");
        }
    }

    #[test]
    fn direct_vendor_ids_keep_their_own_schedule() {
        for (provider, vendor) in [
            ("deepseek", "deepseek"),
            ("DeepSeek", "deepseek"),
            ("deepseek-official", "deepseek"),
            ("deepseek_account", "deepseek"),
            ("google", "google"),
            ("gemini", "google"),
        ] {
            assert_eq!(
                billing_route(Some(provider)),
                Some(BillingRoute::Direct(vendor)),
                "{provider}"
            );
        }
    }

    #[test]
    fn a_vendors_own_provider_id_names_that_vendor() {
        assert_eq!(
            billing_route(Some("anthropic")),
            Some(BillingRoute::Direct("anthropic"))
        );
        assert_eq!(
            billing_route(Some("Anthropic")),
            Some(BillingRoute::Direct("anthropic"))
        );
        assert_eq!(
            billing_route(Some("xai")),
            Some(BillingRoute::Direct("xai"))
        );
        assert_eq!(
            billing_route(Some("XAI")),
            Some(BillingRoute::Direct("xai"))
        );
        assert_eq!(
            billing_route(Some("openai")),
            Some(BillingRoute::Direct("openai"))
        );
        assert_eq!(
            billing_route(Some("OpenAI")),
            Some(BillingRoute::Direct("openai"))
        );
        for provider in ["openai-codex", "openai_codex", "OpenAI-Codex"] {
            assert_eq!(
                billing_route(Some(provider)),
                Some(BillingRoute::Direct("openai")),
                "{provider}"
            );
        }
    }

    #[test]
    fn third_party_and_unknown_provider_ids() {
        for provider in [
            "openrouter",
            "bedrock",
            "github-copilot",
            "fireworks_ai",
            "alibaba",
        ] {
            assert_eq!(
                billing_route(Some(provider)),
                Some(BillingRoute::Foreign),
                "{provider}"
            );
        }
        for provider in [None, Some(""), Some("  "), Some("unknown")] {
            assert_eq!(billing_route(provider), None, "{provider:?}");
        }
    }

    #[test]
    fn model_price_cache_separates_scope_and_variant_and_skips_display_lookups() {
        ccusage_test_support::install_pricing_snapshots();
        let mut pricing = PricingMap::default();
        pricing.load_json(
            r#"{
                "m-a":{"input_cost_per_token":1.0,"output_cost_per_token":1.0},
                "m-b":{"input_cost_per_token":2.0,"output_cost_per_token":2.0}
            }"#,
        );
        let usage = TokenUsageRaw {
            input_tokens: 10,
            ..TokenUsageRaw::default()
        };
        let mut cache = ModelPriceCache::default();
        let mut lookups = 0_usize;
        for _ in 0..3 {
            let (cost, _, _) = cache.price_request(
                ("m", Some("s1"), Some("v1")),
                usage,
                0,
                None,
                PriceTable::Calculate(&pricing),
                &mut |map| {
                    lookups += 1;
                    map.find_handle("m-a")
                },
            );
            assert_eq!(cost, 10.0);
        }
        assert_eq!(lookups, 1);

        let (cost, _, _) = cache.price_request(
            ("m", Some("s1"), Some("v2")),
            usage,
            0,
            None,
            PriceTable::Calculate(&pricing),
            &mut |map| {
                lookups += 1;
                map.find_handle("m-b")
            },
        );
        assert_eq!(cost, 20.0);
        assert_eq!(lookups, 2);

        let (display_cost, missing, estimated) = cache.price_request(
            ("m", None, None),
            usage,
            0,
            None,
            PriceTable::Display,
            &mut |_| {
                lookups += 1;
                None
            },
        );
        assert_eq!(
            (display_cost, missing, estimated, lookups),
            (0.0, None, false, 2)
        );
        assert!(Arc::ptr_eq(&cache.intern("agent"), &cache.intern("agent")));
    }
}
