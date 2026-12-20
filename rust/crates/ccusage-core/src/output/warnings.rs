use std::collections::BTreeSet;

pub fn print_missing_pricing_warnings_for_models<'a>(
    models: impl IntoIterator<Item = &'a str>,
    offline: bool,
) {
    let refresh_failure = if offline {
        None
    } else {
        crate::pricing::pricing_refresh_failure()
    };
    for warning in missing_pricing_warnings_for_models(models, offline, refresh_failure) {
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
    refresh_failure: Option<&str>,
) -> Vec<String> {
    let models = models.into_iter().collect::<BTreeSet<_>>();

    models
        .into_iter()
        .map(|model| {
            if offline {
                format!(
                    "WARN  Missing embedded pricing for {model}; cost excludes this model. Run without --offline or update ccusage after pricing is added."
                )
            } else if let Some(reason) = refresh_failure {
                format!(
                    "WARN  Missing pricing for {model}; cost excludes this model. Online pricing refresh failed ({reason}); using embedded pricing. Check your network or TLS proxy settings."
                )
            } else {
                format!(
                    "WARN  Missing pricing for {model}; cost excludes this model. Update pricing or run again after LiteLLM or models.dev lists the model."
                )
            }
        })
        .collect()
}
