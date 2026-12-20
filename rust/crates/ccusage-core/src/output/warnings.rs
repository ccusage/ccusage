use std::collections::BTreeSet;

use crate::pricing::PricingRefreshFailures;

pub fn print_missing_pricing_warnings_for_models<'a>(
    models: impl IntoIterator<Item = &'a str>,
    offline: bool,
) {
    let refresh_failures = if offline {
        PricingRefreshFailures::default()
    } else {
        crate::pricing::pricing_refresh_failures()
    };
    for warning in missing_pricing_warnings_for_models(models, offline, refresh_failures) {
        ccusage_terminal::errln!("{warning}");
    }
}

pub fn print_estimated_pricing_notes_for_models<'a>(models: impl IntoIterator<Item = &'a str>) {
    for model in models.into_iter().collect::<BTreeSet<_>>() {
        ccusage_terminal::errln!(
            "INFO  Estimated pricing for {model}: no listed rate covers this usage as logged; cost uses the closest listing."
        );
    }
}

pub(super) fn missing_pricing_warnings_for_models<'a>(
    models: impl IntoIterator<Item = &'a str>,
    offline: bool,
    refresh_failures: PricingRefreshFailures<'_>,
) -> Vec<String> {
    let models = models.into_iter().collect::<BTreeSet<_>>();
    let (missing, advice) = if offline {
        (
            "Missing embedded pricing",
            "Run without --offline or update ccusage after pricing is added.".to_string(),
        )
    } else {
        (
            "Missing pricing",
            refresh_failure_advice(refresh_failures).unwrap_or_else(|| {
                "Update pricing or run again after LiteLLM or models.dev lists the model."
                    .to_string()
            }),
        )
    };

    models
        .into_iter()
        .map(|model| format!("WARN  {missing} for {model}; cost excludes this model. {advice}"))
        .collect()
}

fn refresh_failure_advice(failures: PricingRefreshFailures<'_>) -> Option<String> {
    let (reasons, fallback) = match (failures.litellm, failures.models_dev) {
        (None, None) => return None,
        (Some(litellm), None) => (litellm.to_string(), "embedded LiteLLM pricing"),
        (None, Some(models_dev)) => (
            models_dev.to_string(),
            "LiteLLM pricing and embedded models.dev pricing",
        ),
        (Some(litellm), Some(models_dev)) => {
            (format!("{litellm}; {models_dev}"), "embedded pricing")
        }
    };
    Some(format!(
        "Online pricing refresh failed ({reasons}); using {fallback}. Check your network or TLS proxy settings."
    ))
}
