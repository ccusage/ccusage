import type { LiteLLMModelPricing, LiteLLMPricingFetcher } from '@ccusage/internal/pricing';
import type {
	CodexModelUsage,
	CodexPricedUsage,
	CodexServiceTier,
	CodexSpeed,
	CodexUsageBucket,
} from './types.ts';
import path from 'node:path';
import { readTextFile } from '@ccusage/internal/fs';
import { Result } from '@praha/byethrow';
import {
	catalogueRate,
	contextTier,
	perMillion,
	secondaryPricing,
	withCacheRates,
} from '../../internal/model-catalogue.ts';
import { modelWithoutDate, pricingAlias, speedMultiplier } from '@ccusage/internal/speed';
import { parseCodexServiceTier } from './parser.ts';
import { tierBit } from './dedupe.ts';
import { prefetchCodexPricing } from './pricing-macro.ts';

const MILLION = 1_000_000;
export const CODEX_PROVIDER_PREFIXES = ['openai/', 'azure/', 'openrouter/openai/'];
const PREFETCHED_CODEX_PRICING = prefetchCodexPricing();
const CODEX_MODEL_ALIASES_MAP = new Map<string, string>([
	['gpt-5-codex', 'gpt-5'],
	['gpt-5.3-codex', 'gpt-5.2-codex'],
]);
function toPerMillion(value: number | undefined): number {
	return (value ?? 0) * MILLION;
}

export async function loadOfflineCodexPricing(): Promise<Record<string, LiteLLMModelPricing>> {
	return PREFETCHED_CODEX_PRICING;
}

function hasNonZeroTokenPricing(pricing: LiteLLMModelPricing): boolean {
	return (
		(pricing.input_cost_per_token ?? 0) > 0 ||
		(pricing.output_cost_per_token ?? 0) > 0 ||
		(pricing.cache_read_input_token_cost ?? 0) > 0
	);
}

function tokenRates(pricing: LiteLLMModelPricing) {
	return {
		inputCostPerMToken: toPerMillion(pricing.input_cost_per_token),
		cachedInputCostPerMToken: toPerMillion(pricing.cache_read_input_token_cost),
		cacheCreationCostPerMToken: toPerMillion(pricing.cache_creation_input_token_cost),
		outputCostPerMToken: toPerMillion(pricing.output_cost_per_token),
	};
}

type TokenRates = ReturnType<typeof tokenRates>;
type CodexPricing = TokenRates & {
	model: string;
	rates: LiteLLMModelPricing | null;
	longContext?: TokenRates & { threshold: number };
};

function tokenCost(usage: CodexModelUsage, pricing: TokenRates): number {
	const writes = usage.cacheCreationTokens ?? 0;
	const input = Math.max(usage.inputTokens - usage.cachedInputTokens - writes, 0);
	return (
		(input / MILLION) * pricing.inputCostPerMToken +
		(usage.cachedInputTokens / MILLION) * pricing.cachedInputCostPerMToken +
		(writes / MILLION) * pricing.cacheCreationCostPerMToken +
		(usage.outputTokens / MILLION) * pricing.outputCostPerMToken
	);
}

function bucketCost(usage: CodexUsageBucket, pricing: CodexPricing): number {
	const base = tokenCost(usage, pricing);
	const long = usage.longContext;
	if (long == null || pricing.longContext == null) return base;
	return base - tokenCost(long, pricing) + tokenCost(long, pricing.longContext);
}

export function calculateCodexCostUSD(usage: CodexPricedUsage, pricing: CodexPricing): number {
	let cost = bucketCost(usage, pricing);
	if (usage.tiers != null && pricing.rates != null) {
		for (const [bits, bucket] of usage.tiers) {
			let multiplier = bits & tierBit('standard') ? 1 : 0;
			for (const speed of ['fast', 'flex', 'ultrafast'] as const) {
				if (bits & tierBit(speed)) {
					multiplier = Math.max(multiplier, speedMultiplier(pricing.model, pricing.rates, speed));
				}
			}
			cost += bucketCost(bucket, pricing) * (multiplier - 1);
		}
	}
	return cost;
}

