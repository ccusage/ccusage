import type { LiteLLMModelPricing } from './pricing.ts';
import fast from '../../../rust/crates/ccusage-core/src/fast-multiplier-overrides.json' with { type: 'json' };
import flex from '../../../rust/crates/ccusage-core/src/flex-multiplier-overrides.json' with { type: 'json' };
import ultrafast from '../../../rust/crates/ccusage-core/src/ultrafast-multiplier-overrides.json' with { type: 'json' };

const overrides = { fast, flex, ultrafast };
type Speed = keyof typeof overrides;

const aliases = new Map([
	['gpt-reserve', 'gpt-5.6-luna'],
	['gpt-5-6', 'gpt-5.6-sol'],
	['gpt-5-3-spark', 'gpt-5.3-codex-spark'],
]);

export function normalisePricingKey(name: string): string {
	return name.toLowerCase().replace(/[.@]/g, '-');
}

export function pricingAlias(model: string): string | undefined {
	return aliases.get(normalisePricingKey(model));
}

const speedRates = new Map<Speed, Map<string, number>>();
function exactRates(speed: Speed) {
	let rates = speedRates.get(speed);
	if (rates == null) {
		rates = new Map(
			Object.entries(overrides[speed].exact).map(([key, rate]) => [normalisePricingKey(key), rate]),
		);
		speedRates.set(speed, rates);
	}
	return rates;
}

export function modelWithoutDate(model: string): string {
	return model.replace(/-(?:\d{8}|\d{4}-\d{2}-\d{2})$/, '');
}

// A partial date or an unrecognised variant can name a separately priced model.
const priceNeutralSuffix =
	/(?:\[[^\]]*\]|[-._:@](?:\d{8}|\d{4}-\d{2}-\d{2}|v\d+:\d+|minimal|low|medium|high|xhigh|extra-low|extra-high|latest|default|beta))$/;

export function withoutPriceNeutralSuffix(name: string): string {
	const suffix = priceNeutralSuffix.exec(name);
	if (suffix != null) return name.slice(0, suffix.index);
	if (name.includes('claude-')) return name.replace(/[-._:@]thinking$/, '');
	if (name.includes('grok-')) return name.replace(/[-._:@](?:non-)?reasoning$/, '');
	return name;
}

function matchesModelSuffix(part: string, base: string): boolean {
	const index = part.lastIndexOf(base);
	if (index < 0 || (index > 0 && /[\p{L}\p{N}]$/u.test(part.slice(0, index)))) return false;
	const next = part[index + base.length];
	return next == null || next === '-';
}

export function speedMultiplier(model: string, pricing: LiteLLMModelPricing, speed: Speed): number {
	const published = pricing.provider_specific_entry?.[speed];
	if (published != null) return published;
	const rates = exactRates(speed);
	const prefixes = overrides[speed].normalized_prefix;
	for (const component of model.toLowerCase().replaceAll('@', '.').split(/[/:]/)) {
		for (let start = 0; start < component.length;) {
			const part = component.slice(start);
			const normalised = normalisePricingKey(part);
			const base = modelWithoutDate(normalised);
			const alias = pricingAlias(base);
			const exact =
				rates.get(normalised) ?? rates.get(alias == null ? base : normalisePricingKey(alias));
			if (exact != null) return exact;
			for (const [prefix, value] of Object.entries(prefixes)) {
				if (matchesModelSuffix(normalised, prefix)) return value;
			}
			const dot = component.indexOf('.', start);
			if (dot === -1) break;
			start = dot + 1;
		}
	}
	return 1;
}
