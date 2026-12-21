import type { LiteLLMModelPricing } from './pricing.ts';
import { normalisePricingKey } from './speed.ts';

type TokenRates = { input: number; output: number; cache_read?: number; cache_write?: number };
type ModelCost = TokenRates & { tiers?: (TokenRates & { tier: { type: string; size: number } })[] };

export function perMillion(cost: TokenRates): LiteLLMModelPricing {
	return {
		input_cost_per_token: cost.input / 1e6,
		output_cost_per_token: cost.output / 1e6,
		cache_read_input_token_cost: cost.cache_read == null ? undefined : cost.cache_read / 1e6,
		cache_creation_input_token_cost: cost.cache_write == null ? undefined : cost.cache_write / 1e6,
	};
}

export function withCacheRates(model: string, row: LiteLLMModelPricing): LiteLLMModelPricing {
	const input = row.input_cost_per_token ?? 0;
	const atInputRate =
		/^(?:gpt-(?!5[.-][6-9]|6)|o[134](?:$|-)|codex-|gemini-|grok-|glm-|deepseek-|qwen|minimax-m|mistral-|devstral-|codestral-|ministral-|magistral-|pixtral-|nova-|kimi-k3)/.test(
			model,
		);
	const read = model.startsWith('deepseek-')
		? 0.02
		: /^(?:gemini-4|gpt-6[.-][12])/.test(model)
			? 0.05
			: /^(?:glm-|qwen|minimax-m)/.test(model)
				? 0.2
				: /^(?:grok-|nova-)/.test(model)
					? 0.25
					: 0.1;
	return {
		...row,
		cache_creation_input_token_cost:
			row.cache_creation_input_token_cost ?? input * (atInputRate ? 1 : 1.25),
		cache_read_input_token_cost: row.cache_read_input_token_cost ?? input * read,
	};
}

type SecondaryCatalogue = Record<string, { cost: ModelCost; exactOnly?: boolean }>;
let catalogue: Map<string, SecondaryCatalogue[string]> | undefined;

const keyIndexes = new WeakMap<ReadonlyMap<string, unknown>, Map<string, string>>();

export function catalogueRate<T>(prices: ReadonlyMap<string, T>, key: string): T | undefined {
	const direct = prices.get(key);
	if (direct != null) return direct;
	let index = keyIndexes.get(prices);
	if (index == null) {
		index = new Map();
		for (const name of prices.keys()) index.set(normalisePricingKey(name), name);
		keyIndexes.set(prices, index);
	}
	const name = index.get(normalisePricingKey(key));
	return name == null ? undefined : prices.get(name);
}

export async function secondaryCatalogue(): Promise<
	ReadonlyMap<string, SecondaryCatalogue[string]>
> {
	if (catalogue == null) {
		const { default: data } = await import(
			'../../../rust/crates/ccusage-pricing-snapshots/src/models-dev-pricing.json',
			{ with: { type: 'text' } }
		);
		const rows =
			typeof data === 'string'
				? (JSON.parse(data) as SecondaryCatalogue)
				: (data as SecondaryCatalogue);
		catalogue = new Map(Object.entries(rows));
	}
	return catalogue;
}

export async function secondaryPricing(
	model: string,
	allowProvider = false,
): Promise<ModelCost | undefined> {
	const catalogue = await secondaryCatalogue();
	const row = catalogueRate(catalogue, model);
	if (row != null || !allowProvider || model.includes('/')) return row?.cost;
	const providerRow = catalogue.get(`openai/${model}`);
	return providerRow?.exactOnly ? undefined : providerRow?.cost;
}

function matchesRate(perToken: number | undefined, ratePerMillion: number): boolean {
	return perToken != null && Math.abs(perToken - ratePerMillion / 1e6) < Number.EPSILON;
}

export async function contextTier(model: string, base?: LiteLLMModelPricing) {
	const cost = await secondaryPricing(model);
	if (cost == null) return undefined;
	// A reseller can list the same model ID with a different tariff.
	if (
		base != null &&
		(!matchesRate(base.input_cost_per_token, cost.input) ||
			!matchesRate(base.output_cost_per_token, cost.output))
	)
		return undefined;
	const tier = cost.tiers
		?.filter(({ tier }) => tier.type === 'context' && tier.size > 0)
		.sort((a, b) => a.tier.size - b.tier.size)[0];
	if (tier == null) return undefined;
	const bare = model.slice(model.lastIndexOf('/') + 1);
	return { ...withCacheRates(bare, perMillion(tier)), threshold: tier.tier.size };
}

if (import.meta.vitest != null) {
	it('uses a secondary context tier only when both base rates match', async () => {
		const name = 'us.anthropic.claude-haiku-5-5';
		const row = { input_cost_per_token: 0.11e-6, output_cost_per_token: 0.55e-6 };
		expect((await contextTier(name, row))?.threshold).toBe(100_000);
		expect(await contextTier(name, { ...row, input_cost_per_token: 0.1e-6 })).toBeUndefined();
		expect(await contextTier(name, { ...row, output_cost_per_token: 0.5e-6 })).toBeUndefined();
	});
}
