import type { AgentModelBreakdown } from '../../src/adapter/types.ts';
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createFixture } from 'fs-fixture';
import { loadClaudeRows } from '../../src/adapter/claude/index.ts';
import { loadOpenCodeRows } from '../../src/adapter/opencode/index.ts';
import { loadPiRows } from '../../src/adapter/pi/index.ts';
import { createMultiProviderPricingContext } from '../../src/adapter/pricing.ts';

const timestamp = '2026-01-02T00:00:00.000Z';
const model = 'claude-sonnet-4-20250514';
const expectedCost = 0.001128;
const usage = {
	input_tokens: 100,
	output_tokens: 50,
	cache_creation_input_tokens: 20,
	cache_read_input_tokens: 10,
};

for (const cost of [undefined, 0, -1, 0.25]) {
	void test(`cost modes preserve agent-specific recorded amounts (${cost ?? 'missing'})`, async () => {
		const message = { role: 'assistant', model, usage };
		const claude = { timestamp, message, costUSD: cost };
		const pi = {
			timestamp,
			message: {
				role: 'assistant',
				model,
				usage: { input: 100, output: 50, cacheRead: 10, cacheWrite: 20, cost: { total: cost } },
			},
		};
		const opencode = {
			id: 'message',
			sessionID: 'session',
			providerID: 'anthropic',
			modelID: model,
			time: { created: Date.parse(timestamp) },
			tokens: { input: 100, output: 50, cache: { read: 10, write: 20 } },
			cost,
		};
		await using fixture = await createFixture({
			projects: { project: { 'claude.jsonl': JSON.stringify(claude) } },
			sessions: { project: { 'pi.jsonl': JSON.stringify(pi) } },
			storage: { message: { 'message.json': JSON.stringify(opencode) } },
		});

		const { CLAUDE_CONFIG_DIR, OPENCODE_DATA_DIR } = process.env;
		try {
			process.env.CLAUDE_CONFIG_DIR = fixture.path;
			process.env.OPENCODE_DATA_DIR = fixture.path;
			for (const mode of ['auto', 'calculate', 'display'] as const) {
				const options = {
					mode,
					offline: true,
					timezone: 'UTC',
					piPath: fixture.getPath('sessions'),
				};
				const positiveCost = cost != null && cost > 0 ? cost : undefined;
				const checks = [
					{ rows: await loadClaudeRows('daily', options), recorded: cost, display: cost },
					{
						rows: await loadOpenCodeRows('daily', options, {}),
						recorded: positiveCost,
						display: positiveCost,
					},
					{
						rows: await loadPiRows('daily', options),
						recorded: cost === 0 ? 0 : positiveCost,
						display: cost,
					},
				];
				for (const { rows, recorded, display } of checks) {
					assert.equal(rows.length, 1);
					const row = rows[0]!;
					const breakdown = row.modelBreakdowns?.[0];
					assert.ok(breakdown);
					const stored = mode === 'auto' ? recorded : undefined;
					const expected = mode === 'display' ? (display ?? 0) : (stored ?? expectedCost);
					assert.equal(breakdown.storedCost, stored);
					assert.equal(breakdown.cacheCreation1hTokens, undefined);
					assert.ok(
						Math.abs(row.totalCost - expected) < 1e-12,
						`${row.agent} ${mode} ${row.totalCost}`,
					);
					assert.equal(breakdown.cost, row.totalCost);
				}
			}
		} finally {
			if (CLAUDE_CONFIG_DIR == null) delete process.env.CLAUDE_CONFIG_DIR;
			else process.env.CLAUDE_CONFIG_DIR = CLAUDE_CONFIG_DIR;
			if (OPENCODE_DATA_DIR == null) delete process.env.OPENCODE_DATA_DIR;
			else process.env.OPENCODE_DATA_DIR = OPENCODE_DATA_DIR;
		}
	});
}

