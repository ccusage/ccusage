#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[derive(Clone, Copy)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum PiCostMode {
    Display,
    Auto,
    Calculate,
}

#[derive(Clone, Copy)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum PiProviderRoute {
    Unrouted,
    DirectVendor,
    FollowingHost,
    ForeignHost,
}

#[derive(Clone, Copy)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum PiPricingDecision {
    UseRecorded,
    CalculateUnrouted,
    CalculateDirect,
    CalculateHost,
    CalculateForeign,
}

#[derive(Clone, Copy)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum ProviderCandidateAction {
    None,
    PrependPrefix,
    CanonicalizeExistingPrefix,
}

#[cfg(verus_keep_ghost)]
verus! {

spec fn spec_use_recorded(
    mode: PiCostMode,
    has_valid_recorded_cost: bool,
    has_user_override: bool,
) -> bool {
    match mode {
        PiCostMode::Display => true,
        PiCostMode::Auto => has_valid_recorded_cost && !has_user_override,
        PiCostMode::Calculate => false,
    }
}

spec fn spec_pricing_decision(
    mode: PiCostMode,
    has_valid_recorded_cost: bool,
    has_user_override: bool,
    provider_route: PiProviderRoute,
) -> PiPricingDecision {
    if spec_use_recorded(mode, has_valid_recorded_cost, has_user_override) {
        PiPricingDecision::UseRecorded
    } else {
        match provider_route {
            PiProviderRoute::Unrouted => PiPricingDecision::CalculateUnrouted,
            PiProviderRoute::DirectVendor => PiPricingDecision::CalculateDirect,
            PiProviderRoute::FollowingHost => PiPricingDecision::CalculateHost,
            PiProviderRoute::ForeignHost => PiPricingDecision::CalculateForeign,
        }
    }
}

spec fn spec_provider_candidate_action(
    has_model: bool,
    provider_route: PiProviderRoute,
    model_already_prefixed: bool,
) -> ProviderCandidateAction {
    if !has_model || matches!(provider_route, PiProviderRoute::Unrouted) {
        ProviderCandidateAction::None
    } else if model_already_prefixed {
        ProviderCandidateAction::CanonicalizeExistingPrefix
    } else {
        ProviderCandidateAction::PrependPrefix
    }
}

}

#[cfg_attr(verus_keep_ghost, verus_spec(result =>
    ensures
        result == spec_use_recorded(mode, has_valid_recorded_cost, has_user_override),
))]
pub(crate) const fn use_recorded_cost(
    mode: PiCostMode,
    has_valid_recorded_cost: bool,
    has_user_override: bool,
) -> bool {
    match mode {
        PiCostMode::Display => true,
        PiCostMode::Auto => has_valid_recorded_cost && !has_user_override,
        PiCostMode::Calculate => false,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(decision =>
    ensures
        decision == spec_pricing_decision(
            mode,
            has_valid_recorded_cost,
            has_user_override,
            provider_route,
        ),
))]
pub(crate) const fn pricing_decision(
    mode: PiCostMode,
    has_valid_recorded_cost: bool,
    has_user_override: bool,
    provider_route: PiProviderRoute,
) -> PiPricingDecision {
    if use_recorded_cost(mode, has_valid_recorded_cost, has_user_override) {
        return PiPricingDecision::UseRecorded;
    }
    match provider_route {
        PiProviderRoute::Unrouted => PiPricingDecision::CalculateUnrouted,
        PiProviderRoute::DirectVendor => PiPricingDecision::CalculateDirect,
        PiProviderRoute::FollowingHost => PiPricingDecision::CalculateHost,
        PiProviderRoute::ForeignHost => PiPricingDecision::CalculateForeign,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(action =>
    ensures
        action == spec_provider_candidate_action(
            has_model,
            provider_route,
            model_already_prefixed,
        ),
))]
pub(crate) const fn provider_candidate_action(
    has_model: bool,
    provider_route: PiProviderRoute,
    model_already_prefixed: bool,
) -> ProviderCandidateAction {
    if !has_model || matches!(provider_route, PiProviderRoute::Unrouted) {
        ProviderCandidateAction::None
    } else if model_already_prefixed {
        ProviderCandidateAction::CanonicalizeExistingPrefix
    } else {
        ProviderCandidateAction::PrependPrefix
    }
}

