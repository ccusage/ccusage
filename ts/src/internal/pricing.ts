import { Result } from '@praha/byethrow';
import * as v from 'valibot';
import { withCacheRates } from './model-catalogue.ts';
import { speedMultiplier, withoutPriceNeutralSuffix } from './speed.ts';

export const LITELLM_PRICING_URL =
	'https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json';

/**
 * Default token threshold for tiered pricing in 1M context window models.
 * LiteLLM's pricing schema hard-codes this threshold in field names
 * (e.g., `input_cost_per_token_above_200k_tokens`).
 * The threshold parameter in calculateTieredCost allows flexibility for
 * future models that may use different thresholds.
 */
const DEFAULT_TIERED_THRESHOLD = 200_000;

type WholeRequestLongContextRates = {
	threshold: number;
	input: number;
	output: number;
	cacheCreate: number;
	cacheCreate1h: number;
	cacheRead: number;
};

const SONNET_4_LONG_CONTEXT: WholeRequestLongContextRates = {
	threshold: 200_000,
	input: 6e-6,
	output: 22.5e-6,
	cacheCreate: 7.5e-6,
	cacheCreate1h: 12e-6,
	cacheRead: 0.6e-6,
};

const HAIKU_5_5_LONG_CONTEXT: WholeRequestLongContextRates = {
	threshold: 100_000,
	input: 0.5e-6,
	output: 2.5e-6,
	cacheCreate: 0.625e-6,
	cacheCreate1h: 1e-6,
	cacheRead: 0.05e-6,
};

export function wholeRequestLongContextRates(
	modelName: string | undefined,
	pricing: LiteLLMModelPricing,
): WholeRequestLongContextRates | null {
	if (modelName == null || !modelName.toLowerCase().includes('claude-')) return null;
	const listed = claudeModel(modelName);
	let model = listed.replace(CLAUDE_PREFIX, '');
	const direct = listed === model;
	for (;;) {
		const next = withoutPriceNeutralSuffix(model);
		if (next === model) break;
		model = next;
	}
	if (model !== 'claude-sonnet-4-5' && model !== 'claude-sonnet-4' && model !== 'claude-haiku-5-5')
		return null;
	// Regional Bedrock listings can have their own rates for the entire request.
	if (
		model !== 'claude-haiku-5-5' &&
		(direct || (pricing.input_cost_per_token === 3e-6 && pricing.output_cost_per_token === 15e-6))
	)
		return SONNET_4_LONG_CONTEXT;
	if (
		model === 'claude-haiku-5-5' &&
		(direct ||
			(pricing.input_cost_per_token === 0.1e-6 && pricing.output_cost_per_token === 0.5e-6))
	)
		return HAIKU_5_5_LONG_CONTEXT;

	const tier = pricing.long_context;
	const input = pricing.input_cost_per_token_above_200k_tokens ?? tier?.input_cost_per_token;
	if (input == null) return null;
	return {
		threshold: tier?.threshold ?? DEFAULT_TIERED_THRESHOLD,
		input,
		output:
			pricing.output_cost_per_token_above_200k_tokens ??
			tier?.output_cost_per_token ??
			pricing.output_cost_per_token ??
			0,
		cacheCreate:
			pricing.cache_creation_input_token_cost_above_200k_tokens ??
			tier?.cache_creation_input_token_cost ??
			input * 1.25,
		cacheCreate1h: pricing.cache_creation_input_token_cost_above_1hr_above_200k_tokens ?? input * 2,
		cacheRead:
			pricing.cache_read_input_token_cost_above_200k_tokens ??
			tier?.cache_read_input_token_cost ??
			input * 0.1,
	};
}

function calculateTieredCost(
	totalTokens: number | undefined,
	basePrice: number | undefined,
	tieredPrice: number | undefined,
): number {
	if (totalTokens == null || totalTokens <= 0) {
		return 0;
	}

	if (totalTokens > DEFAULT_TIERED_THRESHOLD && tieredPrice != null) {
		let tieredCost = (totalTokens - DEFAULT_TIERED_THRESHOLD) * tieredPrice;
		if (basePrice != null) {
			tieredCost += DEFAULT_TIERED_THRESHOLD * basePrice;
		}
		return tieredCost;
	}

	if (basePrice != null) {
		return totalTokens * basePrice;
	}

	return 0;
}

