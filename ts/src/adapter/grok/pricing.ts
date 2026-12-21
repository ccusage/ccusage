import type { LiteLLMModelPricing, LiteLLMPricingFetcher } from '@ccusage/internal/pricing';
import { Result } from '@praha/byethrow';
import { catalogueRate, perMillion, secondaryPricing } from '../../internal/model-catalogue.ts';
import grokPricing from '../../generated/grok-pricing.json' with { type: 'json' };
import { scheduledRate } from '../price-schedules.ts';

export function loadOfflineGrokPricing(): Promise<Record<string, LiteLLMModelPricing>> {
	// Match the CLI's built-in xAI rates for turn totals without recorded cost ticks.
	return Promise.resolve({
		...(grokPricing as Record<string, LiteLLMModelPricing>),
		'grok-4.3': {
			...grokPricing['xai/grok-4.3'],
			cache_read_input_token_cost: 0.125e-6,
			cache_creation_input_token_cost_above_200k_tokens: 3.125e-6,
		},
		'xai/grok-4.7-fast': {
			input_cost_per_token: 4e-6,
			output_cost_per_token: 12e-6,
			cache_creation_input_token_cost: 4e-6,
			cache_read_input_token_cost: 1e-6,
			input_cost_per_token_above_200k_tokens: 6e-6,
			output_cost_per_token_above_200k_tokens: 18e-6,
			cache_creation_input_token_cost_above_200k_tokens: 6e-6,
			cache_read_input_token_cost_above_200k_tokens: 1.5e-6,
		},
	});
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
	const providerEnd = model.indexOf('/');
	const provider = providerEnd < 0 ? 'xai' : model.slice(0, providerEnd);
	// Turn totals span multiple requests, so they cannot establish a long-context tier.
	return scheduledRate(grokModelName(model), timestamp, 0, provider);
}

function exactGrokRate(
	prices: ReadonlyMap<string, LiteLLMModelPricing>,
	name: string,
): LiteLLMModelPricing | undefined {
	return (
		catalogueRate(prices, name) ??
		catalogueRate(prices, `xai/${name}`) ??
		catalogueRate(prices, `x-ai/${name}`)
	);
}

export async function resolveGrokPricing(
	rawModel: string,
	fetcher: LiteLLMPricingFetcher,
): Promise<LiteLLMModelPricing | null> {
	const raw = rawModel.trim();
	if (raw === '') return null;
	const result = await fetcher.fetchModelPricing();
	if (Result.isFailure(result)) throw result.error;
	const prices = result.value;
	const name = grokModelName(raw);
	if (raw !== name) {
		const buildPrice = exactGrokRate(prices, raw);
		if (buildPrice != null) return buildPrice;
	}
	const bare = name.replace(/^x-?ai\//, '');
	const listed =
		(bare === name ? undefined : catalogueRate(prices, name)) ?? exactGrokRate(prices, bare);
	if (listed != null) return listed;

	const fallback =
		(await secondaryPricing(name)) ?? (bare !== name ? await secondaryPricing(bare) : undefined);
	if (fallback != null) return perMillion(fallback);
	const suffix = `/${bare}`;
	for (const [key, rate] of prices) {
		if (key.endsWith(suffix)) return rate;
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

		it('keeps the listed provider rate separate from the default Grok rate', async () => {
			using fetcher = new PricingFetcher({ offline: true, offlineLoader: loadOfflineGrokPricing });
			const bare = await resolveGrokPricing('grok-4.3-build', fetcher);
			const qualified = await resolveGrokPricing('xai/grok-4.3-build', fetcher);
			expect(bare?.cache_read_input_token_cost).toBe(0.125e-6);
			expect(qualified?.cache_read_input_token_cost).toBe(0.2e-6);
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
					'grok-future-build-preview': { input_cost_per_token: 9e-6 },
					'azure_ai/grok-future': { input_cost_per_token: 1e-6 },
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
					'xai/grok-4.7': { input_cost_per_token: 1e-6 },
					'xai/grok-4.7-fast': { input_cost_per_token: 2e-6 },
					'x-ai/grok-4.7-build-fast': { input_cost_per_token: 3e-6 },
				}),
			});
			const price = await resolveGrokPricing('grok-4.7-build-fast', fetcher);
			expect(price?.input_cost_per_token).toBe(3e-6);
		});
	});
}