#[cfg(verus_keep_ghost)]
verus! {

proof fn lemma_foreign_provider_decision_stays_foreign_or_recorded(
    mode: PiCostMode,
    has_valid_recorded_cost: bool,
    has_user_override: bool,
)
    ensures
        spec_pricing_decision(
            mode,
            has_valid_recorded_cost,
            has_user_override,
            PiProviderRoute::ForeignHost,
        ) == PiPricingDecision::UseRecorded
            || spec_pricing_decision(
                mode,
                has_valid_recorded_cost,
                has_user_override,
                PiProviderRoute::ForeignHost,
            ) == PiPricingDecision::CalculateForeign,
{
}

proof fn lemma_calculate_mode_always_routes_provider(
    has_valid_recorded_cost: bool,
    has_user_override: bool,
    provider_route: PiProviderRoute,
)
    ensures
        spec_pricing_decision(
            PiCostMode::Calculate,
            has_valid_recorded_cost,
            has_user_override,
            provider_route,
        ) != PiPricingDecision::UseRecorded,
        provider_route == PiProviderRoute::Unrouted
            ==> spec_pricing_decision(
                PiCostMode::Calculate,
                has_valid_recorded_cost,
                has_user_override,
                provider_route,
            ) == PiPricingDecision::CalculateUnrouted,
        provider_route == PiProviderRoute::DirectVendor
            ==> spec_pricing_decision(
                PiCostMode::Calculate,
                has_valid_recorded_cost,
                has_user_override,
                provider_route,
            ) == PiPricingDecision::CalculateDirect,
        provider_route == PiProviderRoute::FollowingHost
            ==> spec_pricing_decision(
                PiCostMode::Calculate,
                has_valid_recorded_cost,
                has_user_override,
                provider_route,
            ) == PiPricingDecision::CalculateHost,
        provider_route == PiProviderRoute::ForeignHost
            ==> spec_pricing_decision(
                PiCostMode::Calculate,
                has_valid_recorded_cost,
                has_user_override,
                provider_route,
            ) == PiPricingDecision::CalculateForeign,
{
}

proof fn lemma_auto_mode_precedence(
    has_valid_recorded_cost: bool,
    has_user_override: bool,
    provider_route: PiProviderRoute,
)
    ensures
        (has_valid_recorded_cost && !has_user_override)
            ==> spec_pricing_decision(
                PiCostMode::Auto,
                has_valid_recorded_cost,
                has_user_override,
                provider_route,
            ) == PiPricingDecision::UseRecorded,
        (!has_valid_recorded_cost || has_user_override)
            ==> spec_pricing_decision(
                PiCostMode::Auto,
                has_valid_recorded_cost,
                has_user_override,
                provider_route,
            ) == spec_pricing_decision(
                PiCostMode::Calculate,
                has_valid_recorded_cost,
                has_user_override,
                provider_route,
            ),
{
}

proof fn lemma_routed_model_always_emits_single_exact_candidate(
    has_model: bool,
    provider_route: PiProviderRoute,
    model_already_prefixed: bool,
)
    ensures
        (has_model && provider_route != PiProviderRoute::Unrouted)
            ==> spec_provider_candidate_action(has_model, provider_route, model_already_prefixed)
                != ProviderCandidateAction::None,
        (has_model && provider_route != PiProviderRoute::Unrouted && model_already_prefixed)
            ==> spec_provider_candidate_action(has_model, provider_route, model_already_prefixed)
                == ProviderCandidateAction::CanonicalizeExistingPrefix,
        (has_model && provider_route != PiProviderRoute::Unrouted && !model_already_prefixed)
            ==> spec_provider_candidate_action(has_model, provider_route, model_already_prefixed)
                == ProviderCandidateAction::PrependPrefix,
        (!has_model || provider_route == PiProviderRoute::Unrouted)
            ==> spec_provider_candidate_action(has_model, provider_route, model_already_prefixed)
                == ProviderCandidateAction::None,
{
}

proof fn lemma_unrouted_preserves_inferred_pricing(
    mode: PiCostMode,
    has_valid_recorded_cost: bool,
    has_user_override: bool,
)
    ensures
        spec_pricing_decision(
            mode,
            has_valid_recorded_cost,
            has_user_override,
            PiProviderRoute::Unrouted,
        ) == PiPricingDecision::UseRecorded
            || spec_pricing_decision(
                mode,
                has_valid_recorded_cost,
                has_user_override,
                PiProviderRoute::Unrouted,
            ) == PiPricingDecision::CalculateUnrouted,
{
}

}
