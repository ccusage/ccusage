import type { MultiProviderPricing } from '../pricing.ts';
import type { AmpUsageEvent } from './schema.ts';
import { LiteLLMPricingFetcher } from '@ccusage/internal/pricing';
import { createMultiProviderPricingContext } from '../pricing.ts';
import { defineAgentLogLoader, withUsageCost } from '../shared.ts';
import { loadAmpUsageEvents } from './parser.ts';
import { detectAmpThreadFiles } from './paths.ts';

export async function detectAmp(): Promise<boolean> {
	return detectAmpThreadFiles();
}

export const loadAmpRows = defineAgentLogLoader<AmpUsageEvent, MultiProviderPricing>({
	agent: 'amp',
	loadEntries: async () => loadAmpUsageEvents(),
	prepare: createMultiProviderPricingContext,
	disposePrepared: (pricing) => pricing.dispose(),
	getTimestamp: (entry) => entry.timestamp,
	getSessionId: (entry) => entry.threadId,
	getModels: (entry) => [entry.model],
	getUsage: (entry, pricing, { mode }) => {
		const { inputTokens, outputTokens, cacheCreationInputTokens, cacheReadInputTokens } = entry;
		const billable = inputTokens + outputTokens + cacheCreationInputTokens + cacheReadInputTokens;
		const price =
			mode === 'display' || billable === 0
				? 0
				: pricing.cost(
						entry.model,
						{
							input_tokens: inputTokens,
							output_tokens: outputTokens,
							cache_creation_input_tokens: cacheCreationInputTokens,
							cache_read_input_tokens: cacheReadInputTokens,
						},
						entry.timestamp,
					);
		return withUsageCost(price, (cost) => ({
			inputTokens,
			outputTokens,
			cacheCreationTokens: cacheCreationInputTokens,
			cacheReadTokens: cacheReadInputTokens,
			totalTokens: entry.totalTokens,
			totalCost: cost ?? 0,
			missingPricing: cost == null,
		}));
	},
	getMetadata: (entries) => {
		let credits: number | undefined;
		for (const entry of entries) {
			if (entry.credits != null) credits = (credits ?? 0) + entry.credits;
		}
		return credits == null ? undefined : { credits };
	},
});

if (import.meta.vitest != null) {
	const { createFixture } = await import('fs-fixture');

	describe('loadAmpRows', () => {
		afterEach(() => {
			vi.unstubAllEnvs();
		});

		it('aggregates Amp thread usage into daily rows', async () => {
			await using fixture = await createFixture({
				threads: {
					'thread.json': JSON.stringify({
						id: 'thread-a',
						messages: [
							{
								role: 'assistant',
								messageId: 2,
								usage: {
									cacheCreationInputTokens: 20,
									cacheReadInputTokens: 10,
								},
							},
						],
						usageLedger: {
							events: [
								{
									timestamp: '2026-05-01T01:02:03.000Z',
									model: 'claude-sonnet-4-20250514',
									credits: 1.25,
									tokens: {
										input: 100,
										output: 50,
									},
									toMessageId: 2,
								},
							],
						},
					}),
				},
			});
			vi.stubEnv('AMP_DATA_DIR', fixture.path);

			await expect(
				loadAmpRows(
					'daily',
					{ offline: true, timezone: 'UTC' },
					{
						pricingFetcher: new LiteLLMPricingFetcher({
							offline: true,
							offlineLoader: async () => ({
								'claude-sonnet-4-20250514': {
									input_cost_per_token: 1e-6,
									output_cost_per_token: 2e-6,
									cache_creation_input_token_cost: 3e-6,
									cache_read_input_token_cost: 1e-7,
								},
							}),
						}),
					},
				),
			).resolves.toMatchObject([
				{
					period: '2026-05-01',
					agent: 'amp',
					modelsUsed: ['claude-sonnet-4-20250514'],
					inputTokens: 100,
					outputTokens: 50,
					cacheCreationTokens: 20,
					cacheReadTokens: 10,
					totalTokens: 180,
					metadata: { credits: 1.25 },
				},
			]);
		});
	});
}