/**
 * LiteLLM Model Pricing Schema
 *
 * ⚠️ TIERED PRICING NOTE:
 * Different models use different token thresholds for tiered pricing:
 * - Claude/Anthropic: 200k tokens (implemented in calculateTieredCost)
 * - Gemini: 128k tokens (schema fields only, NOT implemented in calculations)
 * - GPT/OpenAI: No tiered pricing (flat rate)
 *
 * When adding support for new models:
 * 1. Check if model has tiered pricing in LiteLLM data
 * 2. Verify the threshold value
 * 3. Update calculateTieredCost logic if threshold differs from 200k
 * 4. Add tests for tiered pricing boundaries
 */
export const liteLLMModelPricingSchema = v.object({
	input_cost_per_token: v.optional(v.number()),
	output_cost_per_token: v.optional(v.number()),
	cache_creation_input_token_cost: v.optional(v.number()),
	cache_creation_input_token_cost_above_1hr: v.optional(v.number()),
	cache_read_input_token_cost: v.optional(v.number()),
	max_tokens: v.optional(v.number()),
	max_input_tokens: v.optional(v.number()),
	max_output_tokens: v.optional(v.number()),
	long_context: v.optional(
		v.object({
			threshold: v.number(),
			input_cost_per_token: v.number(),
			output_cost_per_token: v.number(),
			cache_creation_input_token_cost: v.number(),
			cache_read_input_token_cost: v.number(),
		}),
	),
	// Claude/Anthropic: 1M context window pricing (200k threshold)
	input_cost_per_token_above_200k_tokens: v.optional(v.number()),
	output_cost_per_token_above_200k_tokens: v.optional(v.number()),
	cache_creation_input_token_cost_above_200k_tokens: v.optional(v.number()),
	cache_creation_input_token_cost_above_1hr_above_200k_tokens: v.optional(v.number()),
	cache_read_input_token_cost_above_200k_tokens: v.optional(v.number()),
	// Gemini: Tiered pricing (128k threshold) - NOT implemented in calculations
	input_cost_per_token_above_128k_tokens: v.optional(v.number()),
	output_cost_per_token_above_128k_tokens: v.optional(v.number()),
	// Provider-specific pricing multipliers (e.g., fast mode, regional pricing)
	provider_specific_entry: v.optional(
		v.object({
			fast: v.optional(v.number()),
			flex: v.optional(v.number()),
			ultrafast: v.optional(v.number()),
		}),
	),
});

export type LiteLLMModelPricing = v.InferOutput<typeof liteLLMModelPricingSchema>;

export type PricingLogger = {
	debug: (...args: unknown[]) => void;
	error: (...args: unknown[]) => void;
	info: (...args: unknown[]) => void;
	warn: (...args: unknown[]) => void;
};

export type LiteLLMPricingFetcherOptions = {
	logger?: PricingLogger;
	offline?: boolean;
	offlineLoader?: () => Promise<Record<string, LiteLLMModelPricing>>;
	url?: string;
	providerPrefixes?: string[];
};

const DEFAULT_PROVIDER_PREFIXES = [
	'anthropic/',
	'claude-3-5-',
	'claude-3-',
	'claude-',
	'openai/',
	'azure/',
	'openrouter/openai/',
];

function createLogger(logger?: PricingLogger): PricingLogger {
	if (logger != null) {
		return logger;
	}

	return {
		debug: () => {},
		error: () => {},
		info: () => {},
		warn: () => {},
	};
}

const CLAUDE_PREFIX = /^(?:[a-z0-9-]+\.)?anthropic\.(?=claude-)/;
const CLAUDE_HOST = /^(?:vertex_ai|anthropic|bedrock)\//;

