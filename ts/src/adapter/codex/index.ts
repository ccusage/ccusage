import type { AdapterContext, AdapterOptions, AgentUsageRow, ReportKind } from '../types.ts';
import type { CodexGroup, CodexModelUsage, CodexReportRow, CodexUsageBucket } from './types.ts';
import { isDirectorySyncSafe } from '@ccusage/internal/fs';
import { LiteLLMPricingFetcher } from '@ccusage/internal/pricing';
import { compareStrings } from '@ccusage/internal/sort';
import { logger } from '../../logger.ts';
import {
	createCalendarPeriodFormatter,
	createEmptyRow,
	createReportDateFormatter,
	isWithinRange,
	normalizeDateFilter,
} from '../shared.ts';
import { formatRfc3339Millis } from './parser.ts';
import { tierBit } from './dedupe.ts';
import { loadCodexDedupedUsage } from './loader.ts';
import { getCodexSessionsPath } from './paths.ts';
import {
	calculateCodexCostUSD,
	CODEX_PROVIDER_PREFIXES,
	getCodexPricing,
	loadOfflineCodexPricing,
	resolveCodexSpeed,
} from './pricing.ts';
import { addCodexUsage, createCodexUsage } from './usage.ts';

export { detectCodex } from './paths.ts';
export type { CodexModelUsage, CodexReportRow } from './types.ts';

type CodexPricing = Awaited<ReturnType<typeof getCodexPricing>>;

type AggregatedCodexUsage = {
	groups: Map<string, CodexGroup>;
	pricingByModel: Map<string, CodexPricing>;
};

function nonCachedInputTokens(usage: {
	inputTokens: number;
	cachedInputTokens: number;
	cacheCreationTokens?: number;
}): number {
	return Math.max(
		usage.inputTokens - usage.cachedInputTokens - (usage.cacheCreationTokens ?? 0),
		0,
	);
}

async function aggregateCodexUsageGroups(
	kind: ReportKind,
	options: AdapterOptions,
	context: AdapterContext,
): Promise<AggregatedCodexUsage> {
	const formatDate = createReportDateFormatter(options.timezone);
	const formatPeriod = createCalendarPeriodFormatter(kind, options.startOfWeek);
	const since = normalizeDateFilter(options.since);
	const until = normalizeDateFilter(options.until);
	const speed = resolveCodexSpeed(options.speed);
	const forcedTier = speed === 'auto' ? undefined : tierBit(speed);
	const events = await loadCodexDedupedUsage(speed === 'auto' && options.mode !== 'display');
	const ownedFetcher =
		context.pricingFetcher == null
			? new LiteLLMPricingFetcher({
					offline: options.offline === true,
					offlineLoader: loadOfflineCodexPricing,
					logger: context.progress?.pricingLogger ?? logger,
					providerPrefixes: CODEX_PROVIDER_PREFIXES,
				})
			: undefined;
	const fetcher = context.pricingFetcher ?? ownedFetcher!;
	try {
		const groups = new Map<string, CodexGroup>();
		const pricingByModel = new Map<string, CodexPricing>();
		for (const event of events) {
			const modelName = event.model.trim();
			if (modelName === '') {
				continue;
			}
			const timestamp = event.lastActivity.endsWith('Z')
				? event.lastActivity
				: formatRfc3339Millis(event.timestampMs);
			const date = formatDate(timestamp);
			if (!isWithinRange(date, since, until)) {
				continue;
			}
			const period = kind === 'session' ? event.sessionId : formatPeriod(date);
			let group = groups.get(period);
			if (group == null) {
				group = {
					row: createEmptyRow(period, 'codex'),
					models: new Map<string, CodexModelUsage>(),
					reasoningOutputTokens: 0,
					lastActivity: event.lastActivity,
				};
				groups.set(period, group);
			}

			group.row.inputTokens += event.usage.input_tokens;
			group.row.outputTokens += event.usage.output_tokens;
			group.row.cacheCreationTokens += event.usage.cache_creation_tokens;
			group.row.cacheReadTokens += event.usage.cached_input_tokens;
			group.row.totalTokens += event.usage.total_tokens;
			group.reasoningOutputTokens += event.usage.reasoning_output_tokens;
			if (event.lastActivity > group.lastActivity) {
				group.lastActivity = event.lastActivity;
			}

			let pricing = pricingByModel.get(modelName);
			if (pricing == null && options.mode !== 'display') {
				pricing = await getCodexPricing(modelName, fetcher);
				pricingByModel.set(modelName, pricing);
			}
			const longContext =
				pricing?.longContext != null && event.usage.input_tokens > pricing.longContext.threshold;
			let modelUsage = group.models.get(modelName);
			if (modelUsage == null) {
				modelUsage = createCodexUsage();
				group.models.set(modelName, modelUsage);
			}
			const usage = {
				inputTokens: event.usage.input_tokens,
				cachedInputTokens: event.usage.cached_input_tokens,
				cacheCreationTokens: event.usage.cache_creation_tokens,
				outputTokens: event.usage.output_tokens,
				reasoningOutputTokens: event.usage.reasoning_output_tokens,
				totalTokens: event.usage.total_tokens,
			};
			addCodexUsage(modelUsage, usage, longContext);
			const bits = forcedTier ?? event.tierBits;
			if (bits !== 0 && bits !== tierBit('standard')) {
				const tiers = (modelUsage.tiers ??= new Map<number, CodexUsageBucket>());
				let bucket = tiers.get(bits);
				if (bucket == null) {
					bucket = createCodexUsage();
					tiers.set(bits, bucket);
				}
				addCodexUsage(bucket, usage, longContext);
			}
			if (event.isFallback) {
				modelUsage.isFallback = true;
			}
		}

		return { groups, pricingByModel };
	} finally {
		ownedFetcher?.[Symbol.dispose]();
	}
}

