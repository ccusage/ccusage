use std::collections::BTreeMap;

use ccusage_cli::PricingOverride;

pub(super) fn merge_pricing_overrides(
    current: &mut BTreeMap<String, PricingOverride>,
    incoming: BTreeMap<String, PricingOverride>,
) {
    for (model, incoming_override) in incoming {
        let entry = current.entry(model).or_default();
        merge_override_fields(entry, incoming_override);
    }
}

fn merge_override_fields(target: &mut PricingOverride, source: PricingOverride) {
    let PricingOverride {
        input_cost_per_token,
        output_cost_per_token,
        cache_creation_input_token_cost,
        cache_creation_input_token_cost_above_1hr,
        cache_read_input_token_cost,
        input_cost_per_token_above_200k_tokens,
        output_cost_per_token_above_200k_tokens,
        cache_creation_input_token_cost_above_200k_tokens,
        cache_read_input_token_cost_above_200k_tokens,
        max_input_tokens,
        fast_multiplier,
        flex_multiplier,
    } = source;
    target.input_cost_per_token = input_cost_per_token.or(target.input_cost_per_token);
    target.output_cost_per_token = output_cost_per_token.or(target.output_cost_per_token);
    target.cache_creation_input_token_cost =
        cache_creation_input_token_cost.or(target.cache_creation_input_token_cost);
    target.cache_creation_input_token_cost_above_1hr = cache_creation_input_token_cost_above_1hr
        .or(target.cache_creation_input_token_cost_above_1hr);
    target.cache_read_input_token_cost =
        cache_read_input_token_cost.or(target.cache_read_input_token_cost);
    target.input_cost_per_token_above_200k_tokens =
        input_cost_per_token_above_200k_tokens.or(target.input_cost_per_token_above_200k_tokens);
    target.output_cost_per_token_above_200k_tokens =
        output_cost_per_token_above_200k_tokens.or(target.output_cost_per_token_above_200k_tokens);
    target.cache_creation_input_token_cost_above_200k_tokens =
        cache_creation_input_token_cost_above_200k_tokens
            .or(target.cache_creation_input_token_cost_above_200k_tokens);
    target.cache_read_input_token_cost_above_200k_tokens =
        cache_read_input_token_cost_above_200k_tokens
            .or(target.cache_read_input_token_cost_above_200k_tokens);
    target.max_input_tokens = max_input_tokens.or(target.max_input_tokens);
    target.fast_multiplier = fast_multiplier.or(target.fast_multiplier);
    target.flex_multiplier = flex_multiplier.or(target.flex_multiplier);
}
