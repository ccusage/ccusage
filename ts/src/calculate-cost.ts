/**
 * @fileoverview Cost calculation utilities for usage data analysis
 *
 * This module provides functions for calculating costs and aggregating token usage
 * across different time periods and models. It handles both pre-calculated costs
 * and dynamic cost calculations based on model pricing.
 *
 * @module calculate-cost
 */

import type { DailyUsage, SessionUsage } from './adapter/claude/data-loader.ts';
import type { AgentModelBreakdown, AgentUsageRow } from './adapter/types.ts';
import { compareStrings } from '@ccusage/internal/sort';
import type { AggregatedTokenCounts } from './token-utils.ts';
import { getTotalTokens } from './token-utils.ts';
import {
	createActivityDate,
	createDailyDate,
	createModelName,
	createProjectPath,
	createSessionId,
	createVersion,
} from './types.ts';

/**
 * Alias for AggregatedTokenCounts from shared utilities
 * @deprecated Use AggregatedTokenCounts from token-utils.ts instead
 */
type TokenData = AggregatedTokenCounts;

/**
 * Token totals including cost information
 */
type TokenTotals = TokenData & {
	totalCost: number;
};

/**
 * Complete totals object with token counts, cost, and total token sum
 */
type TotalsObject = TokenTotals & {
	totalTokens: number;
};

type SummaryRow = TokenTotals & {
	modelBreakdowns?: readonly AgentModelBreakdown[];
};

type PricingSummary = {
	unpricedModels?: string[];
	estimatedModels?: string[];
};

export function calculateTotals(data: readonly SummaryRow[]): TokenTotals & PricingSummary {
	const totals: TokenTotals & PricingSummary = {
		inputTokens: 0,
		outputTokens: 0,
		cacheCreationTokens: 0,
		cacheReadTokens: 0,
		totalCost: 0,
	};
	const unpriced = new Set<string>();
	const estimated = new Set<string>();
	for (const item of data) {
		totals.inputTokens += item.inputTokens;
		totals.outputTokens += item.outputTokens;
		totals.cacheCreationTokens += item.cacheCreationTokens;
		totals.cacheReadTokens += item.cacheReadTokens;
		totals.totalCost += item.totalCost;
		for (const model of item.modelBreakdowns ?? []) {
			if (model.missingPricing) unpriced.add(model.modelName);
			if (model.estimatedPricing) estimated.add(model.modelName);
		}
	}
	if (unpriced.size > 0) totals.unpricedModels = [...unpriced].sort(compareStrings);
	if (estimated.size > 0) totals.estimatedModels = [...estimated].sort(compareStrings);
	return totals;
}

export function calculateReportTotals(
	rows: readonly AgentUsageRow[],
	includeCredits = false,
): TotalsObject & PricingSummary & { credits?: number } {
	const { totalCost, ...counts } = calculateTotals(rows);
	let totalTokens = 0;
	let credits: number | undefined;
	for (const row of rows) {
		// Some providers report extra tokens that have no input or output breakdown.
		totalTokens += row.totalTokens;
		if (includeCredits && typeof row.metadata?.credits === 'number') {
			credits = (credits ?? 0) + row.metadata.credits;
		}
	}
	return { ...counts, totalTokens, ...(credits == null ? {} : { credits }), totalCost };
}

// Re-export getTotalTokens from shared utilities for backward compatibility
export { getTotalTokens };

/**
 * Creates a complete totals object by adding total token count to existing totals
 * @param totals - Token totals with cost information
 * @returns Complete totals object including total token sum
 */
export function createTotalsObject(
	totals: TokenTotals & PricingSummary,
): TotalsObject & PricingSummary {
	return {
		...totals,
		totalTokens: getTotalTokens(totals),
	};
}

