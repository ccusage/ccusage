import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createFixture } from 'fs-fixture';
import { LiteLLMPricingFetcher } from '../../src/internal/pricing.ts';
import {
	configuredServiceTier,
	getCodexPricing,
	loadOfflineCodexPricing,
} from '../../src/adapter/codex/pricing.ts';
import { speedMultiplier } from '../../src/internal/speed.ts';
import { loadDailyUsageData } from '../../src/adapter/claude/data-loader.ts';
import { loadCodexReportRows } from '../../src/adapter/codex/index.ts';

void test('Claude uses model-specific fast rates when there is no recorded cost', async () => {
	const lines = [
		'claude-opus-4-6',
		'claude-opus-4-7-20260416',
		'claude-opus-4-8',
		'claude-sonnet-4-5',
		'claude-opus-4.7',
		'vertex_ai/claude-opus-4-7@default',
	].map((model, i) =>
		JSON.stringify({
			timestamp: '2026-05-0' + (i + 1) + 'T12:34:00Z',
			message: { model, usage: { input_tokens: 1000, output_tokens: 500, speed: 'fast' } },
		}),
	);
	await using fixture = await createFixture({ projects: { p: { 'a.jsonl': lines.join('\n') } } });
	const rows = await loadDailyUsageData({
		claudePath: fixture.path,
		timezone: 'UTC',
		offline: true,
		order: 'asc',
	});
	assert.deepEqual(
		rows.map((row) => Number(row.totalCost.toFixed(6))),
		[0.105, 0.105, 0.035, 0.0105, 0.105, 0.105],
	);
});

void test('Codex resolves priority only for supported models and honours recorded tiers over a profile', async () => {
	const counts = (timestamp: number) =>
		JSON.stringify({
			timestamp,
			type: 'event_msg',
			payload: { type: 'token_count', info: { last_token_usage: { input_tokens: 1000 } } },
		});
	const lines = [
		'{"type":"turn_context","payload":{"model":"gpt-5.3-codex"}}',
		counts(1),
		'{"timestamp":1,"type":"event_msg","payload":{"type":"thread_settings_applied","thread_settings":{"service_tier":"standard"}}}',
		counts(2),
		'{"type":"turn_context","payload":{"model":"gpt-5.2-codex"}}',
		counts(3),
	];
	await using fixture = await createFixture({
		'config.toml': 'profile = "work"\n[profiles.work]\nservice_tier = "priority"\n',
		sessions: { 's.jsonl': lines.join('\n') },
	});
	const home = process.env.CODEX_HOME;
	try {
		process.env.CODEX_HOME = fixture.path;
		const costs = async (speed: string) => {
			const rows = await loadCodexReportRows(
				'daily',
				{ speed, offline: true, timezone: 'UTC' },
				{},
			);
			return Number(rows[0]?.costUSD.toFixed(6));
		};
		assert.equal(await costs('fast'), 0.00875);
		assert.equal(await costs('standard'), 0.00525);
		assert.equal(await costs('auto'), 0.007);
		assert.equal(await costs('flex'), 0.00525);
	} finally {
		if (home == null) delete process.env.CODEX_HOME;
		else process.env.CODEX_HOME = home;
	}
});

void test('speed overrides follow provider paths, aliases, dates and model word boundaries', () => {
	for (const name of ['gpt-5.6', 'gpt-5-6', 'gpt-reserve', 'azure/eu/gpt-5.6-2026-07-09']) {
		assert.equal(speedMultiplier(name, {}, 'fast'), 2, name);
		assert.equal(speedMultiplier(name, {}, 'flex'), 0.5, name);
	}
	for (const name of [
		'claude-opus-4.7',
		'vertex_ai/claude-opus-4-7@default',
		'arn:us.anthropic.claude-opus-4-7-v1:0',
	]) {
		assert.equal(speedMultiplier(name, {}, 'fast'), 6, name);
	}
	assert.equal(speedMultiplier('claude-opus-4-70', {}, 'fast'), 1);
	assert.equal(speedMultiplier('nonclaude-opus-4-7', {}, 'fast'), 1);
	assert.equal(speedMultiplier('gpt-5.6', { provider_specific_entry: { fast: 3 } }, 'fast'), 3);
});

void test('service tier ignores inactive profiles and text inside multiline TOML strings', async () => {
	const config = `instructions = """
service_tier = 'flex'
"""
[profiles.inactive]
service_tier = 'priority'`;
	await using fixture = await createFixture({ 'config.toml': config });
	assert.equal(await configuredServiceTier(fixture.path), undefined);
});

