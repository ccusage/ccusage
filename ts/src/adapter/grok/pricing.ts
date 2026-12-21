import type { LiteLLMModelPricing, LiteLLMPricingFetcher } from '@ccusage/internal/pricing';
import { Result } from '@praha/byethrow';
import { catalogueRate, perMillion, secondaryCatalogue } from '../../internal/model-catalogue.ts';
import grokPricing from '../../generated/grok-pricing.json' with { type: 'json' };
import { scheduledRate } from '../price-schedules.ts';

const builtInRates: Record<string, LiteLLMModelPricing> = {
	'grok-4.3': {
		...grokPricing['xai/grok-4.3'],
		cache_read_input_token_cost: 0.125e-6,
		cache_creation_input_token_cost_above_200k_tokens: 3.125e-6,
	},
	'grok-4.7-fast': {
		input_cost_per_token: 4e-6,
		output_cost_per_token: 12e-6,
		cache_creation_input_token_cost: 4e-6,
		cache_read_input_token_cost: 1e-6,
		input_cost_per_token_above_200k_tokens: 6e-6,
		output_cost_per_token_above_200k_tokens: 18e-6,
		cache_creation_input_token_cost_above_200k_tokens: 6e-6,
		cache_read_input_token_cost_above_200k_tokens: 1.5e-6,
	},
};

export function loadOfflineGrokPricing(): Promise<Record<string, LiteLLMModelPricing>> {
	const rates = { ...builtInRates };
	for (const [name, row] of Object.entries(grokPricing)) {
		if ('input_cost_per_token' in row && 'output_cost_per_token' in row) rates[name] = row;
	}
	return Promise.resolve(rates);
}

function grokModelName(model: string): string {
	return model.endsWith('-build-fast')
		? `${model.slice(0, -'-build-fast'.length)}-fast`
		: model.endsWith('-build')
			? model.slice(0, -'-build'.length)
			: model;
}

export function scheduledGrokRate(
	model: string,
	timestamp: number,
): LiteLLMModelPricing | undefined {
	model = model.trim();
	const providerEnd = model.indexOf('/');
	const provider = providerEnd < 0 ? 'xai' : model.slice(0, providerEnd);
	// Turn totals span multiple requests, so they cannot establish a long-context tier.
	return scheduledRate(grokModelName(model), timestamp, 0, provider);
}

type Catalogue = ReadonlyMap<string, LiteLLMModelPricing>;

function hasTokenRates(row: LiteLLMModelPricing | undefined): row is LiteLLMModelPricing {
	return row?.input_cost_per_token != null && row.output_cost_per_token != null;
}

function listedRate(prices: Catalogue, name: string): LiteLLMModelPricing | undefined {
	const row = catalogueRate(prices, name);
	if (hasTokenRates(row)) return row;
	return Object.hasOwn(builtInRates, name) ? builtInRates[name] : undefined;
}

function candidates(model: string): string[] {
	return [model, `xai/${model}`, `x-ai/${model}`];
}

function* qualifiedNames(name: string) {
	yield name;
	for (const match of name.matchAll(/\/|[.:@](?=grok-)/g)) {
		yield name.slice(match.index + 1);
	}
}

// Strip only price-neutral suffixes. A partial date or a new product variant may carry its own price.
const neutralSuffix =
	/(?:\[[^\]]*\]|[-._:@](?:\d{8}|\d{4}-\d{2}-\d{2}|v\d+:\d+|minimal|low|medium|high|xhigh|extra-low|extra-high|latest|default|beta|non-reasoning|reasoning))$/;

function* neutralNames(name: string) {
	let base = name;
	while (true) {
		const suffix = neutralSuffix.exec(base);
		if (suffix == null) return;
		base = base.slice(0, suffix.index);
		yield* qualifiedNames(base);
	}
}

