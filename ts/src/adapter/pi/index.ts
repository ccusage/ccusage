import type { MultiProviderPricing } from '../pricing.ts';
import type { PiUsageEntry } from './schema.ts';
import type { AdapterContext, AdapterOptions, AgentUsageRow, ReportKind } from '../types.ts';
import { hasFileRecursive } from '@ccusage/internal/fs';
import { getTotalTokens } from '../../token-utils.ts';
import { createMultiProviderPricingContext } from '../pricing.ts';
import { defineAgentLogLoader } from '../shared.ts';
import { loadPiUsageEntries } from './parser.ts';
import { PI_SUBAGENT_ARTIFACTS_DIRECTORY, getPiAgentPaths } from './paths.ts';

async function hasFiles(root: string, extension: `.${string}`): Promise<boolean> {
	return hasFileRecursive(root, {
		extension,
		excludeDirectory: PI_SUBAGENT_ARTIFACTS_DIRECTORY,
	});
}

export async function detectPi(piPath?: string): Promise<boolean> {
	const results = await Promise.all(
		getPiAgentPaths(piPath).map(async (sessionsPath) => hasFiles(sessionsPath, '.jsonl')),
	);
	return results.some(Boolean);
}

function storedPiCost(entry: PiUsageEntry, mode: AdapterOptions['mode']) {
	return (mode ?? 'auto') === 'auto' && entry.cost != null && entry.cost >= 0
		? entry.cost
		: undefined;
}

function piCost(
	entry: PiUsageEntry,
	pricing: MultiProviderPricing,
	mode: AdapterOptions['mode'],
): number | undefined | Promise<number | undefined> {
	if (mode === 'display') return entry.cost ?? 0;
	const stored = storedPiCost(entry, mode);
	if (stored != null) return stored;
	if (getTotalTokens(entry) === 0) return 0;
	if (entry.model == null) {
		return undefined;
	}
	return pricing.cost(
		entry.model,
		{
			input_tokens: entry.inputTokens,
			output_tokens: entry.outputTokens,
			cache_creation_input_tokens: entry.cacheCreationTokens,
			cache_read_input_tokens: entry.cacheReadTokens,
		},
		entry.timestamp,
	);
}

function isReportablePiEntry(entry: PiUsageEntry, mode: AdapterOptions['mode']): boolean {
	if (entry.tokenTotal > 0) {
		return true;
	}
	return (mode ?? 'auto') !== 'calculate' && entry.cost != null && entry.cost > 0;
}

const loadPiRowsFromLogs = defineAgentLogLoader<PiUsageEntry, MultiProviderPricing>({
	prepare: createMultiProviderPricingContext,
	disposePrepared: (pricing) => pricing.dispose(),
	agent: 'pi',
	loadEntries: async (options, _context, pricing) => {
		const entries = await loadPiUsageEntries(
			options.piPath,
			(entry) => piCost(entry, pricing, options.mode),
			options.mode,
		);
		return entries.filter((entry) => isReportablePiEntry(entry, options.mode));
	},
	getTimestamp: (entry) => entry.timestamp,
	getSessionId: (entry) => entry.sessionId,
	getSessionKey: (entry) => `${entry.project}\0${entry.sessionId}`,
	getModels: (entry) => (entry.model == null ? [] : [`[pi] ${entry.model}`]),
	getUsage: async (entry, pricing, { mode = 'auto' }) => {
		const price = piCost(entry, pricing, mode);
		const cost = typeof price === 'number' ? price : await price;
		return {
			inputTokens: entry.inputTokens,
			outputTokens: entry.outputTokens,
			cacheCreationTokens: entry.cacheCreationTokens,
			cacheReadTokens: entry.cacheReadTokens,
			totalTokens: entry.tokenTotal,
			totalCost: cost ?? 0,
			missingPricing: cost == null && entry.model != null,
			storedCost: storedPiCost(entry, mode),
		};
	},
	getMetadata: (entries, kind) => {
		if (kind !== 'session' || entries.length === 0) {
			return undefined;
		}
		return {
			firstActivity: new Date(entries[0]!.timestampMs).toISOString(),
			lastActivity: new Date(entries[entries.length - 1]!.timestampMs).toISOString(),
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
	const { createFixture } = await import('fs-fixture');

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
