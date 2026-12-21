import type { LiteLLMModelPricing, LiteLLMPricingFetcher } from '@ccusage/internal/pricing';
import { Result } from '@praha/byethrow';
import grokPricing from '../../generated/grok-pricing.json' with { type: 'json' };

export const GROK_PROVIDER_PREFIXES = ['xai/', 'x-ai/'];

export function loadOfflineGrokPricing(): Promise<Record<string, LiteLLMModelPricing>> {
	// Match the CLI's built-in xAI rates for turn totals without recorded cost ticks.
	return Promise.resolve({
		...(grokPricing as Record<string, LiteLLMModelPricing>),
		'xai/grok-4.3': {
			...grokPricing['xai/grok-4.3'],
			cache_read_input_token_cost: 0.125e-6,
			cache_creation_input_token_cost_above_200k_tokens: 3.125e-6,
		},
		'xai/grok-4.7-fast': {
			input_cost_per_token: 4e-6,
			output_cost_per_token: 12e-6,
			cache_creation_input_token_cost: 4e-6,
			cache_read_input_token_cost: 1e-6,
			input_cost_per_token_above_200k_tokens: 6e-6,
			output_cost_per_token_above_200k_tokens: 18e-6,
			cache_creation_input_token_cost_above_200k_tokens: 6e-6,
			cache_read_input_token_cost_above_200k_tokens: 1.5e-6,
		},
	});
}

export function getGrokPricingCandidates(rawModel: string): string[] {
	const stripped = rawModel.trim();
	if (stripped === '') {
		return [];
	}
	const normalized = stripped.endsWith('-build-fast')
		? `${stripped.slice(0, -'-build-fast'.length)}-fast`
		: stripped.endsWith('-build')
			? stripped.slice(0, -'-build'.length)
			: stripped;
	const candidates: string[] = [];
	const push = (value: string): void => {
		if (!candidates.includes(value)) {
			candidates.push(value);
		}
	};
	push(stripped);
	push(`xai/${stripped}`);
	push(`x-ai/${stripped}`);
	push(normalized);
	push(`xai/${normalized}`);
	push(`x-ai/${normalized}`);
	return candidates;
}

export async function resolveGrokPricing(
	rawModel: string,
	fetcher: LiteLLMPricingFetcher,
): Promise<LiteLLMModelPricing | null> {
	for (const candidate of getGrokPricingCandidates(rawModel)) {
		const result = await fetcher.getModelPricing(candidate);
		if (Result.isFailure(result)) {
			throw result.error;
		}
		if (result.value != null) {
			return result.value;
		}
	}
	return null;
}

export function calculateGrokCost(
	entry: {
		model: string;
		inputTokens: number;
		outputTokens: number;
		cacheCreationTokens: number;
		cacheReadTokens: number;
	},
	pricing: LiteLLMModelPricing,
): number {
	const inputRate = pricing.input_cost_per_token ?? 0;
	const outputRate = pricing.output_cost_per_token ?? 0;
	const isGrok = entry.model.includes('grok');
	const cacheReadRate = pricing.cache_read_input_token_cost ?? inputRate * 0.25;
	const cacheCreationRate =
		pricing.cache_creation_input_token_cost ?? inputRate * (isGrok ? 1 : 1.25);
	return (
		entry.inputTokens * inputRate +
		entry.outputTokens * outputRate +
		entry.cacheCreationTokens * cacheCreationRate +
		entry.cacheReadTokens * cacheReadRate
	);
}