export function resolveCodexSpeed(value: string | undefined): CodexSpeed {
	if (value == null || value === '' || value === 'auto') {
		return 'auto';
	}
	if (value === 'standard' || value === 'fast' || value === 'flex') {
		return value;
	}
	throw new Error('Invalid speed option. Use auto, standard, fast or flex.');
}

function readTier(value: unknown): CodexServiceTier | undefined {
	return typeof value === 'string' ? parseCodexServiceTier(value) : undefined;
}

export async function configuredServiceTier(home: string): Promise<CodexServiceTier | undefined> {
	let text: string;
	try {
		text = await readTextFile(path.join(home, 'config.toml'));
	} catch {
		return undefined;
	}
	if (typeof Bun === 'undefined') throw new Error('Reading Codex config.toml requires Bun');
	try {
		const config = Bun.TOML.parse(text) as Record<string, unknown>;
		const profiles = config.profiles;
		if (typeof config.profile === 'string' && profiles != null && typeof profiles === 'object') {
			const profile = (profiles as Record<string, unknown>)[config.profile];
			if (profile != null && typeof profile === 'object' && 'service_tier' in profile) {
				return readTier(profile.service_tier);
			}
		}
		return readTier(config.service_tier);
	} catch {
		return undefined;
	}
}

function listedSnapshot(prices: ReadonlyMap<string, LiteLLMModelPricing>, key: string) {
	// A dated rollout may only have a provider-qualified listing. Match the complete model segment.
	let best: string | undefined;
	const suffix = '/' + key;
	for (const name of prices.keys()) {
		if (!name.endsWith(suffix)) continue;
		if (best == null || name.length > best.length || (name.length === best.length && name < best)) {
			best = name;
		}
	}
	return best == null ? undefined : prices.get(best);
}

export async function getCodexPricing(
	model: string,
	fetcher: LiteLLMPricingFetcher,
): Promise<CodexPricing> {
	const prices = await Result.unwrap(fetcher.fetchModelPricing());
	const key = model.toLowerCase();
	const base = modelWithoutDate(key);
	const last = key.slice(key.lastIndexOf('/') + 1);
	const bare = last.replace(/^.*[.@:](?=gpt[-.@])/, '');
	const canonical = pricingAlias(base) ?? modelWithoutDate(bare);

	// Keep a listed snapshot's own rate before stripping its date. Regional and
	// dotted host listings can differ from the unqualified model's price.
	let pricing = catalogueRate(prices, key);
	if (pricing == null && base !== key) {
		pricing = catalogueRate(prices, bare) ?? catalogueRate(prices, base);
		if (pricing == null && key === bare) pricing = listedSnapshot(prices, key);
	}
	if (pricing == null && last !== bare) {
		const hosted = await secondaryPricing(key);
		if (hosted != null) pricing = perMillion(hosted);
	}
	pricing ??= catalogueRate(prices, canonical);
	const fallback = CODEX_MODEL_ALIASES_MAP.get(canonical);
	if (fallback != null && (pricing == null || !hasNonZeroTokenPricing(pricing))) {
		const row = prices.get(fallback);
		if (row != null && hasNonZeroTokenPricing(row)) pricing = row;
	}
	if (pricing == null) {
		const secondary =
			(await secondaryPricing(key, true)) ??
			(base !== key ? await secondaryPricing(base) : undefined) ??
			(key !== canonical ? await secondaryPricing(canonical) : undefined);
		if (secondary != null) pricing = perMillion(secondary);
	}

	if (pricing == null) return { model, rates: null, ...tokenRates({}) };
	const rates = withCacheRates(canonical, pricing);
	const tierKey = catalogueRate(prices, base) != null ? base : canonical;
	const embedded = PREFETCHED_CODEX_PRICING[tierKey];
	const tier =
		pricing.long_context ?? (embedded == null ? await contextTier(tierKey) : embedded.long_context);
	return {
		model,
		rates,
		...tokenRates(rates),
		longContext: tier == null ? undefined : { threshold: tier.threshold, ...tokenRates(tier) },
	};
}
