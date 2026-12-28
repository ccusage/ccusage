#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_spec(rate =>
    ensures
        rate == Some("gemini-4-hydrogen") <==> (
            model@ == "gemini-4-hydrogen-r"@
            || model@ == "gemini-4-hydrogen-tiered-high"@
            || model@ == "gemini-4-hydrogen-tiered-xhigh"@
            || model@ == "gemini-flash-worker-agy"@
        ),
        rate == Some("gemini-4-neon") <==> (
            model@ == "gemini-4-neon-c"@
            || model@ == "gemini-neon"@
            || model@ == "gemini-pro-orchestrator-neon"@
            || model@ == "model_placeholder_m533"@
        ),
        rate.is_none() || rate == Some("gemini-4-hydrogen") || rate == Some("gemini-4-neon"),
))]
pub(crate) fn gemini_base(model: &str) -> Option<&'static str> {
    // NOTE(2026-12-14, #2680): No catalogue prices the observed Hydrogen tiers separately. Keep the IDs exact so even a price-neutral suffix such as `latest` cannot introduce a new tier.
    // NOTE(2026-12-28, #2950): Antigravity 2.34.0 logged the Hydrogen executor as `gemini-flash-worker-agy` alongside a separate planner. Price each reported ID independently so a planner cannot set the worker rate.
    if model == "gemini-4-hydrogen-tiered-high"
        || model == "gemini-4-hydrogen-tiered-xhigh"
        || model == "gemini-4-hydrogen-r"
        || model == "gemini-flash-worker-agy"
    {
        Some("gemini-4-hydrogen")
    } else if model == "gemini-4-neon-c"
        || model == "gemini-neon"
        || model == "gemini-pro-orchestrator-neon"
        || model == "model_placeholder_m533"
    {
        Some("gemini-4-neon")
    } else {
        None
    }
}
