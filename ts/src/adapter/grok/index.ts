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
	formatDateKey,
	formatMonthKey,
	isWithinRange,
	normalizeDateFilter,
	sortModelBreakdownsByCostDesc,
} from '../shared.ts';
import { getDateStringWeek } from '../../date-utils.ts';
import { loadGrokUsageEntries } from './parser.ts';
import { calculateGrokCost, GROK_PROVIDER_PREFIXES, loadOfflineGrokPricing, resolveGrokPricing } from './pricing.ts';

export { detectGrok } from './paths.ts';

async function loadGrokEntryCost(
	entry: GrokUsageEntry,
	mode: NonNullable<AdapterOptions['mode']>,
	fetcher: LiteLLMPricingFetcher | undefined,
	pricingByModel: Map<string, LiteLLMModelPricing | null>,
): Promise<number> {
	if (mode === 'display') {
		return entry.recordedCost ?? 0;
	}
	if (mode === 'auto' && entry.recordedCost != null) {
		return entry.recordedCost;
	}
	if (fetcher == null) {
		return 0;
	}
	let pricing = pricingByModel.get(entry.model);
	if (!pricingByModel.has(entry.model)) {
		pricing = await resolveGrokPricing(entry.model, fetcher);
		pricingByModel.set(entry.model, pricing);
	}
	return pricing == null ? 0 : calculateGrokCost(entry, pricing);
}

export async function loadGrokRows(
	kind: ReportKind,
	options: AdapterOptions,
	context: AdapterContext,
): Promise<AgentUsageRow[]> {
	const entries = await loadGrokUsageEntries();
	if (entries.length === 0) {
		return [];
	}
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
				models: Set<string>;
				modelBreakdowns: Map<string, AgentModelBreakdown>;
				entries: GrokUsageEntry[];
			}
		>();
		for (const entry of entries) {
			const date = formatDateKey(entry.timestamp, options.timezone);
			if (!isWithinRange(date, since, until)) {
				continue;
			}
			const period =
				kind === 'session'
					? entry.sessionId
					: kind === 'monthly'
						? formatMonthKey(entry.timestamp, options.timezone)
						: kind === 'weekly'
							? getDateStringWeek(date, 1)
							: date;
			const group = groups.get(period) ?? {
				row: createEmptyRow(period, 'grok'),
				models: new Set<string>(),
				modelBreakdowns: new Map<string, AgentModelBreakdown>(),
				entries: [],
			};
			if (!groups.has(period)) {
				groups.set(period, group);
			}

			const cost = await loadGrokEntryCost(
				entry,
				mode,
				pricingContext?.fetcher,
				pricingByModel,
			);
			group.row.inputTokens += entry.inputTokens;
			group.row.outputTokens += entry.outputTokens;
			group.row.cacheCreationTokens += entry.cacheCreationTokens;
			group.row.cacheReadTokens += entry.cacheReadTokens;
			group.row.totalTokens += entry.totalTokens;
			group.row.totalCost += cost;
			group.models.add(entry.model);
			addModelBreakdownUsage(group.modelBreakdowns, entry.model, {
				inputTokens: entry.inputTokens,
				outputTokens: entry.outputTokens,
				cacheCreationTokens: entry.cacheCreationTokens,
				cacheReadTokens: entry.cacheReadTokens,
				cost,
				storedCost:
					mode === 'auto' && entry.recordedCost != null ? entry.recordedCost : undefined,
			});
			group.entries.push(entry);
		}

		const rows = Array.from(
			groups.values(),
			({ row, models, modelBreakdowns, entries: groupEntries }) => {
			const result: AgentUsageRow = {
				...row,
				modelsUsed: Array.from(models).sort(compareStrings),
				modelBreakdowns: sortModelBreakdownsByCostDesc(
					Array.from(modelBreakdowns.values()),
				),
			};
			if (kind === 'session' && groupEntries.length > 0) {
				let latest = groupEntries[0]!;
				let earliest = latest;
				for (const entry of groupEntries) {
					if (entry.timestampMs > latest.timestampMs) {
						latest = entry;
					}
					if (entry.timestampMs < earliest.timestampMs) {
						earliest = entry;
					}
				}
				result.metadata = {
					lastActivity: latest.timestamp,
					firstActivity: earliest.timestamp,
					projectPath: latest.projectPath,
				};
			}
				return result;
			},
		);
		if (kind === 'session') {
			rows.sort(
				(a, b) => b.totalCost - a.totalCost || compareStrings(a.period, b.period),
			);
		} else {
			rows.sort((a, b) => compareStrings(a.period, b.period));
		}
		return rows;
	} finally {
		pricingContext?.dispose();
	}
}
