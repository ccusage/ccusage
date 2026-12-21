import type { AgentPricingContext } from '../shared.ts';
import type {
	AdapterContext,
	AdapterOptions,
	AgentModelBreakdown,
	AgentUsageRow,
	ReportKind,
} from '../types.ts';
import type { OpenCodeUsageEntry } from './schema.ts';
import { LiteLLMPricingFetcher } from '@ccusage/internal/pricing';
import { compareStrings } from '@ccusage/internal/sort';
import { createFixture } from 'fs-fixture';
import { getDateStringWeek } from '../../date-utils.ts';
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
import { loadOpenCodeMessages } from './loader.ts';
import { detectOpenCodeSources, getOpenCodePaths } from './paths.ts';
import { calculateOpenCodeCost } from './pricing.ts';

export async function detectOpenCode(): Promise<boolean> {
	const results = await Promise.all(getOpenCodePaths().map(detectOpenCodeSources));
	return results.some(Boolean);
}

function createOpenCodePricingContext(
	options: AdapterOptions,
	context: AdapterContext,
): AgentPricingContext {
	return createAgentPricingContext(
		context,
		() => new LiteLLMPricingFetcher({ offline: options.offline === true, logger }),
	);
}

export async function loadOpenCodeRows(
	kind: ReportKind,
	options: AdapterOptions,
	context: AdapterContext,
): Promise<AgentUsageRow[]> {
	const since = normalizeDateFilter(options.since);
	const until = normalizeDateFilter(options.until);
	const entries = await loadOpenCodeMessages({
		reportKind: kind,
		since: options.since,
		until: options.until,
	});
	const prepared = createOpenCodePricingContext(options, context);
	const groups = new Map<
		string,
		{
			row: AgentUsageRow;
			models: string[];
			modelBreakdowns: Map<string, AgentModelBreakdown>;
			entries: OpenCodeUsageEntry[];
		}
	>();

	try {
		for (const entry of entries) {
			const timestamp = entry.timestamp.toISOString();
			const date = formatDateKey(timestamp, options.timezone);
			if (!isWithinRange(date, since, until)) {
				continue;
			}

			const period =
				kind === 'session'
					? entry.sessionID
					: kind === 'monthly'
						? formatMonthKey(timestamp, options.timezone)
						: kind === 'weekly'
							? getDateStringWeek(date, 1)
							: date;
			let group = groups.get(period);
			if (group == null) {
				group = {
					row: createEmptyRow(period, 'opencode'),
					models: [],
					modelBreakdowns: new Map<string, AgentModelBreakdown>(),
					entries: [],
				};
				groups.set(period, group);
			}

			const totalCost = await calculateOpenCodeCost(entry, prepared.fetcher);
			group.row.inputTokens += entry.usage.inputTokens;
			group.row.outputTokens += entry.usage.outputTokens;
			group.row.cacheCreationTokens += entry.usage.cacheCreationInputTokens;
			group.row.cacheReadTokens += entry.usage.cacheReadInputTokens;
			group.row.totalTokens +=
				entry.usage.inputTokens +
				entry.usage.outputTokens +
				entry.usage.cacheCreationInputTokens +
				entry.usage.cacheReadInputTokens +
				entry.extraTotalTokens;
			group.row.totalCost += totalCost;
			if (!group.models.includes(entry.model)) {
				group.models.push(entry.model);
			}
			addModelBreakdownUsage(group.modelBreakdowns, entry.model, {
				inputTokens: entry.usage.inputTokens,
				outputTokens: entry.usage.outputTokens,
				cacheCreationTokens: entry.usage.cacheCreationInputTokens,
				cacheReadTokens: entry.usage.cacheReadInputTokens,
				cost: totalCost,
				storedCost:
					(options.mode ?? 'auto') === 'auto' && entry.costUSD != null
						? entry.costUSD
						: undefined,
			});
			group.entries.push(entry);
		}

		const rows = Array.from(groups.values(), ({ row, models, modelBreakdowns }) => ({
			...row,
			modelsUsed: models,
			modelBreakdowns: sortModelBreakdownsByCostDesc(Array.from(modelBreakdowns.values())),
		}));
		if (kind === 'session') {
			rows.sort(
				(a, b) => b.totalCost - a.totalCost || compareStrings(a.period, b.period),
			);
		} else {
			rows.sort((a, b) => compareStrings(a.period, b.period));
		}
		return rows;
	} finally {
		prepared.dispose();
	}
}

if (import.meta.vitest != null) {
	describe('loadOpenCodeRows', () => {
		afterEach(() => {
			vi.unstubAllEnvs();
		});

		it('aggregates OpenCode message usage into daily rows', async () => {
			await using fixture = await createFixture({
				storage: {
					message: {
						'message.json': JSON.stringify({
							id: 'msg-1',
							sessionID: 'session-a',
							providerID: 'openai',
							modelID: 'gpt-5',
							time: { created: Date.UTC(2026, 4, 1, 1, 2, 3) },
							tokens: {
								input: 100,
								output: 50,
								cache: {
									write: 20,
									read: 10,
								},
							},
							cost: 0.02,
						}),
					},
				},
			});
			vi.stubEnv('OPENCODE_DATA_DIR', fixture.path);

			await expect(
				loadOpenCodeRows('daily', { offline: true, timezone: 'UTC' }, {}),
			).resolves.toMatchObject([
				{
					period: '2026-05-01',
					agent: 'opencode',
					modelsUsed: ['gpt-5'],
					inputTokens: 100,
					outputTokens: 50,
					cacheCreationTokens: 20,
					cacheReadTokens: 10,
					totalTokens: 180,
					totalCost: 0.02,
				},
			]);
		});
	});
}
