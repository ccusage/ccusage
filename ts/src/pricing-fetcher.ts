import { LiteLLMPricingFetcher } from '@ccusage/internal/pricing';
import { Result } from '@praha/byethrow';
import { logger } from './logger.ts';
import { prefetchClaudePricing } from './macro.ts';

export const CLAUDE_PROVIDER_PREFIXES = [
	'anthropic/',
	'claude-3-5-',
	'claude-3-',
	'claude-',
	'openrouter/openai/',
];

const PREFETCHED_CLAUDE_PRICING = prefetchClaudePricing();

export class PricingFetcher extends LiteLLMPricingFetcher {
	constructor(offline = false) {
		super({
			offline,
			offlineLoader: async () => PREFETCHED_CLAUDE_PRICING,
			logger,
			providerPrefixes: CLAUDE_PROVIDER_PREFIXES,
		});
	}
}

if (import.meta.vitest != null) {
	describe('PricingFetcher', () => {
		it('loads offline pricing when offline flag is true', async () => {
			using fetcher = new PricingFetcher(true);
			const pricing = await Result.unwrap(fetcher.fetchModelPricing());
			expect(pricing.size).toBeGreaterThan(0);
		});

		it.each([
			['us.anthropic.claude-sonnet-4-5-20250929-v1:0', 190_000, 0.1782],
			['us.anthropic.claude-sonnet-4-5-20250929-v1:0', 290_000, 0.38115],
			['bedrock/eu.anthropic.claude-sonnet-4-5-20250929-v1:0', 290_000, 0.38115],
			['au.anthropic.claude-sonnet-4-5-20250929-v1:0', 290_000, 0.38115],
			['jp.anthropic.claude-sonnet-4-5-20250929-v1:0', 290_000, 0.38115],
			['us-gov.anthropic.claude-sonnet-4-5-20250929-v1:0', 290_000, 0.4158],
			['global.anthropic.claude-sonnet-4-5-20250929-v1:0', 290_000, 0.3465],
			['us.anthropic.claude-sonnet-4-5-20250929-v1:0-thinking', 290_000, 0.38115],
			['us.anthropic.claude-sonnet-4-5-20250929-v2:1', 290_000, 0.3465],
			['us.anthropic.claude-haiku-5-5', 290_000, 0.0352],
			['us-gov.anthropic.claude-haiku-5-5', 290_000, 0.00768],
			['apac.anthropic.claude-haiku-5-5', 290_000, 0.00704],
			['jp.anthropic.claude-haiku-5-5', 290_000, 0.0352],
			['claude-sonnet-4-5-thinking', 290_000, 0.3465],
			['claude-sonnet-4-5-20250929-high', 290_000, 0.3465],
			['claude-sonnet-4-5[1m]', 290_000, 0.3465],
			['claude-3-5-sonnet-20241022-v2:0', 290_000, 0.192],
		] as const)(
			'uses the request tier for %s with %d cached tokens',
			async (model, cached, expected) => {
				using fetcher = new PricingFetcher(true);
				const cost = await Result.unwrap(
					fetcher.calculateCostFromTokens(
						{ input_tokens: 10_000, output_tokens: 5_000, cache_read_input_tokens: cached },
						model,
					),
				);
				expect(cost).toBeCloseTo(expected, 10);
			},
		);

		it.each([
			['claude-sonnet-4-5', 200_000, 6e-6, 22.5e-6, 7.5e-6, 0.6e-6],
			['claude-sonnet-4-5-20250929', 200_000, 6e-6, 22.5e-6, 7.5e-6, 0.6e-6],
			['anthropic.claude-haiku-5-5', 100_000, 0.5e-6, 2.5e-6, 0.625e-6, 0.05e-6],
			['us.anthropic.claude-haiku-5-5', 100_000, 0.55e-6, 2.75e-6, 0.6875e-6, 0.055e-6],
		] as const)(
			'exposes the same long-context prices used for %s',
			async (model, threshold, input, output, create, read) => {
				using fetcher = new PricingFetcher(true);
				const row = await Result.unwrap(fetcher.getModelPricing(model));
				expect(row?.long_context).toEqual({
					threshold,
					input_cost_per_token: input,
					output_cost_per_token: output,
					cache_creation_input_token_cost: create,
					cache_read_input_token_cost: read,
				});
			},
		);

		it('excludes output tokens from the context threshold even with a large output', async () => {
			using fetcher = new PricingFetcher(true);
			const cost = await Result.unwrap(
				fetcher.calculateCostFromTokens(
					{ input_tokens: 10_000, output_tokens: 250_000, cache_read_input_tokens: 190_000 },
					'us.anthropic.claude-sonnet-4-5-20250929-v1:0',
				),
			);
			expect(cost).toBeCloseTo(4.2207, 10);
		});

		it('includes both cache write durations in the regional whole-request tier', async () => {
			using fetcher = new PricingFetcher(true);
			const row = await Result.unwrap(
				fetcher.getModelPricing('us.anthropic.claude-sonnet-4-5-20250929-v1:0'),
			);
			expect(row).not.toBeNull();
			const cost = fetcher.calculateCostFromPricing(
				{
					input_tokens: 10_000,
					output_tokens: 5_000,
					cache_read_input_tokens: 195_000,
					cache_creation_input_tokens: 5_500,
					cache_creation_1h_tokens: 1_550,
				},
				row!,
				{ modelName: 'us.anthropic.claude-sonnet-4-5-20250929-v1:0' },
			);
			expect(cost).toBeCloseTo(0.3714975, 10);
		});

		it('derives a missing one-hour cache price from the host input rate', async () => {
			using fetcher = new PricingFetcher(true);
			const row = await Result.unwrap(
				fetcher.getModelPricing('anthropic.claude-3-5-sonnet-20241022-v2:0'),
			);
			expect(row).not.toBeNull();
			expect(
				fetcher.calculateCostFromPricing(
					{
						input_tokens: 0,
						output_tokens: 0,
						cache_creation_input_tokens: 1000,
						cache_creation_1h_tokens: 1000,
					},
					row!,
					{ modelName: 'anthropic.claude-3-5-sonnet-20241022-v2:0' },
				),
			).toBeCloseTo(0.006, 10);
		});

		it('uses the host input rate for missing cache prices on older Claude rows', async () => {
			using fetcher = new PricingFetcher(true);
			const cost = await Result.unwrap(
				fetcher.calculateCostFromTokens(
					{
						input_tokens: 10_000,
						output_tokens: 5_000,
						cache_read_input_tokens: 1_500,
						cache_creation_input_tokens: 1_000,
					},
					'anthropic.claude-instant-v1',
				),
			);
			expect(cost).toBeCloseTo(0.02112, 10);
		});

		it('treats a Claude alias without token rates as missing pricing', async () => {
			using fetcher = new PricingFetcher(true);
			expect(await Result.unwrap(fetcher.getModelPricing('claude-sonnet-latest'))).toBeNull();
		});

		it('calculates cost for Claude model tokens', async () => {
			using fetcher = new PricingFetcher(true);
			const pricing = await Result.unwrap(fetcher.getModelPricing('claude-sonnet-4-20250514'));
			const cost = fetcher.calculateCostFromPricing(
				{
					input_tokens: 1000,
					output_tokens: 500,
					cache_read_input_tokens: 300,
				},
				pricing!,
			);

			expect(cost).toBeGreaterThan(0);
		});
	});
}