function claudeModel(name: string): string {
	return name
		.trim()
		.toLowerCase()
		.replace(CLAUDE_HOST, '')
		.replace(/(claude-(?:haiku|opus|sonnet)-\d+)\.(\d+)/, '$1-$2');
}

export function claudePricingKey(name: string): string {
	return claudeModel(name).replace(/@default$|-v\d+:\d+$/, '');
}

function claudeRate(
	prices: ReadonlyMap<string, LiteLLMModelPricing>,
	model: string,
): LiteLLMModelPricing | null {
	let id = claudeModel(model);
	for (;;) {
		const listed =
			prices.get(id) ??
			prices.get(`anthropic/${id}`) ??
			prices.get(`anthropic.${id}`) ??
			prices.get(`anthropic.${id}-v1:0`);
		if (listed != null) return listed;
		const next = withoutPriceNeutralSuffix(id);
		if (next === id) break;
		id = next;
	}
	const base = id.replace(CLAUDE_PREFIX, '');
	return (
		prices.get(base) ??
		prices.get(`anthropic/${base}`) ??
		prices.get(`anthropic.${base}-v1:0`) ??
		null
	);
}

export function findModelPricing(
	prices: ReadonlyMap<string, LiteLLMModelPricing>,
	model: string,
	prefixes: readonly string[] = DEFAULT_PROVIDER_PREFIXES,
): LiteLLMModelPricing | null {
	const direct = prices.get(model);
	const lower = model.toLowerCase();
	if (lower.includes('claude-')) {
		const row = direct ?? prices.get(lower) ?? claudeRate(prices, lower);
		if (row == null || (row.input_cost_per_token == null && row.output_cost_per_token == null))
			return null;
		return withCacheRates(lower, row);
	}
	if (direct != null) return direct;
	for (const prefix of prefixes) {
		const prefixed = prices.get(prefix + model);
		if (prefixed != null) return prefixed;
	}
	let closest: LiteLLMModelPricing | null = null;
	let distance = Infinity;
	for (const [key, value] of prices) {
		const comparison = key.toLowerCase();
		const difference = Math.abs(comparison.length - lower.length);
		if (difference < distance && (comparison.includes(lower) || lower.includes(comparison))) {
			closest = value;
			distance = difference;
		}
	}
	return closest;
}

export class LiteLLMPricingFetcher implements Disposable {
	private cachedPricing: Map<string, LiteLLMModelPricing> | null = null;
	private pricingLoadPromise: ReturnType<LiteLLMPricingFetcher['loadPricing']> | null = null;
	private readonly modelPricingCache = new Map<string, LiteLLMModelPricing | null>();
	private readonly logger: PricingLogger;
	private readonly offline: boolean;
	private readonly offlineLoader?: () => Promise<Record<string, LiteLLMModelPricing>>;
	private readonly url: string;
	private readonly providerPrefixes: string[];

	constructor(options: LiteLLMPricingFetcherOptions = {}) {
		this.logger = createLogger(options.logger);
		this.offline = Boolean(options.offline);
		this.offlineLoader = options.offlineLoader;
		this.url = options.url ?? LITELLM_PRICING_URL;
		this.providerPrefixes = options.providerPrefixes ?? DEFAULT_PROVIDER_PREFIXES;
	}

	[Symbol.dispose](): void {
		this.clearCache();
	}

	clearCache(): void {
		this.cachedPricing = null;
		this.pricingLoadPromise = null;
		this.modelPricingCache.clear();
	}

	private loadOfflinePricing = Result.fn({
		try: async () => {
			if (this.offlineLoader == null) {
				throw new Error('Offline loader was not provided');
			}

			const pricing = new Map(Object.entries(await this.offlineLoader()));
			this.cachedPricing = pricing;
			return pricing;
		},
		catch: (error) => new Error('Failed to load offline pricing data', { cause: error }),
	});

