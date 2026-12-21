import type { LiteLLMModelPricing } from '@ccusage/internal/pricing';
import type { AdapterContext, AdapterOptions } from './types.ts';
import {
	claudePricingKey,
	findModelPricing,
	LiteLLMPricingFetcher,
	wholeRequestLongContextRates,
} from '@ccusage/internal/pricing';
import {
	contextTier,
	perMillion,
	secondaryPricing,
	withCacheRates,
} from '../internal/model-catalogue.ts';
import { pricingAlias } from '@ccusage/internal/speed';
import { Result } from '@praha/byethrow';
import { prefetchClaudePricing } from '../macro.ts';
import { logger } from '../logger.ts';
import { prefetchCodexPricing } from './codex/pricing-macro.ts';
import { loadOfflineGrokPricing } from './grok/pricing.ts';
import { createAgentPricingContext } from './shared.ts';
import { scheduledRate } from './price-schedules.ts';

type Catalogue = Record<string, LiteLLMModelPricing>;
type RequestTokens = {
	input_tokens: number;
	output_tokens: number;
	cache_creation_input_tokens: number;
	cache_read_input_tokens: number;
};

async function loadOfflinePricing(): Promise<Catalogue> {
	const additional = await import('../generated/additional-pricing.json', {
		with: { type: 'json' },
	});
	return {
		...prefetchClaudePricing(),
		...prefetchCodexPricing(),
		...(await loadOfflineGrokPricing()),
		...(additional.default as Catalogue),
	};
}

const prefixes = [
	'openai/',
	'anthropic/',
	'xai/',
	'gemini/',
	'zai/',
	'deepseek/',
	'moonshot/',
	'dashscope/',
];

function canonicalModel(name: string) {
	const model = name.slice(name.lastIndexOf('/') + 1);
	return (
		pricingAlias(model) ??
		claudePricingKey(model).replace(/^gemini-3-pro-high$/, 'gemini-3-pro-preview')
	);
}

async function lookup(
	fetcher: LiteLLMPricingFetcher,
	key: string,
	model: string,
): Promise<LiteLLMModelPricing | null> {
	const result = await fetcher.fetchModelPricing();
	if (Result.isFailure(result)) return null;
	// Unlisted variants must not inherit a shorter model's price by substring.
	const prices = result.value;
	let row: LiteLLMModelPricing | undefined;
	if (key.includes('claude-')) {
		const match =
			findModelPricing(prices, key) ?? (model !== key ? findModelPricing(prices, model) : null);
		if (match != null) return match;
	} else {
		row = prices.get(key) ?? prices.get(model);
		for (const prefix of prefixes) {
			if (row != null) break;
			row = prices.get(prefix + model);
		}
	}
	if (row == null) {
		const cost =
			(await secondaryPricing(key)) ?? (key !== model ? await secondaryPricing(model) : undefined);
		if (cost != null) row = perMillion(cost);
	}
	return row == null ? null : withCacheRates(model, row);
}

function flatCost(tokens: RequestTokens, row: LiteLLMModelPricing): number {
	return (
		tokens.input_tokens * (row.input_cost_per_token ?? 0) +
		tokens.output_tokens * (row.output_cost_per_token ?? 0) +
		tokens.cache_creation_input_tokens * (row.cache_creation_input_token_cost ?? 0) +
		tokens.cache_read_input_tokens * (row.cache_read_input_token_cost ?? 0)
	);
}

async function longContext(model: string, row: LiteLLMModelPricing, context: number) {
	// The shared calculator owns curated whole-request rates, which take precedence over resale tiers.
	if (wholeRequestLongContextRates(model, row) != null) return undefined;
	if (row.long_context != null) {
		return context > row.long_context.threshold ? row.long_context : undefined;
	}
	if (row.input_cost_per_token_above_200k_tokens != null) {
		const threshold = model.startsWith('grok-') ? 199_999 : 200_000;
		if (context <= threshold || !/^(?:claude-|gemini-|grok-)/.test(model)) return undefined;
		return withCacheRates(model, {
			input_cost_per_token: row.input_cost_per_token_above_200k_tokens,
			output_cost_per_token:
				row.output_cost_per_token_above_200k_tokens ?? row.output_cost_per_token,
			cache_creation_input_token_cost: row.cache_creation_input_token_cost_above_200k_tokens,
			cache_read_input_token_cost: row.cache_read_input_token_cost_above_200k_tokens,
		});
	}
	const tier = await contextTier(model, model.includes('claude-') ? row : undefined);
	return tier != null && context > tier.threshold ? tier : undefined;
}

export function createMultiProviderPricingContext(
	options: AdapterOptions,
	context: AdapterContext,
) {
	const pricing = createAgentPricingContext(
		context,
		() =>
			new LiteLLMPricingFetcher({
				offline: options.offline === true,
				logger: context.progress?.pricingLogger ?? logger,
				offlineLoader: loadOfflinePricing,
			}),
	);
	type Rates = { model: string; row: LiteLLMModelPricing | null };
	const rates = new Map<string, Rates>();

	function calculate(
		{ model, row }: Rates,
		tokens: RequestTokens,
		timestamp: Date | string,
		aggregate: boolean,
		provider?: string,
	) {
		if (aggregate) return row == null ? undefined : flatCost(tokens, row);
		const context =
			tokens.input_tokens + tokens.cache_creation_input_tokens + tokens.cache_read_input_tokens;
		const rate = scheduledRate(model, timestamp, context, provider);
		if (rate != null) return flatCost(tokens, rate);
		if (row == null) return undefined;
		const standard = () =>
			pricing.fetcher.calculateCostFromPricing(tokens, row, { modelName: model });
		if (context <= 32_000) return standard();
		return longContext(model, row, context).then((tier) =>
			tier == null ? standard() : flatCost(tokens, tier),
		);
	}

	return {
		dispose: pricing.dispose,
		cost(
			name: string,
			tokens: RequestTokens,
			timestamp: Date | string,
			aggregate = false,
			provider?: string,
		) {
			const cached = rates.get(name);
			if (cached != null) return calculate(cached, tokens, timestamp, aggregate, provider);
			const key = name.trim().toLowerCase();
			const model = canonicalModel(key);
			return lookup(pricing.fetcher, key, model).then((row) => {
				const resolved = { model, row };
				rates.set(name, resolved);
				return calculate(resolved, tokens, timestamp, aggregate, provider);
			});
		},
	};
}

export type MultiProviderPricing = ReturnType<typeof createMultiProviderPricingContext>;
