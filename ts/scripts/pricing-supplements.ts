import type { LiteLLMModelPricing } from '../src/internal/pricing.ts';

// Keep the offline gaps and list-price corrections in sync with
// ccusage-core/src/pricing/builtin_pricing.rs when refreshing LiteLLM.
function rates(
	input: number,
	output: number,
	write: number,
	read: number,
	limit?: number,
): LiteLLMModelPricing {
	return {
		input_cost_per_token: input / 1e6,
		output_cost_per_token: output / 1e6,
		cache_creation_input_token_cost: write / 1e6,
		cache_read_input_token_cost: read / 1e6,
		max_input_tokens: limit,
	};
}

const sonnet = rates(3, 15, 3.75, 0.3, 200_000);
const opus = rates(15, 75, 18.75, 1.5, 200_000);
const haiku35 = rates(0.8, 4, 1, 0.08, 200_000);
export const claudeDefaults = {
	'claude-opus-4': opus,
	'claude-sonnet-4': sonnet,
	'claude-3-5-haiku': haiku35,
	'claude-3-5-haiku-20241022': haiku35,
	'claude-3-opus': opus,
	'claude-3-sonnet': sonnet,
	'claude-3-haiku': rates(0.25, 1.25, 0.3, 0.03, 200_000),
};

const qwen = rates(0.4, 4, 0.5, 0.08);
const qwenLong = {
	...qwen,
	long_context: { threshold: 256_000, ...rates(1.2, 12, 1.5, 0.24) },
};

export const defaults = {
	'moonshot/kimi-k2.5': rates(0.6, 3, 0.75, 0.1, 262_144),
	'moonshot/kimi-k2.6': rates(0.95, 4, 1.1875, 0.16, 262_144),
	'zai/glm-4.5': rates(0.6, 2.2, 0, 0.11),
	'zai/glm-4.5-x': rates(2.2, 8.9, 0, 0.45),
	'zai/glm-4.5-air': rates(0.2, 1.1, 0, 0.03),
	'zai/glm-4.5-airx': rates(1.1, 4.5, 0, 0.22),
	'zai/glm-4.5v': rates(0.6, 1.8, 0, 0.11),
	'zai/glm-4-32b-0414-128k': rates(0.1, 0.1, 0, 0),
	'zai/glm-4.5-flash': rates(0, 0, 0, 0),
	'glm-5-turbo': rates(1.2, 4, 0, 0.24),
	'qwen-plus-thinking': qwenLong,
	'qwen-plus-latest-thinking': qwenLong,
	'qwen-plus-2025-12-01-thinking': qwenLong,
	'qwen-plus-2025-09-11-thinking': qwenLong,
	'qwen-plus-2025-07-28-thinking': qwenLong,
	'qwen-plus-2025-07-14-thinking': qwen,
	'qwen-plus-2025-04-28-thinking': qwen,
	'qwen-turbo-thinking': rates(0.05, 0.5, 0.0625, 0.005),
	'qwen3-30b-a3b-thinking': rates(0.2, 2.4, 0.25, 0.02),
	'qwen3-14b-thinking': rates(0.35, 4.2, 0.4375, 0.035),
	'qwen3-8b-thinking': rates(0.18, 2.1, 0.225, 0.018),
};

export const listPrices = {
	'moonshot/kimi-k2-thinking': rates(0.6, 2.5, 0.6, 0.15, 262_144),
	'moonshot/kimi-k2-turbo-preview': rates(1.15, 8, 1.15, 0.15, 262_144),
	'deepseek/deepseek-v3.2': rates(0.28, 0.42, 0.28, 0.028),
	'gemini-2.0-flash': rates(0.1, 0.4, 0.1, 0.025),
	'qwen3-coder-plus': rates(1, 5, 1, 0.2),
};