	private async handleFallbackToCachedPricing(originalError: unknown) {
		this.logger.warn(
			'Failed to fetch model pricing from LiteLLM, falling back to cached pricing data',
		);
		this.logger.debug('Fetch error details:', originalError);
		return Result.pipe(
			this.loadOfflinePricing(),
			Result.inspect((pricing) => {
				this.logger.info(`Using cached pricing data for ${pricing.size} models`);
			}),
			Result.inspectError((error) => {
				this.logger.error('Failed to load cached pricing data as fallback:', error);
				this.logger.error('Original fetch error:', originalError);
			}),
		);
	}

	private async loadPricing() {
		if (this.offline) {
			return this.loadOfflinePricing();
		}

		this.logger.warn('Fetching latest model pricing from LiteLLM...');
		return Result.pipe(
			Result.try({
				try: async () => fetch(this.url),
				catch: (error) => new Error('Failed to fetch model pricing from LiteLLM', { cause: error }),
			}),
			Result.andThrough((response) => {
				if (!response.ok) {
					return Result.fail(new Error(`Failed to fetch pricing data: ${response.statusText}`));
				}
				return Result.succeed();
			}),
			Result.andThen(async (response) =>
				Result.try({
					try: async () => response.json() as Promise<Record<string, unknown>>,
					catch: (error) => new Error('Failed to parse pricing data', { cause: error }),
				}),
			),
			Result.map((data) => {
				const pricing = new Map<string, LiteLLMModelPricing>();
				for (const [modelName, modelData] of Object.entries(data)) {
					if (typeof modelData !== 'object' || modelData == null) {
						continue;
					}

					const parsed = v.safeParse(liteLLMModelPricingSchema, modelData);
					if (!parsed.success) {
						continue;
					}

					pricing.set(modelName, parsed.output);
				}
				return pricing;
			}),
			Result.inspect((pricing) => {
				this.cachedPricing = pricing;
				this.logger.info(`Loaded pricing for ${pricing.size} models`);
			}),
			Result.orElse(async (error) => this.handleFallbackToCachedPricing(error)),
		);
	}

	private async ensurePricingLoaded() {
		if (this.cachedPricing != null) {
			return Result.succeed(this.cachedPricing);
		}

		this.pricingLoadPromise ??= Result.pipe(
			this.loadPricing(),
			Result.inspectError(() => {
				this.pricingLoadPromise = null;
			}),
		);
		return this.pricingLoadPromise;
	}

	async fetchModelPricing() {
		return this.ensurePricingLoaded();
	}

	async getModelPricing(modelName: string) {
		if (this.modelPricingCache.has(modelName)) {
			return Result.succeed(this.modelPricingCache.get(modelName) ?? null);
		}

		return Result.pipe(
			this.ensurePricingLoaded(),
			Result.map((pricing) => {
				const match = findModelPricing(pricing, modelName, this.providerPrefixes);
				this.modelPricingCache.set(modelName, match);
				return match;
			}),
		);
	}

	async getModelContextLimit(modelName: string) {
		return Result.pipe(
			this.getModelPricing(modelName),
			Result.map((pricing) => pricing?.max_input_tokens ?? null),
		);
	}