export async function resolveGrokPricing(
	rawModel: string,
	fetcher: LiteLLMPricingFetcher,
): Promise<LiteLLMModelPricing | null> {
	const raw = rawModel.trim();
	if (raw === '') return null;
	const prices = await Result.unwrap(fetcher.fetchModelPricing());
	const name = grokModelName(raw);
	const names = candidates(name);
	for (const id of raw === name ? names : [...candidates(raw), ...names]) {
		const row = listedRate(prices, id);
		if (row != null) return row;
	}

	if (name.includes('/')) {
		for (const id of qualifiedNames(name)) {
			if (id === name) continue;
			const row = listedRate(prices, id) ?? listedRate(prices, `xai/${id}`);
			if (row != null) return row;
		}
	}
	const secondary = await secondaryCatalogue();
	for (const id of names) {
		for (const key of qualifiedNames(id)) {
			const row = catalogueRate(secondary, key);
			if (row != null) return perMillion(row.cost);
		}
	}

	for (const id of names) {
		const keys = Array.from(neutralNames(id));
		for (const key of keys) {
			const row = listedRate(prices, key);
			if (row != null) return row;
		}
		for (const key of keys) {
			const row = catalogueRate(secondary, key);
			if (row != null) return perMillion(row.cost);
		}
	}

	const suffix = `/${name}`;
	for (const [key, rate] of prices) {
		if (key.endsWith(suffix) && hasTokenRates(rate)) return rate;
	}
	for (const [key, row] of secondary) {
		if (key.endsWith(suffix) && !row.exactOnly) return perMillion(row.cost);
	}
	return null;
}

export function calculateGrokCost(
	entry: {
		model: string;
		inputTokens: number;
		outputTokens: number;
		cacheCreationTokens: number;
		cacheReadTokens: number;
	},
	pricing: LiteLLMModelPricing,
): number {
	const inputRate = pricing.input_cost_per_token ?? 0;
	const outputRate = pricing.output_cost_per_token ?? 0;
	const isGrok = entry.model.includes('grok');
	const cacheReadRate = pricing.cache_read_input_token_cost ?? inputRate * 0.25;
	const cacheCreationRate =
		pricing.cache_creation_input_token_cost ?? inputRate * (isGrok ? 1 : 1.25);
	return (
		entry.inputTokens * inputRate +
		entry.outputTokens * outputRate +
		entry.cacheCreationTokens * cacheCreationRate +
		entry.cacheReadTokens * cacheReadRate
	);
}