const models = [
	['google', 'gemini-2.5-pro', 0.00065125],
	['moonshotai', 'kimi-k2.6', 0.00032035],
	['moonshot', 'moonshot/kimi-k2.6', 0.00032035],
	['moonshot', 'moonshot/kimi-k2-thinking', 0.0001985],
	['moonshot', 'moonshot/kimi-k2-turbo-preview', 0.0005395],
	['google', 'gemini-2.0-flash', 0.00003225],
	['deepseek', 'deepseek/deepseek-v3.2', 0.00005488],
	['zai', 'glm-4.5', 0.0001711],
	['dashscope', 'qwen-plus-thinking', 0.0002508],
	['google', 'gemini-3-pro-high', 0.000842],
	['deepseek', 'deepseek-chat', 0.00005488],
	['zai', 'glm-5', 0.000262],
	['xai', 'grok-4.3', 0.00027625],
	['openai', 'gpt-5.4', 0.0010525],
	['openai', 'gpt-5.4-ultra-unknown', undefined],
] as const;

for (const cost of [undefined, 0, -1]) {
	void test(`multi-provider offline prices and missing rates with recorded cost ${cost ?? 'absent'}`, async () => {
		const pi = models.map(([provider, model]) =>
			JSON.stringify({
				timestamp,
				message: {
					role: 'assistant',
					model,
					provider,
					usage: { input: 100, output: 50, cacheRead: 10, cacheWrite: 20, cost: { total: cost } },
				},
			}),
		);
		const messages = Object.fromEntries(
			models.map(([providerID, modelID], i) => [
				`${i}.json`,
				JSON.stringify({
					id: `message-${i}`,
					sessionID: 'session',
					providerID,
					modelID,
					time: { created: Date.parse(timestamp) },
					tokens: { input: 100, output: 50, cache: { read: 10, write: 20 } },
					cost,
				}),
			]),
		);
		await using fixture = await createFixture({
			sessions: { project: { 'pi.jsonl': pi.join('\n') } },
			storage: { message: messages },
		});
		const { OPENCODE_DATA_DIR } = process.env;
		try {
			process.env.OPENCODE_DATA_DIR = fixture.path;
			for (const mode of ['auto', 'calculate'] as const) {
				const options = {
					mode,
					offline: true,
					timezone: 'UTC',
					piPath: fixture.getPath('sessions'),
				};
				for (const [row] of [
					await loadOpenCodeRows('daily', options, {}),
					await loadPiRows('daily', options),
				]) {
					assert.ok(row);
					assert.equal(row.modelBreakdowns?.length, models.length);
					const useStored = mode === 'auto' && row.agent === 'pi' && cost === 0;
					for (const [, model, expected] of models) {
						const name: string = row.agent === 'pi' ? `[pi] ${model}` : model;
						const item: AgentModelBreakdown | undefined = row.modelBreakdowns?.find(
							(entry) => entry.modelName === name,
						);
						assert.ok(item);
						assert.equal(item.missingPricing === true, !useStored && expected == null, name);
						assert.ok(
							Math.abs(item.cost - (useStored ? 0 : (expected ?? 0))) < 1e-12,
							`${name} ${item.cost}`,
						);
					}
				}
			}
		} finally {
			if (OPENCODE_DATA_DIR == null) delete process.env.OPENCODE_DATA_DIR;
			else process.env.OPENCODE_DATA_DIR = OPENCODE_DATA_DIR;
		}
	});
}