function calculateCodexGroupCost(
	models: Map<string, CodexModelUsage>,
	pricingByModel: Map<string, CodexPricing>,
): number {
	let totalCost = 0;
	for (const [model, usage] of models) {
		const pricing = pricingByModel.get(model);
		if (pricing != null) {
			totalCost += calculateCodexCostUSD(usage, pricing);
		}
	}
	return totalCost;
}

function reportModelUsage(usage: CodexModelUsage): CodexModelUsage {
	return {
		inputTokens: nonCachedInputTokens(usage),
		cachedInputTokens: usage.cachedInputTokens,
		cacheCreationTokens: usage.cacheCreationTokens ?? 0,
		outputTokens: usage.outputTokens,
		reasoningOutputTokens: usage.reasoningOutputTokens,
		totalTokens: usage.totalTokens,
		isFallback: usage.isFallback ?? false,
	};
}

export async function loadCodexRows(
	kind: ReportKind,
	options: AdapterOptions,
	context: AdapterContext,
): Promise<AgentUsageRow[]> {
	const { groups, pricingByModel } = await aggregateCodexUsageGroups(kind, options, context);
	return Array.from(groups.values(), ({ row, models, reasoningOutputTokens, lastActivity }) => {
		const modelBreakdowns = Array.from(models.entries(), ([model, usage]) => {
			const report = reportModelUsage(usage);
			const pricing = pricingByModel.get(model);
			return {
				modelName: model,
				inputTokens: report.inputTokens,
				outputTokens: report.outputTokens,
				cacheCreationTokens: report.cacheCreationTokens ?? 0,
				cacheReadTokens: report.cachedInputTokens,
				cost: pricing == null ? 0 : calculateCodexCostUSD(usage, pricing),
			};
		}).sort((a, b) => b.cost - a.cost || compareStrings(a.modelName, b.modelName));
		return {
			...row,
			inputTokens: nonCachedInputTokens({
				inputTokens: row.inputTokens,
				cachedInputTokens: row.cacheReadTokens,
				cacheCreationTokens: row.cacheCreationTokens,
			}),
			totalCost: calculateCodexGroupCost(models, pricingByModel),
			modelsUsed: Array.from(models.keys()).sort(compareStrings),
			modelBreakdowns,
			metadata: { lastActivity, reasoningOutputTokens },
		};
	}).sort((a, b) => compareStrings(a.period, b.period));
}

