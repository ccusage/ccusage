use std::sync::OnceLock;

use super::{PricingMap, embedded_models_dev_pricing};

const LITELLM_PRICING_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const MODELS_DEV_API_URL: &str = "https://models.dev/api.json";

impl PricingMap {
    pub(super) fn load_base(offline: bool, log: bool) -> Self {
        let mut map = Self::load_embedded();
        if offline {
            return map;
        }
        if let Some(failure) = crate::progress::track_status(
            log && crate::progress::usage_load_output_is_tty(),
            "Refreshing model pricing from LiteLLM...",
            || map.refresh_litellm(fetch_pricing_json),
        ) {
            let _ = LITELLM_REFRESH_FAILURE.set(failure);
        }
        map.load_models_dev = Some(models_dev_pricing);
        map
    }

    pub(super) fn refresh_litellm<F>(&mut self, fetch_json: F) -> Option<String>
    where
        F: FnOnce(&mut dyn FnMut(&str) -> bool) -> std::io::Result<()>,
    {
        let mut loaded_count = 0;
        let fetched = fetch_json(&mut |json| {
            let mut refreshed = Self::default();
            loaded_count = refreshed.load_json(json);
            if loaded_count > 0 {
                refreshed.complete_layers(embedded_models_dev_pricing());
                *self = refreshed;
            }
            loaded_count > 0
        });
        let failure = match fetched {
            Ok(()) if loaded_count == 0 => {
                log_pricing_refresh_detail(format_args!(
                    "WARN  Failed to parse LiteLLM pricing; using embedded pricing."
                ));
                format!("LiteLLM: {UNUSABLE_RESPONSE}")
            }
            Ok(()) => return None,
            Err(error) => {
                log_pricing_refresh_detail(format_args!(
                    "WARN  Failed to fetch LiteLLM pricing ({error}); using embedded pricing."
                ));
                format!("LiteLLM: {error}")
            }
        };
        Some(failure)
    }
}

const UNUSABLE_RESPONSE: &str = "response listed no usable pricing";

fn log_pricing_refresh_detail(message: std::fmt::Arguments<'_>) {
    if crate::log_level().is_some_and(|level| level >= 4) {
        ccusage_terminal::errln!("{message}");
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PricingRefreshFailures<'a> {
    pub(crate) litellm: Option<&'a str>,
    pub(crate) models_dev: Option<&'a str>,
}

static LITELLM_REFRESH_FAILURE: OnceLock<String> = OnceLock::new();
static MODELS_DEV_PRICING: OnceLock<Result<PricingMap, String>> = OnceLock::new();

pub(crate) fn pricing_refresh_failures() -> PricingRefreshFailures<'static> {
    PricingRefreshFailures {
        litellm: LITELLM_REFRESH_FAILURE.get().map(String::as_str),
        models_dev: MODELS_DEV_PRICING
            .get()
            .and_then(|loaded| loaded.as_ref().err())
            .map(String::as_str),
    }
}

fn models_dev_pricing() -> Option<&'static PricingMap> {
    load_models_dev_pricing_once(&MODELS_DEV_PRICING, fetch_models_dev_json).ok()
}

pub(super) fn load_models_dev_pricing_once<F>(
    cell: &OnceLock<Result<PricingMap, String>>,
    fetch_json: F,
) -> Result<&PricingMap, &str>
where
    F: FnOnce(&mut dyn FnMut(&str) -> bool) -> std::io::Result<()>,
{
    cell.get_or_init(|| load_models_dev_pricing(fetch_json))
        .as_ref()
        .map_err(String::as_str)
}

pub(super) fn load_models_dev_pricing<F>(fetch_json: F) -> Result<PricingMap, String>
where
    F: FnOnce(&mut dyn FnMut(&str) -> bool) -> std::io::Result<()>,
{
    let mut map = PricingMap::default();
    let mut loaded = false;
    let fetched = fetch_json(&mut |json| {
        loaded = map
            .load_models_dev_json_missing(json)
            .is_some_and(|loaded_count| loaded_count > 0);
        loaded
    });
    match fetched {
        Ok(()) if loaded => Ok(map),
        Ok(()) => {
            log_pricing_refresh_detail(format_args!(
                "WARN  Failed to parse models.dev pricing; using LiteLLM pricing."
            ));
            Err(format!("models.dev: {UNUSABLE_RESPONSE}"))
        }
        Err(error) => {
            log_pricing_refresh_detail(format_args!(
                "WARN  Failed to fetch models.dev pricing ({error}); using LiteLLM pricing."
            ));
            Err(format!("models.dev: {error}"))
        }
    }
}

fn fetch_pricing_json(load: &mut dyn FnMut(&str) -> bool) -> std::io::Result<()> {
    fetch_json_url(LITELLM_PRICING_URL, load)
}

fn fetch_models_dev_json(load: &mut dyn FnMut(&str) -> bool) -> std::io::Result<()> {
    fetch_json_url(MODELS_DEV_API_URL, load)
}

pub type JsonFetcher = fn(&str, &mut dyn FnMut(&str) -> bool) -> std::io::Result<()>;

static JSON_FETCHER: OnceLock<JsonFetcher> = OnceLock::new();

/// Installs the HTTP client used to refresh pricing. Without it, only the embedded snapshots are available.
pub fn set_json_fetcher(fetcher: JsonFetcher) {
    let _ = JSON_FETCHER.set(fetcher);
}

fn fetch_json_url(url: &str, load: &mut dyn FnMut(&str) -> bool) -> std::io::Result<()> {
    let Some(fetch) = JSON_FETCHER.get() else {
        return Err(std::io::Error::other(
            "no HTTP client installed for pricing refresh",
        ));
    };
    fetch(url, load)
}
