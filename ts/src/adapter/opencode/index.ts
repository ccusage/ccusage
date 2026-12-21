import type {
	AdapterContext,
	AdapterOptions,
	AgentModelBreakdown,
	AgentUsageRow,
	ReportKind,
} from '../types.ts';
import { compareStrings } from '@ccusage/internal/sort';
import { createFixture } from 'fs-fixture';
import { createWeekFormatter } from '../../date-utils.ts';
import { createMultiProviderPricingContext } from '../pricing.ts';
import {
	addModelBreakdownUsage,
	createEmptyRow,
	createReportDateFormatter,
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

export async function loadOpenCodeRows(
	kind: ReportKind,
	options: AdapterOptions,
	context: AdapterContext,
): Promise<AgentUsageRow[]> {
	const formatDate = createReportDateFormatter(options.timezone);
	const formatWeek = kind === 'weekly' ? createWeekFormatter(options.startOfWeek) : undefined;
	const since = normalizeDateFilter(options.since);
	const until = normalizeDateFilter(options.until);
	const entries = await loadOpenCodeMessages({
		reportKind: kind,
		since: options.since,
		until: options.until,
	});
	const prepared = createMultiProviderPricingContext(options, context);
	const mode = options.mode ?? 'auto';
	const groups = new Map<
		string,
		{
			row: AgentUsageRow;
			lastActivity: string;
			models: string[];
			modelBreakdowns: Map<string, AgentModelBreakdown>;
		}
	>();

	try {
		for (const entry of entries) {
			const timestamp = entry.timestamp.toISOString();
			const date = formatDate(timestamp);
			if (!isWithinRange(date, since, until)) {
				continue;
			}

			const period =
				kind === 'session'
					? entry.sessionID
					: kind === 'monthly'
						? date.slice(0, 7)
						: (formatWeek?.(date) ?? date);
			let group = groups.get(period);
			if (group == null) {
				group = {
					row: createEmptyRow(period, 'opencode'),
					lastActivity: timestamp,
					models: [],
					modelBreakdowns: new Map<string, AgentModelBreakdown>(),
				};
				groups.set(period, group);
			} else if (kind === 'session' && timestamp > group.lastActivity) {
				group.lastActivity = timestamp;
			}

			const storedCost = entry.costUSD != null && entry.costUSD > 0 ? entry.costUSD : undefined;
			const cost =
				mode === 'display'
					? (storedCost ?? 0)
					: mode === 'auto' && storedCost != null
						? storedCost
						: await calculateOpenCodeCost(entry, prepared);
			const totalCost = cost ?? 0;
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
				missingPricing: cost == null,
				storedCost: mode === 'auto' ? storedCost : undefined,
			});
		}

		const rows = Array.from(groups.values(), ({ row, lastActivity, models, modelBreakdowns }) => ({
			...row,
			metadata: kind === 'session' ? { lastActivity } : undefined,
			modelsUsed: models,
			modelBreakdowns: sortModelBreakdownsByCostDesc(Array.from(modelBreakdowns.values())),
		}));
		if (kind === 'session') {
			rows.sort((a, b) => b.totalCost - a.totalCost || compareStrings(a.period, b.period));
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
