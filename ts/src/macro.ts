import type { LiteLLMModelPricing } from '@ccusage/internal/pricing';
import claudePricing from './generated/claude-pricing.json' with { type: 'json' };

export function prefetchClaudePricing(): Record<string, LiteLLMModelPricing> {
	return claudePricing as Record<string, LiteLLMModelPricing>;
}