if (import.meta.vitest != null) {
	describe('token aggregation utilities', () => {
		it('calculateTotals should aggregate daily usage data', () => {
			const dailyData: DailyUsage[] = [
				{
					date: createDailyDate('2024-01-01'),
					inputTokens: 100,
					outputTokens: 50,
					cacheCreationTokens: 25,
					cacheReadTokens: 10,
					totalCost: 0.01,
					modelsUsed: [createModelName('claude-sonnet-4-20250514')],
					modelBreakdowns: [],
				},
				{
					date: createDailyDate('2024-01-02'),
					inputTokens: 200,
					outputTokens: 100,
					cacheCreationTokens: 50,
					cacheReadTokens: 20,
					totalCost: 0.02,
					modelsUsed: [createModelName('claude-opus-4-20250514')],
					modelBreakdowns: [],
				},
			];

			const totals = calculateTotals(dailyData);
			expect(totals.inputTokens).toBe(300);
			expect(totals.outputTokens).toBe(150);
			expect(totals.cacheCreationTokens).toBe(75);
			expect(totals.cacheReadTokens).toBe(30);
			expect(totals.totalCost).toBeCloseTo(0.03);
		});

		it('calculateTotals should aggregate session usage data', () => {
			const sessionData: SessionUsage[] = [
				{
					sessionId: createSessionId('session-1'),
					projectPath: createProjectPath('project/path'),
					inputTokens: 100,
					outputTokens: 50,
					cacheCreationTokens: 25,
					cacheReadTokens: 10,
					totalCost: 0.01,
					lastActivity: createActivityDate('2024-01-01'),
					versions: [createVersion('1.0.3')],
					modelsUsed: [createModelName('claude-sonnet-4-20250514')],
					modelBreakdowns: [],
				},
				{
					sessionId: createSessionId('session-2'),
					projectPath: createProjectPath('project/path'),
					inputTokens: 200,
					outputTokens: 100,
					cacheCreationTokens: 50,
					cacheReadTokens: 20,
					totalCost: 0.02,
					lastActivity: createActivityDate('2024-01-02'),
					versions: [createVersion('1.0.3'), createVersion('1.0.4')],
					modelsUsed: [createModelName('claude-opus-4-20250514')],
					modelBreakdowns: [],
				},
			];

			const totals = calculateTotals(sessionData);
			expect(totals.inputTokens).toBe(300);
			expect(totals.outputTokens).toBe(150);
			expect(totals.cacheCreationTokens).toBe(75);
			expect(totals.cacheReadTokens).toBe(30);
			expect(totals.totalCost).toBeCloseTo(0.03);
		});

		it('getTotalTokens should sum all token types', () => {
			const tokens = {
				inputTokens: 100,
				outputTokens: 50,
				cacheCreationTokens: 25,
				cacheReadTokens: 10,
			};

			const total = getTotalTokens(tokens);
			expect(total).toBe(185);
		});

		it('getTotalTokens should handle zero values', () => {
			const tokens = {
				inputTokens: 0,
				outputTokens: 0,
				cacheCreationTokens: 0,
				cacheReadTokens: 0,
			};

			const total = getTotalTokens(tokens);
			expect(total).toBe(0);
		});

		it('createTotalsObject should create complete totals object', () => {
			const totals = {
				inputTokens: 100,
				outputTokens: 50,
				cacheCreationTokens: 25,
				cacheReadTokens: 10,
				totalCost: 0.01,
			};

			const totalsObject = createTotalsObject(totals);
			expect(totalsObject).toEqual({
				inputTokens: 100,
				outputTokens: 50,
				cacheCreationTokens: 25,
				cacheReadTokens: 10,
				totalTokens: 185,
				totalCost: 0.01,
			});
		});

		it('reports unpriced models once in sorted order for the whole period', () => {
			const breakdown = (modelName: string, missingPricing: boolean) => ({
				modelName,
				missingPricing,
				inputTokens: 1,
				outputTokens: 0,
				cacheCreationTokens: 0,
				cacheReadTokens: 0,
				cost: 0,
			});
			const row = {
				inputTokens: 2,
				outputTokens: 0,
				cacheCreationTokens: 0,
				cacheReadTokens: 0,
				totalCost: 0,
			};
			const totals = calculateTotals([
				{ ...row, modelBreakdowns: [breakdown('z', true), breakdown('m', false)] },
				{ ...row, modelBreakdowns: [breakdown('a', true), breakdown('z', true)] },
			]);
			expect(totals.unpricedModels).toEqual(['a', 'z']);
		});

		it('calculateTotals should handle empty array', () => {
			const totals = calculateTotals([]);
			expect(totals).toEqual({
				inputTokens: 0,
				outputTokens: 0,
				cacheCreationTokens: 0,
				cacheReadTokens: 0,
				totalCost: 0,
			});
		});
	});
}
