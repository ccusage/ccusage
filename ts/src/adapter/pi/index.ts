import type { MultiProviderPricing } from '../pricing.ts';
import type { PiUsageEntry } from './schema.ts';
import type { AdapterContext, AdapterOptions, AgentUsageRow, ReportKind } from '../types.ts';
import { hasFileRecursive } from '@ccusage/internal/fs';
import { createFixture } from 'fs-fixture';
import { createMultiProviderPricingContext } from '../pricing.ts';
import { defineAgentLogLoader } from '../shared.ts';
import { loadPiUsageEntries } from './parser.ts';
import { getPiAgentPaths } from './paths.ts';

async function hasFiles(root: string, extension: `.${string}`): Promise<boolean> {
	return hasFileRecursive(root, { extension });
}

export async function detectPi(piPath?: string): Promise<boolean> {
	const results = await Promise.all(
		getPiAgentPaths(piPath).map(async (sessionsPath) => hasFiles(sessionsPath, '.jsonl')),
	);
	return results.some(Boolean);
}

async function calculatePiCost(
	entry: PiUsageEntry,
	pricing: MultiProviderPricing,
): Promise<number | undefined> {
	return pricing.cost(
		entry.model ?? 'unknown',
		{
			input_tokens: entry.inputTokens,
			output_tokens: entry.outputTokens,
			cache_creation_input_tokens: entry.cacheCreationTokens,
			cache_read_input_tokens: entry.cacheReadTokens,
		},
		entry.timestamp,
	);
}

const loadPiRowsFromLogs = defineAgentLogLoader<PiUsageEntry, MultiProviderPricing>({
	prepare: createMultiProviderPricingContext,
	disposePrepared: (pricing) => pricing.dispose(),
	agent: 'pi',
	loadEntries: async (options: AdapterOptions) => loadPiUsageEntries(options.piPath),
	getTimestamp: (entry) => entry.timestamp,
	getSessionId: (entry) => entry.sessionId,
	getModels: (entry) => [entry.model == null ? 'unknown' : `[pi] ${entry.model}`],
	getUsage: async (entry, pricing, { mode = 'auto' }) => {
		const storedCost =
			mode === 'auto' && entry.cost != null && entry.cost >= 0 ? entry.cost : undefined;
		const cost =
			mode === 'display'
				? (entry.cost ?? 0)
				: (storedCost ?? (await calculatePiCost(entry, pricing)));
		return {
			inputTokens: entry.inputTokens,
			outputTokens: entry.outputTokens,
			cacheCreationTokens: entry.cacheCreationTokens,
			cacheReadTokens: entry.cacheReadTokens,
			totalTokens: entry.tokenTotal,
			totalCost: cost ?? 0,
			missingPricing: cost == null,
			storedCost,
		};
	},
	getMetadata: (entries, kind) => {
		if (kind !== 'session') {
			return undefined;
		}
		let firstActivity = entries[0]!.timestamp;
		let lastActivity = firstActivity;
		for (const { timestamp } of entries) {
			if (timestamp < firstActivity) firstActivity = timestamp;
			if (timestamp > lastActivity) lastActivity = timestamp;
		}
		return {
			firstActivity,
			lastActivity,
			projectPath: entries[0]?.project,
		};
	},
});

export async function loadPiRows(
	kind: ReportKind,
	options: AdapterOptions,
	context: AdapterContext = {},
): Promise<AgentUsageRow[]> {
	return loadPiRowsFromLogs(kind, options, context);
}

if (import.meta.vitest != null) {
	describe('pi adapter rows', () => {
		it('detects only the selected session directory when a Pi path is supplied', async () => {
			await using fixture = await createFixture({ selected: { 'pi.jsonl': '{}' }, empty: {} });
			await expect(detectPi(fixture.getPath('selected'))).resolves.toBe(true);
			await expect(detectPi(fixture.getPath('empty'))).resolves.toBe(false);
		});

		it('loads pi-agent JSONL usage into daily rows', async () => {
			await using fixture = await createFixture({
				sessions: {
					project: {
						'session-id.jsonl': `${JSON.stringify({
							type: 'message',
							timestamp: '2026-04-22T01:02:03.000Z',
							message: {
								role: 'assistant',
								model: 'gpt-5.4',
								usage: {
									input: 100,
									output: 50,
									cacheRead: 10,
									cacheWrite: 20,
									totalTokens: 180,
									cost: { total: 0.05 },
								},
							},
						})}\n`,
					},
				},
			});

			await expect(
				loadPiRows('daily', {
					piPath: fixture.getPath('sessions'),
					offline: true,
					timezone: 'UTC',
				}),
			).resolves.toMatchObject([
				{
					period: '2026-04-22',
					agent: 'pi',
					modelsUsed: ['[pi] gpt-5.4'],
					inputTokens: 100,
					outputTokens: 50,
					cacheCreationTokens: 20,
					cacheReadTokens: 10,
					totalTokens: 180,
					totalCost: 0.05,
				},
			]);
		});

		it('loads pi-agent JSONL usage into session rows', async () => {
			await using fixture = await createFixture({
				sessions: {
					project: {
						'session-id.jsonl': `${JSON.stringify({
							type: 'message',
							timestamp: '2026-04-22T01:02:03.000Z',
							message: {
								role: 'assistant',
								model: 'gpt-5.4',
								usage: {
									input: 100,
									output: 50,
								},
							},
						})}\n`,
					},
				},
			});

			await expect(
				loadPiRows('session', {
					piPath: fixture.getPath('sessions'),
					offline: true,
					timezone: 'UTC',
				}),
			).resolves.toMatchObject([
				{
					period: 'session-id',
					agent: 'pi',
					metadata: {
						firstActivity: '2026-04-22T01:02:03.000Z',
						lastActivity: '2026-04-22T01:02:03.000Z',
						projectPath: 'project',
					},
				},
			]);
		});
	});
}