	/**
	 * Calculate the total cost for token usage based on model pricing
	 *
	 * Supports tiered pricing for 1M context window models where tokens
	 * above a threshold (default 200k) are charged at a different rate.
	 * Handles all token types: input, output, cache creation, and cache read.
	 *
	 * @param tokens - Token counts for different types
	 * @param tokens.input_tokens - Number of input tokens
	 * @param tokens.output_tokens - Number of output tokens
	 * @param tokens.cache_creation_input_tokens - Number of cache creation input tokens
	 * @param tokens.cache_read_input_tokens - Number of cache read input tokens
	 * @param pricing - Model pricing information from LiteLLM
	 * @returns Total cost in USD
	 */
	calculateCostFromPricing(
		tokens: {
			input_tokens: number;
			output_tokens: number;
			cache_creation_input_tokens?: number;
			cache_read_input_tokens?: number;
			cache_creation_1h_tokens?: number;
		},
		pricing: LiteLLMModelPricing,
		options?: { modelName?: string; speed?: 'standard' | 'fast' },
	): number {
		const cacheCreationTokens = tokens.cache_creation_input_tokens ?? 0;
		const cacheCreation1hTokens = Math.min(
			tokens.cache_creation_1h_tokens ?? 0,
			cacheCreationTokens,
		);
		const cacheCreation5mTokens = cacheCreationTokens - cacheCreation1hTokens;

		const multiplier =
			options?.speed === 'fast' && options.modelName != null
				? speedMultiplier(options.modelName, pricing, 'fast')
				: 1;
		const contextTokens =
			tokens.input_tokens + (tokens.cache_read_input_tokens ?? 0) + cacheCreationTokens;
		const longContext =
			contextTokens > HAIKU_5_5_LONG_CONTEXT.threshold ||
			tokens.output_tokens > DEFAULT_TIERED_THRESHOLD
				? wholeRequestLongContextRates(options?.modelName, pricing)
				: null;
		if (longContext != null && contextTokens > longContext.threshold) {
			return (
				multiplier *
				(tokens.input_tokens * longContext.input +
					tokens.output_tokens * longContext.output +
					cacheCreation5mTokens * longContext.cacheCreate +
					cacheCreation1hTokens * longContext.cacheCreate1h +
					(tokens.cache_read_input_tokens ?? 0) * longContext.cacheRead)
			);
		}

		const inputCost = calculateTieredCost(
			tokens.input_tokens,
			pricing.input_cost_per_token,
			pricing.input_cost_per_token_above_200k_tokens,
		);

		const outputCost = calculateTieredCost(
			tokens.output_tokens,
			pricing.output_cost_per_token,
			longContext == null ? pricing.output_cost_per_token_above_200k_tokens : undefined,
		);

		const cacheCreationCost =
			calculateTieredCost(
				cacheCreation5mTokens,
				pricing.cache_creation_input_token_cost,
				pricing.cache_creation_input_token_cost_above_200k_tokens,
			) +
			(cacheCreation1hTokens > 0
				? calculateTieredCost(
						cacheCreation1hTokens,
						pricing.cache_creation_input_token_cost_above_1hr ??
							(options?.modelName?.toLowerCase().includes('claude-') &&
							pricing.input_cost_per_token != null
								? pricing.input_cost_per_token * 2
								: pricing.cache_creation_input_token_cost),
						pricing.cache_creation_input_token_cost_above_1hr_above_200k_tokens ??
							pricing.cache_creation_input_token_cost_above_200k_tokens,
					)
				: 0);

		const cacheReadCost = calculateTieredCost(
			tokens.cache_read_input_tokens,
			pricing.cache_read_input_token_cost,
			pricing.cache_read_input_token_cost_above_200k_tokens,
		);

		return multiplier * (inputCost + outputCost + cacheCreationCost + cacheReadCost);
	}

	async calculateCostFromTokens(
		tokens: {
			input_tokens: number;
			output_tokens: number;
			cache_creation_input_tokens?: number;
			cache_read_input_tokens?: number;
			cache_creation_1h_tokens?: number;
		},
		modelName?: string,
		options?: { speed?: 'standard' | 'fast' },
	) {
		if (modelName == null || modelName === '') {
			return Result.succeed(0);
		}

		return Result.pipe(
			this.getModelPricing(modelName),
			Result.andThen((pricing) => {
				if (pricing == null) {
					return Result.fail(new Error(`Model pricing not found for ${modelName}`));
				}
				const baseCost = this.calculateCostFromPricing(tokens, pricing, {
					modelName,
					speed: options?.speed,
				});
				return Result.succeed(baseCost);
			}),
		);
	}
}

