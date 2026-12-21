import type { LiteLLMModelPricing } from '@ccusage/internal/pricing';
import codexPricing from '../../generated/codex-pricing.json' with { type: 'json' };

export function prefetchCodexPricing(): Record<string, LiteLLMModelPricing> {
	return codexPricing as Record<string, LiteLLMModelPricing>;
}
