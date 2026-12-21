import type { LiteLLMPricingFetcher, LiteLLMModelPricing } from '@ccusage/internal/pricing';
import type { OpenCodeUsageEntry } from './schema.ts';
import { Result } from '@praha/byethrow';
import { regex } from 'arkregex';

const dottedClaudeModelRegex = regex('^(claude-(?:haiku|opus|sonnet)-\\d+)\\.(\\d+)(-.*)?$', 'u');
const compactClaudeModelRegex = regex('^(claude-(?:haiku|opus|sonnet)-\\d)(\\d)(-.*)?$', 'u');

const MODEL_ALIASES: Record<string, string> = {
	'gemini-3-pro-high': 'gemini-3-pro-preview',
	k2p6: 'kimi-k2.6',
};

function resolveModelName(modelName: string): string {
	return MODEL_ALIASES[modelName] ?? modelName;
}

function normalizeOpenCodeProviderID(providerID: string): string {
	const normalized = providerID.trim().toLowerCase().replaceAll('-', '_');
	if (
		normalized === 'vertex' ||
		normalized === 'vertex_ai' ||
		normalized === 'vertexai' ||
		normalized === 'google_vertex' ||
		normalized === 'google_vertex_ai'
	) {
		return 'vertex_ai';
	}
	return normalized;
}

function normalizeOpenCodeModelName(modelName: string): string {
	const resolved = resolveModelName(modelName);
	return resolved
		.replace(dottedClaudeModelRegex, '$1-$2$3')
		.replace(compactClaudeModelRegex, '$1-$2$3');
}

function createModelCandidatesForFields(model: string, providerID: string): string[] {
	const resolved = resolveModelName(model);
	const normalized = normalizeOpenCodeModelName(resolved);
	const baseCandidates = [model];
	if (resolved !== model) {
		baseCandidates.push(resolved);
	}
	if (normalized !== model && normalized !== resolved) {
		baseCandidates.push(normalized);
	}
	const candidates = [...baseCandidates];
	if (providerID !== 'unknown') {
		const providerPrefix = normalizeOpenCodeProviderID(providerID);
		candidates.push(...baseCandidates.map((candidate) => `${providerPrefix}/${candidate}`));
	}
	return Array.from(new Set(candidates));
}

function createModelCandidates(entry: OpenCodeUsageEntry): string[] {
	return createModelCandidatesForFields(entry.model, entry.providerID);
}

if (import.meta.vitest != null) {
	describe('createModelCandidates', () => {
		it('keeps both original and normalized model names before provider-prefixed candidates', () => {
			expect(
				createModelCandidates({
					timestamp: new Date('2026-05-01T00:00:00.000Z'),
					sessionID: 'session-a',
					usage: {
						inputTokens: 1,
						outputTokens: 1,
						cacheCreationInputTokens: 0,
						cacheReadInputTokens: 0,
					},
					reasoningTokens: 0,
					extraTotalTokens: 0,
					model: 'claude-sonnet-4.5',
					providerID: 'anthropic',
					costUSD: null,
					aggregate: false,
				}),
			).toEqual([
				'claude-sonnet-4.5',
				'claude-sonnet-4-5',
				'anthropic/claude-sonnet-4.5',
				'anthropic/claude-sonnet-4-5',
			]);
		});

		it('keeps the logged OpenCode alias before its resolved name', () => {
			expect(
				createModelCandidates({
					timestamp: new Date('2026-05-01T00:00:00.000Z'),
					sessionID: 'session-a',
					usage: {
						inputTokens: 1,
						outputTokens: 1,
						cacheCreationInputTokens: 0,
						cacheReadInputTokens: 0,
					},
					reasoningTokens: 0,
					extraTotalTokens: 0,
					model: 'k2p6',
					providerID: 'kimi-for-coding',
					costUSD: null,
					aggregate: false,
				}),
			).toEqual([
				'k2p6',
				'kimi-k2.6',
				'kimi_for_coding/k2p6',
				'kimi_for_coding/kimi-k2.6',
			]);
		});
	});
}

function baseCostFromPricing(
	tokens: {
		input_tokens: number;
		output_tokens: number;
		cache_creation_input_tokens: number;
		cache_read_input_tokens: number;
	},
	pricing: LiteLLMModelPricing,
): number {
	return (
		tokens.input_tokens * (pricing.input_cost_per_token ?? 0) +
		tokens.output_tokens * (pricing.output_cost_per_token ?? 0) +
		tokens.cache_creation_input_tokens * (pricing.cache_creation_input_token_cost ?? 0) +
		tokens.cache_read_input_tokens * (pricing.cache_read_input_token_cost ?? 0)
	);
}

export async function calculateOpenCodeCost(
	entry: OpenCodeUsageEntry,
	fetcher: LiteLLMPricingFetcher,
): Promise<number> {
	if (entry.costUSD != null && entry.costUSD > 0) {
		return entry.costUSD;
	}

	const tokens = {
		input_tokens: entry.usage.inputTokens,
		output_tokens: entry.usage.outputTokens + entry.reasoningTokens,
		cache_creation_input_tokens: entry.usage.cacheCreationInputTokens,
		cache_read_input_tokens: entry.usage.cacheReadInputTokens,
	};
	const breakdownTokens = {
		input_tokens: tokens.input_tokens,
		output_tokens: tokens.output_tokens,
		cache_creation_input_tokens: tokens.cache_creation_input_tokens,
		cache_read_input_tokens: tokens.cache_read_input_tokens,
	};

	for (const candidate of createModelCandidates(entry)) {
		if (entry.aggregate) {
			const pricingResult = await fetcher.getModelPricing(candidate);
			if (Result.isSuccess(pricingResult) && pricingResult.value != null) {
				return baseCostFromPricing(breakdownTokens, pricingResult.value);
			}
			continue;
		}
		const result = await fetcher.calculateCostFromTokens(tokens, candidate);
		if (Result.isSuccess(result)) {
			return result.value;
		}
	}

	return 0;
}
