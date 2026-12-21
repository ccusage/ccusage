import type {
	AdapterContext,
	AdapterOptions,
	AgentId,
	AgentModelBreakdown,
	AgentUsageRow,
	ReportKind,
} from './types.ts';
import { compareStrings } from '@ccusage/internal/sort';
import { Result } from '@praha/byethrow';
import { detectAmp, loadAmpRows } from './amp/index.ts';
import { detectClaude, loadClaudeRows } from './claude/index.ts';
import { detectCodex, loadCodexRows } from './codex/index.ts';
import { detectGrok, loadGrokRows } from './grok/index.ts';
import { detectOpenCode, loadOpenCodeRows } from './opencode/index.ts';
import { detectPi, loadPiRows } from './pi/index.ts';
import {
	addModelBreakdownUsage,
	createEmptyRow,
	getRowAgents,
	sortModelBreakdownsByCostDesc,
} from './shared.ts';
import { agentIds } from './types.ts';

export function resolveAllAgents(_options: AdapterOptions): AgentId[] {
	return [...agentIds];
}

export async function detectAllAgents(options: AdapterOptions): Promise<AgentId[]> {
	const [claude, codex, opencode, amp, pi, grok] = resolveDetectedAgents(
		await Promise.allSettled([
			detectClaude(),
			detectCodex(),
			detectOpenCode(),
			detectAmp(),
			detectPi(options.piPath),
			detectGrok(),
		]),
	);
	const detected: AgentId[] = [];
	if (claude) {
		detected.push('claude');
	}
	if (codex) {
		detected.push('codex');
	}
	if (opencode) {
		detected.push('opencode');
	}
	if (amp) {
		detected.push('amp');
	}
	if (pi) {
		detected.push('pi');
	}
	if (grok) {
		detected.push('grok');
	}
	return detected;
}

function resolveDetectedAgents(results: Array<PromiseSettledResult<boolean>>): boolean[] {
	return results.map((result) => (result.status === 'fulfilled' ? result.value : false));
}

type UsageGroup = {
	row: AgentUsageRow;
	models?: Set<string>;
	breakdowns?: Map<string, AgentModelBreakdown>;
};

function addBreakdowns(group: UsageGroup, source: AgentUsageRow): void {
	if (source.modelBreakdowns == null) return;
	group.breakdowns ??= new Map();
	for (const breakdown of source.modelBreakdowns) {
		addModelBreakdownUsage(group.breakdowns, breakdown.modelName, breakdown);
	}
}

function addUsage(group: UsageGroup, source: AgentUsageRow): void {
	const target = group.row;
	// Daily reports usually have only one row per agent, so defer indexing until a second arrives.
	if (group.models == null) {
		group.models = new Set(target.modelsUsed);
		addBreakdowns(group, target);
	}
	for (const model of source.modelsUsed) {
		group.models.add(model);
	}
	addBreakdowns(group, source);
	target.inputTokens += source.inputTokens;
	target.outputTokens += source.outputTokens;
	target.cacheCreationTokens += source.cacheCreationTokens;
	target.cacheReadTokens += source.cacheReadTokens;
	target.totalTokens += source.totalTokens;
	target.totalCost += source.totalCost;
}

function finishUsage({ row, models, breakdowns }: UsageGroup): AgentUsageRow {
	if (models != null) row.modelsUsed = Array.from(models).sort(compareStrings);
	if (breakdowns != null) {
		row.modelBreakdowns = sortModelBreakdownsByCostDesc(Array.from(breakdowns.values()));
	}
	return row;
}

export function aggregateRowsByPeriod(
	rows: AgentUsageRow[],
	getPeriod: (row: AgentUsageRow) => string,
	includeAgentBreakdowns = true,
): AgentUsageRow[] {
	const groups = new Map<
		string,
		UsageGroup & {
			agents: Set<AgentId>;
			agentBreakdowns?: Map<AgentUsageRow['agent'], UsageGroup>;
		}
	>();
	for (const row of rows) {
		const period = getPeriod(row);
		let group = groups.get(period);
		if (group == null) {
			group = {
				row: createEmptyRow(period, 'all'),
				models: new Set(),
				agents: new Set(),
				breakdowns: new Map(),
				agentBreakdowns: includeAgentBreakdowns ? new Map() : undefined,
			};
			groups.set(period, group);
		}
		addUsage(group, row);
		for (const agent of getRowAgents(row)) {
			group.agents.add(agent);
		}
		if (group.agentBreakdowns != null) {
			const agent = group.agentBreakdowns.get(row.agent);
			if (agent == null) {
				group.agentBreakdowns.set(row.agent, { row: { ...row, period } });
			} else {
				addUsage(agent, row);
			}
		}
	}
	return Array.from(groups.values(), (group) => {
		const row = finishUsage(group);
		row.metadata = { agents: Array.from(group.agents).sort(compareStrings) };
		if (group.agentBreakdowns != null) {
			row.agentBreakdowns = Array.from(group.agentBreakdowns.values(), finishUsage).sort((a, b) =>
				compareStrings(a.agent, b.agent),
			);
		}
		return row;
	}).sort((a, b) => compareStrings(a.period, b.period));
}

