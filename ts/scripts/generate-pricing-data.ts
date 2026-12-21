import { mkdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import process from 'node:process';
import { claudeDefaults, defaults, listPrices } from './pricing-supplements.ts';
import { contextTier } from '../src/internal/model-catalogue.ts';
import { wholeRequestLongContextRates } from '../src/internal/pricing.ts';
import { modelWithoutDate } from '../src/internal/speed.ts';
import sources from '../../rust/crates/ccusage-pricing-snapshots/src/litellm-sources.json' with { type: 'json' };

type PricingRow = Record<string, unknown>;

const REPO_ROOT = path.resolve(import.meta.dir, '..', '..');
const OUTPUT_DIR = path.resolve(import.meta.dir, '..', 'src', 'generated');
const PINNED_URL =
	'https://raw.githubusercontent.com/BerriAI/litellm/92e8285a7e92fdfb300419b406d6c397b00ceebd/model_prices_and_context_window.json';

const LOADED_FIELDS = [
	'input_cost_per_token',
	'output_cost_per_token',
	'cache_creation_input_token_cost',
	'cache_creation_input_token_cost_above_1hr',
	'cache_creation_input_token_cost_above_1hr_above_200k_tokens',
	'cache_read_input_token_cost',
	'input_cost_per_token_above_200k_tokens',
	'output_cost_per_token_above_200k_tokens',
	'cache_creation_input_token_cost_above_200k_tokens',
	'cache_read_input_token_cost_above_200k_tokens',
	'max_tokens',
	'max_input_tokens',
	'max_output_tokens',
	'input_cost_per_token_above_128k_tokens',
	'output_cost_per_token_above_128k_tokens',
	'litellm_provider',
] as const;

async function loadRawPricing(): Promise<Record<string, unknown>> {
	const localPath = process.env.LITELLM_PRICING_PATH;
	if (localPath != null && localPath !== '') {
		return JSON.parse(await readFile(localPath, 'utf8')) as Record<string, unknown>;
	}
	const response = await fetch(process.env.LITELLM_PRICING_URL ?? PINNED_URL);
	if (!response.ok) {
		throw new Error(`Failed to fetch LiteLLM pricing: ${response.status} ${response.statusText}`);
	}
	return (await response.json()) as Record<string, unknown>;
}

function normalizePricing(row: PricingRow): PricingRow {
	const pricing: PricingRow = {};
	for (const field of LOADED_FIELDS) {
		const value = row[field];
		if (value != null && typeof value !== 'object') {
			pricing[field] = value;
		}
	}
	const providerSpecific = row.provider_specific_entry;
	if (typeof providerSpecific === 'object' && providerSpecific != null) {
		const entry = providerSpecific as Record<string, unknown>;
		const normalized: Record<string, unknown> = {};
		for (const tier of ['fast', 'flex']) {
			const value = entry[tier];
			if (value != null && typeof value !== 'object') {
				normalized[tier] = value;
			}
		}
		if (Object.keys(normalized).length > 0) {
			pricing.provider_specific_entry = normalized;
		}
	}
	return pricing;
}

function filterPricing(
	raw: Record<string, unknown>,
	predicate: (modelName: string, row: PricingRow) => boolean,
): Record<string, PricingRow> {
	const filtered: Record<string, PricingRow> = Object.create(null) as Record<string, PricingRow>;
	for (const [modelName, value] of Object.entries(raw)) {
		if (typeof value !== 'object' || value == null) {
			continue;
		}
		const row = value as PricingRow;
		if (predicate(modelName, row)) filtered[modelName] = normalizePricing(row);
	}
	return filtered;
}

function isClaudeModel(modelName: string): boolean {
	return (
		modelName.startsWith('claude-') ||
		/^(?:bedrock\/)?(?:[a-z0-9-]+\.)?anthropic\.claude-/.test(modelName) ||
		modelName.startsWith('anthropic/claude-')
	);
}

function isCodexModel(modelName: string, row: PricingRow): boolean {
	if (typeof row.input_cost_per_token !== 'number' || typeof row.output_cost_per_token !== 'number')
		return false;
	return (
		modelName.startsWith('gpt-') ||
		/^(?:o3|o4-mini)(?:-|$)/.test(modelName) ||
		modelName.startsWith('openai/') ||
		modelName.startsWith('azure/') ||
		modelName.startsWith('openrouter/openai/')
	);
}

function isGrokModel(modelName: string): boolean {
	return (
		modelName.startsWith('grok-') ||
		modelName.startsWith('xai/') ||
		modelName.startsWith('x-ai/') ||
		modelName.startsWith('openrouter/x-ai/')
	);
}

function isAdditionalModel(name: string, row: PricingRow): boolean {
	if (isClaudeModel(name) || isCodexModel(name, row) || isGrokModel(name)) {
		return false;
	}
	const {
		litellm_provider: provider,
		input_cost_per_token: input,
		output_cost_per_token: output,
	} = row;
	if (typeof input !== 'number' || typeof output !== 'number' || typeof provider !== 'string') {
		return false;
	}
	if (input === 0 && output === 0 && sources.zeroTokenRateUnpricedProviders.includes(provider)) {
		return false;
	}
	return sources.embedded.some(
		({ key, keyPrefix = '', provider: expected, unqualified, modes }) =>
			(key == null || name === key) &&
			name.startsWith(keyPrefix) &&
			(expected == null || provider === expected) &&
			(!unqualified || !name.slice(keyPrefix.length).includes('/')) &&
			(modes == null || modes.some((mode) => mode === row.mode)),
	);
}

async function main(): Promise<void> {
	const raw = await loadRawPricing();
	const additional = filterPricing(raw, isAdditionalModel);
	for (const [key, row] of Object.entries(defaults)) {
		additional[key] = { ...row, ...additional[key] };
	}
	for (const [key, row] of Object.entries(listPrices)) {
		additional[key] = { ...additional[key], ...row };
	}
	const claude = filterPricing(raw, isClaudeModel);
	const codex = filterPricing(raw, isCodexModel);
	for (const [model, row] of Object.entries({ ...claude, ...codex })) {
		if (row.input_cost_per_token_above_200k_tokens != null) continue;
		const rates = wholeRequestLongContextRates(model, row);
		if (rates != null) {
			row.long_context = {
				threshold: rates.threshold,
				input_cost_per_token: rates.input,
				output_cost_per_token: rates.output,
				cache_creation_input_token_cost: rates.cacheCreate,
				cache_read_input_token_cost: rates.cacheRead,
			};
			continue;
		}
		const tier = await contextTier(modelWithoutDate(model), claude[model]);
		if (tier != null) row.long_context = tier;
	}
	const outputs = {
		'claude-pricing.json': { ...claudeDefaults, ...claude },
		'codex-pricing.json': codex,
		'grok-pricing.json': filterPricing(raw, isGrokModel),
		'additional-pricing.json': additional,
	} as const;
	await mkdir(OUTPUT_DIR, { recursive: true });
	for (const [fileName, data] of Object.entries(outputs)) {
		const outputPath = path.join(OUTPUT_DIR, fileName);
		await writeFile(outputPath, `${JSON.stringify(data)}\n`);
		console.log(`${path.relative(REPO_ROOT, outputPath)}: ${Object.keys(data).length} models`);
	}
}

await main();
