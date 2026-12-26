use std::sync::OnceLock;

use ccusage_effects::{Effect, Handler};

use super::{
    CatalogueRequest, PricingMap,
    access::{ModelsDev, Refresh},
    embedded_models_dev_pricing,
};

fn fetch_catalogue(
    request: &CatalogueRequest,
    load: &mut dyn FnMut(&str) -> bool,
) -> std::io::Result<()> {
    let Some(fetch) = JSON_FETCHER.get() else {
        return Err(std::io::Error::other(
            "no HTTP client installed for pricing refresh",
        ));
    };
    fetch.handle(FetchCatalogue { request, load })
}

impl Refresh {
    pub(super) fn load(self, log: bool) -> PricingMap {
        let mut map = PricingMap::load_embedded();
        if let Some(failure) = crate::progress::track_status(
            log && crate::progress::usage_load_output_is_tty(),
            "Refreshing model pricing from LiteLLM...",
            || map.refresh_litellm(|load| fetch_catalogue(&self.litellm, load)),
        ) {
            let _ = LITELLM_REFRESH_FAILURE.set(failure);
        }
        map.models_dev_source = Some(Secondary::Online(self.models_dev));
        map
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Secondary {
    Online(ModelsDev),
    #[cfg(test)]
    Fixture(fn() -> Option<&'static PricingMap>),
}

impl PricingMap {
    pub(super) fn models_dev_loader(
        &self,
    ) -> Option<impl Fn() -> Option<&'static PricingMap> + use<>> {
        self.models_dev_source.map(|source| {
            move || match source {
                Secondary::Online(access) => {
                    load_models_dev_pricing_once(&MODELS_DEV_PRICING, |load| {
                        fetch_catalogue(&access.request(), load)
                    })
                    .ok()
                }
                #[cfg(test)]
                Secondary::Fixture(load) => load(),
            }
        })
    }
}

impl PricingMap {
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

/// A catalogue selected by an online report, with the callback that
/// validates a response before the HTTP cache may publish it.
///
/// ```compile_fail,E0616
/// use ccusage_core::pricing::FetchCatalogue;
/// fn replace<'a>(mut fetch: FetchCatalogue<'a>, other: &'a mut dyn FnMut(&str) -> bool) {
///     fetch.load = other;
/// }
/// ```
pub struct FetchCatalogue<'a> {
    request: &'a CatalogueRequest,
    load: &'a mut dyn FnMut(&str) -> bool,
}

impl FetchCatalogue<'_> {
    /// The catalogue selected for this refresh.
    pub const fn request(&self) -> &CatalogueRequest {
        self.request
    }

    /// Offer a response to the original loader. Only accepted bodies may be cached.
    pub fn load(&mut self, body: &str) -> bool {
        (self.load)(body)
    }
}

impl Effect for FetchCatalogue<'_> {
    type Output = std::io::Result<()>;
}

pub type JsonFetcher = dyn for<'a> Handler<FetchCatalogue<'a>> + Sync;

static JSON_FETCHER: OnceLock<&'static JsonFetcher> = OnceLock::new();

/// Installs the HTTP client used to refresh pricing. Without it, only the embedded snapshots are available.
pub fn set_json_fetcher(fetcher: &'static JsonFetcher) {
    let _ = JSON_FETCHER.set(fetcher);
}
