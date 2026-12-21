import type { LiteLLMModelPricing } from '@ccusage/internal/pricing';
import ampPricing from '../../generated/amp-pricing.json' with { type: 'json' };

export function prefetchAmpPricing(): Record<string, LiteLLMModelPricing> {
	return ampPricing as Record<string, LiteLLMModelPricing>;
}