if (import.meta.vitest != null) {
	const { LiteLLMPricingFetcher: PricingFetcher } = await import('@ccusage/internal/pricing');

	describe('resolveGrokPricing', () => {
		it.each(['grok-4.7-build-fast', 'xai/grok-4.7-build-fast', 'x-ai/grok-4.7-build-fast'])(
			'keeps the fast rate for %s when only the normalised name is listed',
			async (model) => {
				using fetcher = new PricingFetcher({
					offline: true,
					offlineLoader: loadOfflineGrokPricing,
				});
				const price = await resolveGrokPricing(model, fetcher);
				expect(price?.input_cost_per_token).toBe(4e-6);
				expect(price?.output_cost_per_token).toBe(12e-6);
			},
		);

		it('keeps built-in rates across a pricing refresh without replacing a live price', async () => {
			const refreshed = {
				...grokPricing,
				'grok-4.5': { input_cost_per_token: 8e-6, output_cost_per_token: 9e-6 },
			};
			const fetchSpy = vi.spyOn(globalThis, 'fetch').mockResolvedValue(Response.json(refreshed));
			try {
				using fetcher = new PricingFetcher();
				const fast = await resolveGrokPricing('grok-4.7-build-fast', fetcher);
				const base = await resolveGrokPricing('grok-4.3-build', fetcher);
				const live = await resolveGrokPricing('grok-4.5', fetcher);
				expect(fast?.input_cost_per_token).toBe(4e-6);
				expect(fast?.output_cost_per_token).toBe(12e-6);
				expect(base?.cache_read_input_token_cost).toBe(0.125e-6);
				expect(live?.input_cost_per_token).toBe(8e-6);
				expect(fetchSpy).toHaveBeenCalledTimes(1);
			} finally {
				fetchSpy.mockRestore();
			}
		});

		it.each([
			['openrouter/xai/grok-3-mini', 0.3],
			['openrouter/xai/grok-code-fast-1', 1],
			['azure_ai/grok-code-fast-1', 1],
			['grok-4.7-reasoning', 2],
			['grok-4.7-non-reasoning', 2],
			['grok-4.5-20250901', 2],
			['grok-4.7-fast-2026-04-01', 4],
			['grok-code-fast-1-reasoning', 0.2],
			['xai/grok-code-fast-1-reasoning', 1],
			['grok-4.1-fast', 0.2],
			['grok-4.2-fast', 2],
			['openrouter/x-ai/grok-4.1-fast', 0.2],
			['grok-latest', 2],
			['x-ai/grok-latest', 2],
			['openrouter/x-ai/grok-latest', 2],
			['grok-latest-high', 2],
			['xai/grok-4.1-fast-reasoning', 0.2],
		] as const)('resolves the applicable token rates for %s', async (model, input) => {
			using fetcher = new PricingFetcher({ offline: true, offlineLoader: loadOfflineGrokPricing });
			expect((await resolveGrokPricing(model, fetcher))?.input_cost_per_token).toBe(input / 1e6);
		});

		it.each(['xai/grok-latest', 'chat-grok-4.7', 'grok-4.7-fast-2026', 'grok-4.7-build-preview'])(
			'does not infer a token price from an incomplete or unrelated listing for %s',
			async (model) => {
				using fetcher = new PricingFetcher({
					offline: true,
					offlineLoader: loadOfflineGrokPricing,
				});
				expect(await resolveGrokPricing(model, fetcher)).toBeNull();
			},
		);

		it('trims the model before selecting the event-time schedule', () => {
			expect(
				scheduledGrokRate(' grok-code-fast-1 ', Date.UTC(2026, 3, 1))?.input_cost_per_token,
			).toBe(0.2 / 1e6);
		});

		it('keeps the listed provider rate separate from the default Grok rate', async () => {
			using fetcher = new PricingFetcher({ offline: true, offlineLoader: loadOfflineGrokPricing });
			const bare = await resolveGrokPricing('grok-4.3-build', fetcher);
			const qualified = await resolveGrokPricing('xai/grok-4.3-build', fetcher);
			expect(bare?.cache_read_input_token_cost).toBe(0.125e-6);
			expect(qualified?.cache_read_input_token_cost).toBe(0.2e-6);
			const neutral = await resolveGrokPricing('x-ai/grok-4.3-reasoning', fetcher);
			expect(neutral?.cache_read_input_token_cost).toBe(0.125e-6);
		});

		it('does not bill a different model for an unknown variant', async () => {
			using fetcher = new PricingFetcher({ offline: true, offlineLoader: loadOfflineGrokPricing });
			expect(await resolveGrokPricing('grok-4.7-preview-unknown', fetcher)).toBeNull();
		});

		it('resolves a known model that is only listed in the secondary catalogue', async () => {
			using fetcher = new PricingFetcher({ offline: true, offlineLoader: loadOfflineGrokPricing });
			expect((await resolveGrokPricing('grok-3-mini', fetcher))?.input_cost_per_token).toBe(0.3e-6);
		});

		it('matches a full provider path segment after stripping the build suffix', async () => {
			using fetcher = new PricingFetcher({
				offline: true,
				offlineLoader: async () => ({
					'grok-future-build-preview': { input_cost_per_token: 9e-6, output_cost_per_token: 2e-6 },
					'azure_ai/grok-future': { input_cost_per_token: 1e-6, output_cost_per_token: 2e-6 },
				}),
			});
			expect((await resolveGrokPricing('grok-future-build', fetcher))?.input_cost_per_token).toBe(
				1e-6,
			);
		});

		it('uses the event time when a price changes within a session', () => {
			const model = 'grok-code-fast-1-build';
			expect(scheduledGrokRate(model, Date.UTC(2026, 3, 1))?.input_cost_per_token).toBe(0.2 / 1e6);
			expect(scheduledGrokRate(model, Date.UTC(2026, 7, 1))?.input_cost_per_token).toBe(1e-6);
		});

		it('prefers an exact build rate to a normalised price', async () => {
			using fetcher = new PricingFetcher({
				offline: true,
				offlineLoader: async () => ({
					'xai/grok-4.7': { input_cost_per_token: 1e-6, output_cost_per_token: 2e-6 },
					'xai/grok-4.7-fast': { input_cost_per_token: 2e-6, output_cost_per_token: 2e-6 },
					'x-ai/grok-4.7-build-fast': { input_cost_per_token: 3e-6, output_cost_per_token: 2e-6 },
				}),
			});
			const price = await resolveGrokPricing('grok-4.7-build-fast', fetcher);
			expect(price?.input_cost_per_token).toBe(3e-6);
		});
	});
}