export async function loadCodexReportRows(
	kind: ReportKind,
	options: AdapterOptions,
	context: AdapterContext,
): Promise<CodexReportRow[]> {
	const { groups, pricingByModel } = await aggregateCodexUsageGroups(kind, options, context);
	return Array.from(groups.entries(), ([period, group]) => {
		const { row, reasoningOutputTokens, lastActivity } = group;
		const models: Record<string, CodexModelUsage> = {};
		for (const model of [...group.models.keys()].sort(compareStrings)) {
			models[model] = reportModelUsage(group.models.get(model)!);
		}
		const base = {
			inputTokens: nonCachedInputTokens({
				inputTokens: row.inputTokens,
				cachedInputTokens: row.cacheReadTokens,
				cacheCreationTokens: row.cacheCreationTokens,
			}),
			cachedInputTokens: row.cacheReadTokens,
			cacheCreationTokens: row.cacheCreationTokens,
			outputTokens: row.outputTokens,
			reasoningOutputTokens,
			totalTokens: row.totalTokens,
			costUSD: calculateCodexGroupCost(group.models, pricingByModel),
			models,
		};
		if (kind === 'daily') {
			return { date: period, ...base };
		}
		if (kind === 'weekly') {
			return { week: period, ...base };
		}
		if (kind === 'monthly') {
			return { month: period, ...base };
		}
		const separatorIndex = period.lastIndexOf('/');
		return {
			sessionId: period,
			lastActivity,
			sessionFile: separatorIndex >= 0 ? period.slice(separatorIndex + 1) : period,
			directory: separatorIndex >= 0 ? period.slice(0, separatorIndex) : '',
			...base,
		};
	}).sort((a, b) => {
		if ('sessionId' in a && 'sessionId' in b) {
			return b.costUSD - a.costUSD || compareStrings(a.sessionId, b.sessionId);
		}
		if ('week' in a && 'week' in b) {
			return compareStrings(a.week, b.week);
		}
		if ('month' in a && 'month' in b) {
			return compareStrings(a.month, b.month);
		}
		return 'date' in a && 'date' in b ? compareStrings(a.date, b.date) : 0;
	});
}

