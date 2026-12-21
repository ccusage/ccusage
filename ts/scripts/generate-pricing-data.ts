import { mkdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import process from 'node:process';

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

function normalizePricing(row: Record<string, unknown>): PricingRow | null {
	if (typeof row !== 'object' || row == null) {
		return null;
	}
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
		const pricing = normalizePricing(value as Record<string, unknown>);
		if (pricing != null && predicate(modelName, pricing)) {
			filtered[modelName] = pricing;
		}
	}
	return filtered;
}

function isClaudeModel(modelName: string): boolean {
	return (
		modelName.startsWith('claude-') ||
		modelName.startsWith('anthropic.claude-') ||
		modelName.startsWith('anthropic/claude-')
	);
}

function isCodexModel(modelName: string): boolean {
	return (
		modelName.startsWith('gpt-') ||
		modelName.startsWith('openai/') ||
		modelName.startsWith('azure/') ||
		modelName.startsWith('openrouter/openai/')
	);
}

const AMP_MODEL_PREFIXES = [
	'claude-',
	'anthropic/',
	'anthropic.',
	'us.anthropic.',
	'eu.anthropic.',
];

function isAmpModel(modelName: string): boolean {
	return AMP_MODEL_PREFIXES.some((prefix) => modelName.startsWith(prefix));
}

function isGrokModel(modelName: string): boolean {
	return (
		modelName.startsWith('grok-') ||
		modelName.startsWith('xai/') ||
		modelName.startsWith('x-ai/') ||
		modelName.startsWith('openrouter/x-ai/')
	);
}

async function main(): Promise<void> {
	const raw = await loadRawPricing();
	const outputs = {
		'claude-pricing.json': filterPricing(raw, isClaudeModel),
		'codex-pricing.json': filterPricing(raw, isCodexModel),
		'amp-pricing.json': filterPricing(raw, isAmpModel),
		'grok-pricing.json': filterPricing(raw, isGrokModel),
	} as const;
	await mkdir(OUTPUT_DIR, { recursive: true });
	for (const [fileName, data] of Object.entries(outputs)) {
		const outputPath = path.join(OUTPUT_DIR, fileName);
		await writeFile(outputPath, `${JSON.stringify(data)}\n`);
		console.log(`${path.relative(REPO_ROOT, outputPath)}: ${Object.keys(data).length} models`);
	}
}

await main();
