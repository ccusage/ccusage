import type { LiteLLMModelPricing } from '@ccusage/internal/pricing';
import type { GrokUsageEntry } from './types.ts';
import type {
	AdapterContext,
	AdapterOptions,
	AgentModelBreakdown,
	AgentUsageRow,
	ReportKind,
} from '../types.ts';
import { LiteLLMPricingFetcher } from '@ccusage/internal/pricing';
import { logger } from '../../logger.ts';
import {
	addModelBreakdownUsage,
	createAgentPricingContext,
	createCalendarPeriodFormatter,
	createEmptyRow,
	createReportDateFormatter,
	isWithinRange,
	normalizeDateFilter,
	sortModelBreakdownsByCostDesc,
	sortRows,
} from '../shared.ts';
import { loadGrokUsageEntries } from './parser.ts';
import {
	calculateGrokCost,
	loadOfflineGrokPricing,
	resolveGrokPricing,
	scheduledGrokRate,
} from './pricing.ts';

export { detectGrok } from './paths.ts';

export async function loadGrokRows(
	kind: ReportKind,
	options: AdapterOptions,
	context: AdapterContext,
): Promise<AgentUsageRow[]> {
	const entries = await loadGrokUsageEntries();
	if (entries.length === 0) {
		return [];
	}
	const formatDate = createReportDateFormatter(options.timezone);
	const formatPeriod = createCalendarPeriodFormatter(kind, options.startOfWeek);
	const since = normalizeDateFilter(options.since);
	const until = normalizeDateFilter(options.until);
	const mode = options.mode ?? 'auto';
	const pricingContext =
		mode === 'display'
			? undefined
			: createAgentPricingContext(
					context,
					() =>
						new LiteLLMPricingFetcher({
							offline: options.offline === true,
							offlineLoader: loadOfflineGrokPricing,
							logger: context.progress?.pricingLogger ?? logger,
						}),
				);
	const pricingByModel = new Map<string, LiteLLMModelPricing | null>();

	try {
		const groups = new Map<
			string,
			{
				row: AgentUsageRow;
				modelBreakdowns: Map<string, AgentModelBreakdown>;
				first: GrokUsageEntry;
				last: GrokUsageEntry;
			}
		>();
		for (const entry of entries) {
			const date = formatDate(entry.timestamp);
			if (!isWithinRange(date, since, until)) {
				continue;
			}
			const period = kind === 'session' ? entry.sessionId : formatPeriod(date);
			let group = groups.get(period);
			if (group == null) {
				group = {
					row: createEmptyRow(period, 'grok'),
					modelBreakdowns: new Map<string, AgentModelBreakdown>(),
					first: entry,
					last: entry,
				};
				groups.set(period, group);
			} else if (entry.timestampMs > group.last.timestampMs) {
				group.last = entry;
			}

			let cost = entry.recordedCost ?? 0;
			let missingPricing = false;
			if (pricingContext != null && (mode === 'calculate' || entry.recordedCost == null)) {
				let pricing =
					scheduledGrokRate(entry.model, entry.timestampMs) ?? pricingByModel.get(entry.model);
				if (pricing === undefined) {
					pricing = await resolveGrokPricing(entry.model, pricingContext.fetcher);
					pricingByModel.set(entry.model, pricing);
				}
				missingPricing = pricing == null && entry.totalTokens !== 0;
				cost = pricing == null ? 0 : calculateGrokCost(entry, pricing);
			}
			group.row.inputTokens += entry.inputTokens;
			group.row.outputTokens += entry.outputTokens;
			group.row.cacheCreationTokens += entry.cacheCreationTokens;
			group.row.cacheReadTokens += entry.cacheReadTokens;
			group.row.totalTokens += entry.totalTokens;
			group.row.totalCost += cost;
			addModelBreakdownUsage(group.modelBreakdowns, entry.model, {
				inputTokens: entry.inputTokens,
				outputTokens: entry.outputTokens,
				cacheCreationTokens: entry.cacheCreationTokens,
				cacheReadTokens: entry.cacheReadTokens,
				cost,
				missingPricing,
				storedCost: mode === 'auto' && entry.recordedCost != null ? entry.recordedCost : undefined,
			});
		}

		const rows = Array.from(groups.values(), ({ row, modelBreakdowns, first, last }) => {
			const result: AgentUsageRow = {
				...row,
				modelsUsed: Array.from(modelBreakdowns.keys()),
				modelBreakdowns: sortModelBreakdownsByCostDesc(Array.from(modelBreakdowns.values())),
			};
			if (kind === 'session') {
				result.metadata = {
					lastActivity: last.timestamp,
					firstActivity: first.timestamp,
					projectPath: last.projectPath,
				};
			}
			return result;
		});
		return sortRows(rows, kind);
	} finally {
		pricingContext?.dispose();
	}
}

if (import.meta.vitest != null) {
	const { createFixture } = await import('fs-fixture');

	it('flags missing Grok prices only for usage that needs a price', async () => {
		const usage = { inputTokens: 100, outputTokens: 5 };
		const turn = {
			timestamp: 1781344122,
			params: {
				sessionId: 'session',
				update: {
					sessionUpdate: 'turn_completed',
					usage: {
						modelUsage: {
							'grok-4.7-preview-unknown': usage,
							'grok-unlisted-recorded': { ...usage, costUsdTicks: 1000 },
						},
					},
				},
			},
		};
		await using fixture = await createFixture({
			sessions: { project: { session: { 'updates.jsonl': JSON.stringify(turn) } } },
		});
		vi.stubEnv('GROK_HOME', fixture.path);
		try {
			const [row] = await loadGrokRows('daily', { offline: true }, {});
			const missing = row?.modelBreakdowns?.filter((model) => model.missingPricing === true);
			expect(missing?.map((model) => model.modelName)).toEqual(['grok-4.7-preview-unknown']);
		} finally {
			vi.unstubAllEnvs();
		}
	});
}