if (import.meta.vitest != null) {
	describe('LiteLLMPricingFetcher', () => {
		it('returns pricing data from LiteLLM dataset', async () => {
			using fetcher = new LiteLLMPricingFetcher({
				offline: true,
				offlineLoader: async () => ({
					'gpt-5': {
						input_cost_per_token: 1.25e-6,
						output_cost_per_token: 1e-5,
						cache_read_input_token_cost: 1.25e-7,
					},
				}),
			});

			const pricing = await Result.unwrap(fetcher.fetchModelPricing());
			expect(pricing.size).toBe(1);
		});

		it('calculates cost using pricing information', async () => {
			using fetcher = new LiteLLMPricingFetcher({
				offline: true,
				offlineLoader: async () => ({
					'gpt-5': {
						input_cost_per_token: 1.25e-6,
						output_cost_per_token: 1e-5,
						cache_read_input_token_cost: 1.25e-7,
					},
				}),
			});

			const cost = await Result.unwrap(
				fetcher.calculateCostFromTokens(
					{
						input_tokens: 1000,
						output_tokens: 500,
						cache_read_input_tokens: 200,
					},
					'gpt-5',
				),
			);

			expect(cost).toBeCloseTo(1000 * 1.25e-6 + 500 * 1e-5 + 200 * 1.25e-7);
		});

		it('shares one in-flight online pricing fetch across concurrent lookups', async () => {
			const fetchSpy = vi.spyOn(globalThis, 'fetch').mockResolvedValue({
				ok: true,
				json: async () => ({
					'gpt-5': {
						input_cost_per_token: 1e-6,
						output_cost_per_token: 2e-6,
					},
				}),
			} as Response);

			try {
				using fetcher = new LiteLLMPricingFetcher();
				await Promise.all([
					Result.unwrap(fetcher.getModelPricing('gpt-5')),
					Result.unwrap(fetcher.getModelPricing('gpt-5')),
					Result.unwrap(
						fetcher.calculateCostFromTokens({ input_tokens: 1000, output_tokens: 100 }, 'gpt-5'),
					),
				]);

				expect(fetchSpy).toHaveBeenCalledTimes(1);
			} finally {
				fetchSpy.mockRestore();
			}
		});

		it('retries online pricing after a failed load', async () => {
			const fetchSpy = vi
				.spyOn(globalThis, 'fetch')
				.mockRejectedValueOnce(new Error('temporary network failure'))
				.mockResolvedValueOnce({
					ok: true,
					json: async () => ({
						'gpt-5': {
							input_cost_per_token: 1e-6,
							output_cost_per_token: 2e-6,
						},
					}),
				} as Response);

			try {
				using fetcher = new LiteLLMPricingFetcher();
				const firstResult = await fetcher.fetchModelPricing();
				expect(Result.isFailure(firstResult)).toBe(true);

				const pricing = await Result.unwrap(fetcher.fetchModelPricing());
				expect(pricing.has('gpt-5')).toBe(true);
				expect(fetchSpy).toHaveBeenCalledTimes(2);
			} finally {
				fetchSpy.mockRestore();
			}
		});

		it('calculates tiered pricing for tokens exceeding 200k threshold (300k input, 250k output, 300k cache creation, 250k cache read)', async () => {
			using fetcher = new LiteLLMPricingFetcher({
				offline: true,
				offlineLoader: async () => ({
					'anthropic/claude-4-sonnet-20250514': {
						input_cost_per_token: 3e-6,
						output_cost_per_token: 1.5e-5,
						input_cost_per_token_above_200k_tokens: 6e-6,
						output_cost_per_token_above_200k_tokens: 2.25e-5,
						cache_creation_input_token_cost: 3.75e-6,
						cache_read_input_token_cost: 3e-7,
						cache_creation_input_token_cost_above_200k_tokens: 7.5e-6,
						cache_read_input_token_cost_above_200k_tokens: 6e-7,
					},
				}),
			});

			// Test comprehensive scenario with all token types above 200k threshold
			const cost = await Result.unwrap(
				fetcher.calculateCostFromTokens(
					{
						input_tokens: 300_000,
						output_tokens: 250_000,
						cache_creation_input_tokens: 300_000,
						cache_read_input_tokens: 250_000,
					},
					'anthropic/claude-4-sonnet-20250514',
				),
			);

			const expectedCost =
				200_000 * 3e-6 +
				100_000 * 6e-6 + // input
				200_000 * 1.5e-5 +
				50_000 * 2.25e-5 + // output
				200_000 * 3.75e-6 +
				100_000 * 7.5e-6 + // cache creation
				200_000 * 3e-7 +
				50_000 * 6e-7; // cache read
			expect(cost).toBeCloseTo(expectedCost);
		});

		it('uses standard pricing for 300k/250k tokens when model lacks tiered pricing', async () => {
			using fetcher = new LiteLLMPricingFetcher({
				offline: true,
				offlineLoader: async () => ({
					'gpt-5': {
						input_cost_per_token: 1e-6,
						output_cost_per_token: 2e-6,
					},
				}),
			});

			// Should use normal pricing for all tokens
			const cost = await Result.unwrap(
				fetcher.calculateCostFromTokens(
					{
						input_tokens: 300_000,
						output_tokens: 250_000,
					},
					'gpt-5',
				),
			);

			expect(cost).toBeCloseTo(300_000 * 1e-6 + 250_000 * 2e-6);
		});

		it('correctly applies pricing at 200k boundary (200k uses base, 200,001 uses tiered, 0 returns 0)', async () => {
			using fetcher = new LiteLLMPricingFetcher({
				offline: true,
				offlineLoader: async () => ({
					'claude-4-sonnet-20250514': {
						input_cost_per_token: 3e-6,
						input_cost_per_token_above_200k_tokens: 6e-6,
					},
				}),
			});

			// Test with exactly 200k tokens (should use only base price)
			const cost200k = await Result.unwrap(
				fetcher.calculateCostFromTokens(
					{
						input_tokens: 200_000,
						output_tokens: 0,
					},
					'claude-4-sonnet-20250514',
				),
			);
			expect(cost200k).toBeCloseTo(200_000 * 3e-6);

			// Test with 200,001 tokens (should use tiered pricing for 1 token)
			const cost200k1 = await Result.unwrap(
				fetcher.calculateCostFromTokens(
					{
						input_tokens: 200_001,
						output_tokens: 0,
					},
					'claude-4-sonnet-20250514',
				),
			);
			expect(cost200k1).toBeCloseTo(200_000 * 3e-6 + 1 * 6e-6);

			// Test with 0 tokens (should return 0)
			const costZero = await Result.unwrap(
				fetcher.calculateCostFromTokens(
					{
						input_tokens: 0,
						output_tokens: 0,
					},
					'claude-4-sonnet-20250514',
				),
			);
			expect(costZero).toBe(0);
		});

		it('charges only for tokens above 200k when base price is missing (300k→100k charged, 100k→0 charged)', async () => {
			using fetcher = new LiteLLMPricingFetcher({
				offline: true,
				offlineLoader: async () => ({
					'theoretical-model': {
						// No base price, only tiered pricing
						input_cost_per_token_above_200k_tokens: 6e-6,
						output_cost_per_token_above_200k_tokens: 2.25e-5,
					},
				}),
			});

			// Test with 300k tokens - should only charge for tokens above 200k
			const cost = await Result.unwrap(
				fetcher.calculateCostFromTokens(
					{
						input_tokens: 300_000,
						output_tokens: 250_000,
					},
					'theoretical-model',
				),
			);

			// Only 100k input tokens above 200k are charged
			// Only 50k output tokens above 200k are charged
			expect(cost).toBeCloseTo(100_000 * 6e-6 + 50_000 * 2.25e-5);

			// Test with tokens below threshold - should return 0 (no base price)
			const costBelow = await Result.unwrap(
				fetcher.calculateCostFromTokens(
					{
						input_tokens: 100_000,
						output_tokens: 100_000,
					},
					'theoretical-model',
				),
			);
			expect(costBelow).toBe(0);
		});

		it('applies fast speed multiplier from provider_specific_entry', async () => {
			using fetcher = new LiteLLMPricingFetcher({
				offline: true,
				offlineLoader: async () => ({
					'claude-opus-4-6': {
						input_cost_per_token: 5e-6,
						output_cost_per_token: 2.5e-5,
						provider_specific_entry: { fast: 6.0 },
					},
				}),
			});

			const tokens = { input_tokens: 1000, output_tokens: 500 };

			const standardCost = await Result.unwrap(
				fetcher.calculateCostFromTokens(tokens, 'claude-opus-4-6'),
			);
			const fastCost = await Result.unwrap(
				fetcher.calculateCostFromTokens(tokens, 'claude-opus-4-6', { speed: 'fast' }),
			);

			const expectedStandard = 1000 * 5e-6 + 500 * 2.5e-5;
			expect(standardCost).toBeCloseTo(expectedStandard);
			expect(fastCost).toBeCloseTo(expectedStandard * 6);
		});

		it('defaults to 1x multiplier when provider_specific_entry has no fast field', async () => {
			using fetcher = new LiteLLMPricingFetcher({
				offline: true,
				offlineLoader: async () => ({
					'claude-sonnet-4-6': {
						input_cost_per_token: 3e-6,
						output_cost_per_token: 1.5e-5,
					},
				}),
			});

			const tokens = { input_tokens: 1000, output_tokens: 500 };

			const standardCost = await Result.unwrap(
				fetcher.calculateCostFromTokens(tokens, 'claude-sonnet-4-6'),
			);
			const fastCost = await Result.unwrap(
				fetcher.calculateCostFromTokens(tokens, 'claude-sonnet-4-6', { speed: 'fast' }),
			);

			expect(fastCost).toBeCloseTo(standardCost);
		});

		it('does not apply multiplier when speed is standard', async () => {
			using fetcher = new LiteLLMPricingFetcher({
				offline: true,
				offlineLoader: async () => ({
					'claude-opus-4-6': {
						input_cost_per_token: 5e-6,
						output_cost_per_token: 2.5e-5,
						provider_specific_entry: { fast: 6.0 },
					},
				}),
			});

			const tokens = { input_tokens: 1000, output_tokens: 500 };

			const noSpeedCost = await Result.unwrap(
				fetcher.calculateCostFromTokens(tokens, 'claude-opus-4-6'),
			);
			const standardCost = await Result.unwrap(
				fetcher.calculateCostFromTokens(tokens, 'claude-opus-4-6', { speed: 'standard' }),
			);

			expect(standardCost).toBeCloseTo(noSpeedCost);
		});

		it('picks the closest-length fuzzy match instead of the first iteration match', async () => {
			using fetcher = new LiteLLMPricingFetcher({
				offline: true,
				offlineLoader: async () => ({
					'gpt-5': {
						input_cost_per_token: 1.25e-6,
						output_cost_per_token: 1e-5,
					},
					'gpt-5.4': {
						input_cost_per_token: 2.5e-6,
						output_cost_per_token: 1.5e-5,
					},
				}),
			});

			const pricing = await Result.unwrap(fetcher.getModelPricing('gpt-5.4-mini'));

			expect(pricing).not.toBeNull();
			expect(pricing?.input_cost_per_token).toBe(2.5e-6);
			expect(pricing?.output_cost_per_token).toBe(1.5e-5);
		});

		it('prefers the closest-length key when the input is shorter than candidates', async () => {
			using fetcher = new LiteLLMPricingFetcher({
				offline: true,
				offlineLoader: async () => ({
					'gpt-5.4-mini-2026-03-05': {
						input_cost_per_token: 1e-7,
						output_cost_per_token: 1e-6,
					},
					'gpt-5.4-mini': {
						input_cost_per_token: 2.5e-7,
						output_cost_per_token: 2e-6,
					},
				}),
			});

			const pricing = await Result.unwrap(fetcher.getModelPricing('gpt-5.4'));

			expect(pricing).not.toBeNull();
			expect(pricing?.input_cost_per_token).toBe(2.5e-7);
		});
	});
}