if (import.meta.vitest != null) {
	const { createFixture } = await import('fs-fixture');

	describe('loadCodexRows', () => {
		afterEach(() => {
			vi.unstubAllEnvs();
		});

		it('loads and aggregates Codex JSONL usage inside ccusage adapter', async () => {
			await using fixture = await createFixture({
				sessions: {
					'project-1.jsonl': [
						JSON.stringify({
							timestamp: '2026-01-01T00:00:00.000Z',
							type: 'turn_context',
							payload: { model: 'gpt-5' },
						}),
						JSON.stringify({
							timestamp: '2026-01-01T00:00:01.000Z',
							type: 'event_msg',
							payload: {
								type: 'token_count',
								info: {
									last_token_usage: {
										input_tokens: 100,
										cached_input_tokens: 20,
										output_tokens: 10,
										reasoning_output_tokens: 0,
										total_tokens: 110,
									},
									total_token_usage: {
										input_tokens: 100,
										cached_input_tokens: 20,
										output_tokens: 10,
										reasoning_output_tokens: 0,
										total_tokens: 110,
									},
								},
							},
						}),
					].join('\n'),
				},
			});

			vi.stubEnv('CODEX_HOME', fixture.path);
			const rows = await loadCodexRows(
				'daily',
				{ offline: true, timezone: 'UTC' },
				{
					pricingFetcher: new LiteLLMPricingFetcher({
						offline: true,
						offlineLoader: async () => ({
							'gpt-5': {
								input_cost_per_token: 1e-6,
								output_cost_per_token: 2e-6,
								cache_read_input_token_cost: 1e-7,
							},
						}),
					}),
				},
			);

			expect(rows).toHaveLength(1);
			expect(rows[0]).toMatchObject({
				period: '2026-01-01',
				agent: 'codex',
				modelsUsed: ['gpt-5'],
				inputTokens: 80,
				outputTokens: 10,
				cacheReadTokens: 20,
				totalTokens: 110,
			});
			expect(rows[0]!.totalCost).toBeCloseTo(0.000102, 12);
		});

		it('uses the Codex log total token field for all-agent rows so direct and all reports stay consistent when reasoning tokens are present', async () => {
			await using fixture = await createFixture({
				sessions: {
					'project-1.jsonl': [
						JSON.stringify({
							timestamp: '2026-01-01T00:00:00.000Z',
							type: 'turn_context',
							payload: { model: 'gpt-5' },
						}),
						JSON.stringify({
							timestamp: '2026-01-01T00:00:01.000Z',
							type: 'event_msg',
							payload: {
								type: 'token_count',
								info: {
									last_token_usage: {
										input_tokens: 100,
										cached_input_tokens: 20,
										output_tokens: 10,
										reasoning_output_tokens: 70,
										total_tokens: 180,
									},
								},
							},
						}),
					].join('\n'),
				},
			});
			vi.stubEnv('CODEX_HOME', fixture.path);
			const pricingFetcher = new LiteLLMPricingFetcher({
				offline: true,
				offlineLoader: async () => ({
					'gpt-5': {
						input_cost_per_token: 1e-6,
						output_cost_per_token: 2e-6,
						cache_read_input_token_cost: 1e-7,
					},
				}),
			});

			const [allRows, reportRows] = await Promise.all([
				loadCodexRows('daily', { offline: true, timezone: 'UTC' }, { pricingFetcher }),
				loadCodexReportRows('daily', { offline: true, timezone: 'UTC' }, { pricingFetcher }),
			]);

			expect(allRows[0]?.totalTokens).toBe(180);
			expect(reportRows[0]?.totalTokens).toBe(180);
		});

		it('keeps Codex-specific JSON report totals on the fast adapter path', async () => {
			await using fixture = await createFixture({
				sessions: {
					'project-1.jsonl': [
						JSON.stringify({
							timestamp: '2026-01-02T00:00:00.000Z',
							type: 'turn_context',
							payload: { model: 'gpt-5' },
						}),
						JSON.stringify({
							timestamp: '2026-01-02T00:00:01.000Z',
							type: 'event_msg',
							payload: {
								type: 'token_count',
								info: {
									last_token_usage: {
										input_tokens: 120,
										cached_input_tokens: 30,
										output_tokens: 11,
										reasoning_output_tokens: 3,
										total_tokens: 131,
									},
								},
							},
						}),
					].join('\n'),
				},
			});

			vi.stubEnv('CODEX_HOME', fixture.path);
			const rows = await loadCodexReportRows(
				'daily',
				{ offline: true, timezone: 'UTC' },
				{
					pricingFetcher: new LiteLLMPricingFetcher({
						offline: true,
						offlineLoader: async () => ({
							'gpt-5': {
								input_cost_per_token: 1e-6,
								output_cost_per_token: 2e-6,
								cache_read_input_token_cost: 1e-7,
							},
						}),
					}),
				},
			);

			expect(rows).toHaveLength(1);
			expect(rows[0]).toEqual({
				date: '2026-01-02',
				inputTokens: 90,
				cachedInputTokens: 30,
				cacheCreationTokens: 0,
				outputTokens: 11,
				reasoningOutputTokens: 3,
				totalTokens: 131,
				costUSD: rows[0]!.costUSD,
				models: {
					'gpt-5': {
						inputTokens: 90,
						cachedInputTokens: 30,
						cacheCreationTokens: 0,
						outputTokens: 11,
						reasoningOutputTokens: 3,
						totalTokens: 131,
						isFallback: false,
					},
				},
			});
			expect(rows[0]!.costUSD).toBeCloseTo(0.000115, 12);
		});

		it.skipIf(!isDirectorySyncSafe(getCodexSessionsPath()))(
			'loads local Codex usage rows when the user has a sessions directory',
			async () => {
				const rows = await loadCodexRows('daily', { offline: true, timezone: 'UTC' }, {});

				expect(rows.length).toBeGreaterThan(0);
			},
			30_000,
		);
	});
}
