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
import { compareStrings } from '@ccusage/internal/sort';
import { logger } from '../../logger.ts';
import {
	addModelBreakdownUsage,
	createAgentPricingContext,
	createEmptyRow,
	createReportDateFormatter,
	isWithinRange,
	normalizeDateFilter,
	sortModelBreakdownsByCostDesc,
} from '../shared.ts';
import { createWeekFormatter } from '../../date-utils.ts';
import { loadGrokUsageEntries } from './parser.ts';
import {
	calculateGrokCost,
	GROK_PROVIDER_PREFIXES,
	loadOfflineGrokPricing,
	resolveGrokPricing,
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
	const formatWeek = kind === 'weekly' ? createWeekFormatter(options.startOfWeek) : undefined;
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
							providerPrefixes: GROK_PROVIDER_PREFIXES,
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
			const period =
				kind === 'session'
					? entry.sessionId
					: kind === 'monthly'
						? date.slice(0, 7)
						: (formatWeek?.(date) ?? date);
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
			if (pricingContext != null && (mode === 'calculate' || entry.recordedCost == null)) {
				let pricing = pricingByModel.get(entry.model);
				if (pricing === undefined) {
					pricing = await resolveGrokPricing(entry.model, pricingContext.fetcher);
					pricingByModel.set(entry.model, pricing);
				}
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
		if (kind === 'session') {
			rows.sort((a, b) => b.totalCost - a.totalCost || compareStrings(a.period, b.period));
		} else {
			rows.sort((a, b) => compareStrings(a.period, b.period));
		}
		return rows;
	} finally {
		pricingContext?.dispose();
	}
}