export async function loadAgentRows(
	agent: AgentId,
	kind: ReportKind,
	options: AdapterOptions,
	context: AdapterContext,
): Promise<AgentUsageRow[]> {
	context.progress?.start(agent);
	const result = await Result.try({
		try: async () => loadAgentRowsWithoutProgress(agent, kind, options, context),
		catch: (error) => error,
	});
	if (Result.isFailure(result)) {
		context.progress?.fail(agent, result.error);
		throw result.error;
	}
	context.progress?.succeed(agent, result.value.length);
	return result.value;
}

async function loadAgentRowsWithoutProgress(
	agent: AgentId,
	kind: ReportKind,
	options: AdapterOptions,
	context: AdapterContext,
): Promise<AgentUsageRow[]> {
	switch (agent) {
		case 'claude':
			return loadClaudeRows(kind, options);
		case 'codex':
			return loadCodexRows(kind, options, context);
		case 'opencode':
			return loadOpenCodeRows(kind, options, context);
		case 'amp':
			return loadAmpRows(kind, options, context);
		case 'pi':
			return loadPiRows(kind, options, context);
		case 'grok':
			return loadGrokRows(kind, options, context);
	}
	return agent satisfies never;
}

if (import.meta.vitest != null) {
	describe('agent adapter aggregation', () => {
		it('treats rejected detector results as not detected', () => {
			expect(
				resolveDetectedAgents([
					{ status: 'fulfilled', value: true },
					{ status: 'rejected', reason: new Error('missing config') },
					{ status: 'fulfilled', value: false },
					{ status: 'fulfilled', value: true },
					{ status: 'rejected', reason: new Error('permission denied') },
				]),
			).toEqual([true, false, false, true, false]);
		});

		it('groups rows by period and keeps per-agent breakdown rows', () => {
			const rows = aggregateRowsByPeriod(
				[
					{
						...createEmptyRow('2026-01-02', 'codex'),
						inputTokens: 10,
						modelsUsed: ['sonnet-4'],
					},
					{
						...createEmptyRow('2026-01-02', 'claude'),
						outputTokens: 5,
						modelsUsed: ['opus-4'],
					},
				],
				(row) => row.period,
			);

			expect(rows).toHaveLength(1);
			expect(rows[0]).toMatchObject({
				period: '2026-01-02',
				agent: 'all',
				inputTokens: 10,
				outputTokens: 5,
				modelsUsed: ['opus-4', 'sonnet-4'],
				metadata: { agents: ['claude', 'codex'] },
			});
			expect(rows[0]!.agentBreakdowns).toHaveLength(2);
		});

		it('combines days from one agent into a single weekly table row', () => {
			const model = (modelName: string, inputTokens: number, cost: number) => ({
				modelName,
				inputTokens,
				cost,
				outputTokens: 0,
				cacheCreationTokens: 0,
				cacheReadTokens: 0,
			});
			const days = [
				{
					...createEmptyRow('2026-01-01', 'claude'),
					inputTokens: 5,
					totalCost: 1,
					modelsUsed: ['b'],
					modelBreakdowns: [{ ...model('b', 5, 1), storedCost: 1 }],
				},
				{
					...createEmptyRow('2026-01-02', 'claude'),
					inputTokens: 9,
					totalCost: 2,
					modelsUsed: ['a', 'b'],
					modelBreakdowns: [
						{ ...model('a', 2, 0), missingPricing: true },
						{ ...model('b', 7, 2), estimatedPricing: true },
					],
				},
				{
					...createEmptyRow('2026-01-02', 'codex'),
					inputTokens: 4,
					totalCost: 1,
					modelsUsed: ['c'],
				},
			];
			const original = structuredClone(days);
			const [week] = aggregateRowsByPeriod(days, () => '2025-12-29');
			expect(week).toMatchObject({
				inputTokens: 18,
				totalCost: 4,
				agentBreakdowns: [
					{ agent: 'claude', inputTokens: 14, totalCost: 3, modelsUsed: ['a', 'b'] },
					{ agent: 'codex', inputTokens: 4, totalCost: 1, modelsUsed: ['c'] },
				],
			});
			expect(week?.agentBreakdowns?.[0]?.modelBreakdowns).toEqual([
				{ ...model('b', 12, 3), storedCost: 1, estimatedPricing: true },
				{ ...model('a', 2, 0), missingPricing: true },
			]);
			const [summary] = aggregateRowsByPeriod(days, () => '2025-12-29', false);
			expect(summary?.agentBreakdowns).toBeUndefined();
			expect(summary?.modelBreakdowns).toEqual(week?.modelBreakdowns);
			expect(summary?.inputTokens).toBe(18);
			expect(days).toEqual(original);
		});

		it('defaults to every supported coding agent', () => {
			expect(resolveAllAgents({})).toEqual(['claude', 'codex', 'opencode', 'amp', 'pi', 'grok']);
		});
	});
}