void test('Codex keeps hosted prices and resolves equivalent exact keys before using aliases', async () => {
	using fetcher = new LiteLLMPricingFetcher({
		offline: true,
		offlineLoader: loadOfflineCodexPricing,
	});
	for (const [model, input, output] of [
		['azure/us/gpt-5.6', 4.4, 22],
		['azure/eu/gpt-5-6-2026-07-09', 4.4, 22],
		['azure/gpt-5.6', 4, 20],
		['gpt-5.6', 5, 30],
		['gpt-5.6-sol@us', 4, 20],
		['gpt-5.6-sol@eu', 4.4, 22],
		['gpt-5-6-sol-us', 4, 20],
		['gpt-6-1-sol@us', 2, 10],
		['gpt-6.1-sol.eu', 2.4, 12],
		['gpt-4.1@eu', 2.2, 8.8],
		['openai/gpt-4o-2024-05-13', 5, 15],
		['o1-2024-12-17', 16.5, 66],
		['o1-pro', 140, 540],
		['openai/o1-pro-2025-03-19', 140, 540],
		['o3-deep-research', 10, 40],
		['openai/o4-mini-deep-research-2025-06-26', 2, 8],
		['gpt-image-2', 0, 0],
		['openai/gpt-sol-latest', 2, 10],
		['openai@gpt-4o-2024-05-13', 5, 15],
		['azure/us/gpt-4o-2024-05-13', 5.5, 16.5],
		['openai/gpt-oss-120b-Ultra', 0.2, 0.95],
		['gpt-5-6-sol', 5, 30],
		['gpt-5.3-spark', 1.75, 14],
		['gpt-5.4-wrong', 0, 0],
		['openai/gpt-reserve', 0, 0],
		['openai@gpt-5.6', 5, 30],
	] as const) {
		const result = await getCodexPricing(model, fetcher);
		assert.equal(result.inputCostPerMToken, input, model);
		assert.equal(result.outputCostPerMToken, output, model);
	}
});

void test('Codex uses provider-specific thresholds and cache write rates for hosted snapshots', async () => {
	using fetcher = new LiteLLMPricingFetcher({
		offline: true,
		offlineLoader: loadOfflineCodexPricing,
	});
	const pricing = await getCodexPricing('azure/gpt-5.5-2026-04-23', fetcher);
	assert.equal(pricing.longContext?.threshold, 272000);
	assert.equal(pricing.longContext?.cacheCreationCostPerMToken, 10);
});

void test('Codex applies long-context and speed prices per request before grouping', async () => {
	const turn = { type: 'turn_context', payload: { model: 'gpt-5.6-sol' } };
	const usage = (timestamp: number, input: number) => ({
		timestamp,
		type: 'event_msg',
		payload: {
			type: 'token_count',
			info: {
				last_token_usage: {
					input_tokens: input,
					cached_input_tokens: 1000,
					cache_creation_input_tokens: 1000,
					output_tokens: 500,
				},
			},
		},
	});
	const records = [turn, usage(1, 272000), usage(2, 272001), usage(3, 20000)];
	await using fixture = await createFixture({
		sessions: { 'mixed.jsonl': records.map((record) => JSON.stringify(record)).join('\n') },
	});
	const previous = process.env.CODEX_HOME;
	try {
		process.env.CODEX_HOME = fixture.path;
		const standard = ((270000 + 18000) * 5 + 2000 * 0.5 + 2000 * 6.25 + 1000 * 30) / 1e6;
		const long = (270001 * 10 + 1000 + 1000 * 12.5 + 500 * 45) / 1e6;
		for (const speed of ['standard', 'fast'] as const) {
			const [row] = await loadCodexReportRows(
				'daily',
				{ offline: true, speed, timezone: 'UTC' },
				{},
			);
			assert.ok(row);
			assert.equal(row.inputTokens, 558001);
			assert.equal(row.cacheCreationTokens, 3000);
			const multiplier = speed === 'fast' ? 2 : 1;
			assert.ok(
				Math.abs(row.costUSD - (standard + long) * multiplier) < 1e-10,
				String(row.costUSD),
			);
		}
	} finally {
		if (previous == null) delete process.env.CODEX_HOME;
		else process.env.CODEX_HOME = previous;
	}
});

void test('Codex normalises the same separators for model and service tier lookups', async () => {
	using fetcher = new LiteLLMPricingFetcher({
		offline: true,
		offlineLoader: loadOfflineCodexPricing,
	});
	for (const [model, input] of [
		['gpt-6-1-sol', 2],
		['openai/gpt-6-1-sol', 2],
		['openai@gpt-6-1-sol', 2.2],
		['gpt@6@1-sol', 2],
		['gpt-6-1-sol-2026-09-24', 2],
	] as const) {
		assert.equal(speedMultiplier(model, {}, 'ultrafast'), 6, model);
		assert.equal((await getCodexPricing(model, fetcher)).inputCostPerMToken, input, model);
	}
});