void test('multi-provider pricing uses the request date, UTC tariff window and full context', async () => {
	const cases = [
		['claude-sonnet-4-5', '2026-01-02T00:00:00Z', 199_970, 0.600738],
		['claude-sonnet-4-5', '2026-01-02T00:00:00Z', 199_971, 1.201107],
		['claude-sonnet-4.5', '2026-01-02T00:00:00Z', 199_971, 1.201107],
		['qwen-plus-thinking', '2026-01-02T00:00:00Z', 255_970, 0.1025988],
		['qwen-plus-thinking', '2026-01-02T00:00:00Z', 255_971, 0.3077976],
		['qwen-plus-2025-07-14-thinking', '2026-01-02T00:00:00Z', 255_971, 0.1025992],
		['deepseek-v4-pro', '2026-01-02T00:00:00Z', 100, 0.00009573625],
		['deepseek-v4-flash', '2026-08-18T02:00:00Z', 100, 0.00011894],
		['deepseek-v4-flash', '2026-08-22T02:00:00Z', 100, 0.00005947],
		['deepseek-v4-flash', '2026-09-14T02:00:00Z', 100, 0.00009606],
		['gemini-2.5-pro', '2026-01-02T00:00:00Z', 249_999, 0.6258],
		['gemini-2.5-pro', '2026-12-18T22:00:00Z', 249_999, 0.1877025],
		['gemini-3-pro-high', '2026-01-02T00:00:00Z', 249_999, 1.00098],
		['grok-4.3', '2026-01-02T00:00:00Z', 249_999, 0.625314],
		['glm-5', '2026-01-02T00:00:00Z', 249_999, 0.22425817903],
	] as const;
	const pricing = createMultiProviderPricingContext({ offline: true }, {});
	try {
		for (const [model, timestamp, input, expected] of cases) {
			const cost = await pricing.cost(model, { ...usage, input_tokens: input }, timestamp);
			assert.ok(cost != null && Math.abs(cost - expected) < 1e-12, `${model} ${timestamp} ${cost}`);
		}
	} finally {
		pricing.dispose();
	}
});

void test('cached prices stay synchronous and still follow rate changes', async () => {
	const pricing = createMultiProviderPricingContext({ offline: true }, {});
	try {
		const name = 'deepseek-v4-flash';
		const first = await pricing.cost(name, usage, '2026-08-18T02:00:00Z');
		const second = pricing.cost(name, usage, new Date('2026-08-22T02:00:00Z'));
		assert.ok(first != null && Math.abs(first - 0.00011894) < 1e-12);
		assert.ok(typeof second === 'number' && Math.abs(second - 0.00005947) < 1e-12);
		assert.equal(pricing.cost(name, usage, '2026-08-18T02:00:00Z'), first);
	} finally {
		pricing.dispose();
	}
});

void test('aggregates and foreign billing routes use flat prices across schedule changes', async () => {
	const pricing = createMultiProviderPricingContext({ offline: true }, {});
	try {
		for (const [provider, aggregate, expected] of [
			['google', true, 0.00065125],
			['openrouter', false, 0.00065125],
			['google', false, 0.0005565],
			['vertex-ai', false, 0.0005565],
			[undefined, false, 0.0005565],
		] as const) {
			const cost = await pricing.cost(
				'gemini-2.5-pro',
				usage,
				'2027-01-02T00:00:00Z',
				aggregate,
				provider,
			);
			assert.ok(cost != null && Math.abs(cost - expected) < 1e-12, String(provider) + ' ' + cost);
		}
	} finally {
		pricing.dispose();
	}
});

void test('Claude flags unknown variants without inheriting a shorter model name’s rate', async () => {
	const lines = [
		'claude-opus-4-70',
		'claude-3-haiku-20240307',
		'us.anthropic.claude-opus-4-7-v1:0',
	].map((model) =>
		JSON.stringify({
			timestamp,
			message: { model, usage: { input_tokens: 1000, output_tokens: 500, speed: 'fast' } },
		}),
	);
	await using fixture = await createFixture({
		projects: { p: { 'session.jsonl': lines.join('\n') } },
	});
	const previous = process.env.CLAUDE_CONFIG_DIR;
	try {
		process.env.CLAUDE_CONFIG_DIR = fixture.path;
		for (const kind of ['daily', 'session', 'monthly'] as const) {
			const rows = await loadClaudeRows(kind, {
				offline: true,
				mode: 'calculate',
				timezone: 'UTC',
			});
			const items = rows[0]?.modelBreakdowns;
			assert.ok(items);
			assert.deepEqual(
				items.map((item) => [item.modelName, Number(item.cost.toFixed(8)), item.missingPricing]),
				[
					['us.anthropic.claude-opus-4-7-v1:0-fast', 0.1155, undefined],
					['claude-3-haiku-20240307-fast', 0.000875, undefined],
					['claude-opus-4-70-fast', 0, true],
				],
			);
		}
	} finally {
		if (previous == null) delete process.env.CLAUDE_CONFIG_DIR;
		else process.env.CLAUDE_CONFIG_DIR = previous;
	}
});
