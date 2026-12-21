import assert from 'node:assert/strict';
import { test } from 'node:test';
import { LiteLLMPricingFetcher } from '@ccusage/internal/pricing';
import { createFixture } from 'fs-fixture';
import { loadAmpRows } from '../../src/adapter/amp/index.ts';

const sonnet = 'claude-sonnet-4-20250514';
const haiku = 'claude-haiku-4-5-20251001';
const gpt = 'gpt-5';
const basePrice = { input_cost_per_token: 1e-6, output_cost_per_token: 2e-6 };
const claudePrice = {
	...basePrice,
	cache_creation_input_token_cost: 3e-6,
	cache_read_input_token_cost: 1e-7,
};

function prices() {
	return {
		pricingFetcher: new LiteLLMPricingFetcher({
			offline: true,
			offlineLoader: async () => ({
				[sonnet]: claudePrice,
				[haiku]: claudePrice,
				[gpt]: basePrice,
			}),
		}),
	};
}

function time(day: number, minute = 0) {
	return new Date(Date.UTC(2026, 0, day, 0, minute)).toISOString();
}

function assistant(usage: object, fields: object = {}) {
	return { role: 'assistant', usage, ...fields };
}

async function daily(
	threads: Record<string, string>,
	context: Parameters<typeof loadAmpRows>[2] = prices(),
	mode: 'calculate' | 'display' | 'auto' = 'auto',
) {
	await using fixture = await createFixture({ threads });
	const previous = process.env.AMP_DATA_DIR;
	process.env.AMP_DATA_DIR = fixture.path;
	try {
		return await loadAmpRows('daily', { offline: true, timezone: 'UTC', mode }, context);
	} finally {
		if (previous == null) delete process.env.AMP_DATA_DIR;
		else process.env.AMP_DATA_DIR = previous;
	}
}

function summary(row: Awaited<ReturnType<typeof daily>>[number]) {
	return {
		date: row.period,
		input: row.inputTokens,
		output: row.outputTokens,
		created: row.cacheCreationTokens,
		read: row.cacheReadTokens,
		total: row.totalTokens,
		models: row.modelsUsed,
		credits: row.metadata?.credits,
	};
}

void test('Amp looks up the last numeric message ID for each ledger event', async () => {
	const cached = (messageId: number | string, created: number, read: number) =>
		assistant({ cacheCreationInputTokens: created, cacheReadInputTokens: read }, { messageId });
	const event = (toMessageId: number, minute: number, tokens: object) => ({
		timestamp: time(2, minute),
		model: sonnet,
		tokens,
		toMessageId,
	});
	const messages = [
		{ role: 'user' },
		cached(2, 20, 10),
		cached(2, 200, 100),
		cached('2', 9000, 9000),
		cached(3, 30, 40),
	];
	const events = [
		{ ...event(2, 0, { input: 100, output: 50, total: 500 }), credits: 1.25 },
		event(3, 1, { input: 10, output: 5 }),
		event(999, 2, { input: 1, output: 1 }),
	];
	const rows = await daily({
		'ledger.json': JSON.stringify({ id: 'T-ledger', messages, usageLedger: { events } }),
	});
	assert.equal(rows.length, 1);
	assert.deepEqual(summary(rows[0]!), {
		date: '2026-01-02',
		input: 111,
		output: 56,
		created: 230,
		read: 140,
		total: 587,
		models: [sonnet],
		credits: 1.25,
	});
	assert.ok(Math.abs(rows[0]!.totalCost - 0.000927) < 1e-12);
	assert.ok(rows[0]!.modelBreakdowns?.every((item) => !item.missingPricing));
});

void test('Amp reads message usage only when ledger events are absent', async () => {
	const messages = [
		{ role: 'user', content: 'hello' },
		assistant(
			{
				model: haiku,
				inputTokens: 10,
				outputTokens: 178,
				cacheCreationInputTokens: 986,
				cacheReadInputTokens: 11372,
				timestamp: time(3),
				credits: 0.75,
			},
			{ messageId: 10 },
		),
		assistant(
			{ model: gpt, inputTokens: 5, outputTokens: 42, timestamp: time(3, 1) },
			{ messageId: 'm11' },
		),
		assistant(
			{ inputTokens: 7, outputTokens: 3, cacheReadInputTokens: 2, totalTokens: 100 },
			{ messageId: 'm12', timestamp: time(3, 2), model: gpt },
		),
		assistant(
			{ timestamp: 'bad', inputTokens: 1, outputTokens: 1 },
			{ model: gpt, timestamp: time(3, 3) },
		),
		{
			role: 'user',
			usage: { model: gpt, inputTokens: 999, outputTokens: 999, timestamp: time(3, 4) },
		},
	];
	const thread = (day: number, inputTokens: number, usageLedger: object) =>
		JSON.stringify({
			id: 't' + day,
			usageLedger,
			messages: [assistant({ model: gpt, inputTokens, timestamp: time(day) })],
		});
	const rows = await daily({
		'current.json': JSON.stringify({ id: 'T-current', messages }),
		'double.json': thread(5, 999, {
			events: [{ timestamp: time(4), model: gpt, tokens: { input: 1, output: 2 } }],
		}),
		'no-events.json': thread(6, 50, {}),
		'empty-events.json': thread(7, 77, { events: [] }),
	});
	assert.deepEqual(rows.map(summary), [
		{
			date: '2026-01-03',
			input: 23,
			output: 224,
			created: 986,
			read: 11374,
			total: 12695,
			models: [haiku, gpt],
			credits: 0.75,
		},
		{
			date: '2026-01-04',
			input: 1,
			output: 2,
			created: 0,
			read: 0,
			total: 3,
			models: [gpt],
			credits: undefined,
		},
		{
			date: '2026-01-06',
			input: 50,
			output: 0,
			created: 0,
			read: 0,
			total: 50,
			models: [gpt],
			credits: undefined,
		},
	]);
});

void test('Amp retains total-only usage and skips malformed events, messages and files', async () => {
	const unknown = 'unknown-model-x';
	const events = [
		'garbage',
		null,
		{ timestamp: time(5), model: unknown, tokens: { total: 345 } },
		{ timestamp: time(5, 1), model: gpt, tokens: { input: 10, output: 2 } },
		{ timestamp: time(5, 2), model: gpt, tokens: 'not-an-object' },
		{ timestamp: time(5, 3), tokens: { input: 99 } },
		{ timestamp: 'yesterday', model: gpt, tokens: { input: 88 } },
		{ model: gpt, tokens: { input: 77 } },
		{ timestamp: time(5, 4), model: gpt, tokens: { input: 0, output: 0, total: 0 } },
	];
	const messages = [
		'garbage',
		null,
		{
			role: 'user',
			usage: { model: gpt, inputTokens: 999, outputTokens: 999, timestamp: time(6) },
		},
		assistant({ model: unknown, totalTokens: 345, timestamp: time(6) }, { messageId: 'm-1' }),
		assistant(
			{ model: gpt, inputTokens: 1, outputTokens: 1, totalTokens: 5, timestamp: time(6, 1) },
			{ messageId: 2 },
		),
		assistant({ model: gpt, inputTokens: 5, outputTokens: 5, timestamp: 'bad' }),
		assistant({ model: gpt, inputTokens: 0, outputTokens: 0 }, { timestamp: time(6, 2) }),
		assistant({ model: gpt, inputTokens: 3, outputTokens: 4 }),
		assistant({ inputTokens: 8, outputTokens: 9 }, { model: gpt, timestamp: time(6, 3) }),
	];
	const rows = await daily({
		'broken.json': '{"id":"T-broken","usageLedger":',
		'array.json': '[]',
		'no-id.json': JSON.stringify({
			usageLedger: { events: [{ timestamp: time(8), model: gpt, tokens: { input: 999 } }] },
		}),
		'ledger.json': JSON.stringify({ id: 'T-ledger', usageLedger: { events } }),
		'messages.json': JSON.stringify({ id: 'T-messages', usageLedger: 'bad', messages }),
	});
	const expected = { created: 0, read: 0, models: [unknown, gpt], credits: undefined };
	assert.deepEqual(rows.map(summary), [
		{ ...expected, date: '2026-01-05', input: 10, output: 2, total: 357 },
		{ ...expected, date: '2026-01-06', input: 9, output: 10, total: 367 },
	]);
	assert.ok(Math.abs(rows[0]!.totalCost - 0.000014) < 1e-12);
	assert.ok(Math.abs(rows[1]!.totalCost - 0.000029) < 1e-12);
	for (const row of rows) {
		const unpriced = row.modelBreakdowns?.find((item) => item.modelName === unknown);
		assert.equal(unpriced?.cost, 0);
		assert.notEqual(unpriced?.missingPricing, true);
	}
});

void test('Amp prices non-Anthropic models offline and preserves explicit zero credits', async () => {
	const usage = {
		model: 'gpt-5.4',
		inputTokens: 80,
		outputTokens: 45,
		cacheReadInputTokens: 5,
		timestamp: '2026-06-12T02:03:04.000Z',
		credits: 0,
	};
	const messages = [assistant(usage, { messageId: 'text-id' })];
	const rows = await daily({ 'thread.json': JSON.stringify({ id: 'thread', messages }) }, {});
	assert.equal(rows[0]?.metadata?.credits, 0);
	assert.equal(rows[0]?.totalCost, 0.00087625);
});

void test('Amp applies the model context tier and skips calculation in display mode', async () => {
	const messages = [
		assistant({ model: sonnet, inputTokens: 250000, outputTokens: 0, timestamp: time(8) }),
	];
	const threads = { 'pricing.json': JSON.stringify({ id: 'T-pricing', messages }) };
	const context = {
		pricingFetcher: new LiteLLMPricingFetcher({
			offline: true,
			offlineLoader: async () => ({ [sonnet]: basePrice }),
		}),
	};
	const calculated = await daily(threads, context);
	assert.equal(calculated.length, 1);
	assert.ok(Math.abs(calculated[0]!.totalCost - 1.5) < 1e-12);
	const displayed = await daily(threads, context, 'display');
	assert.equal(displayed[0]?.totalCost, 0);
	assert.notEqual(displayed[0]?.modelBreakdowns?.[0]?.missingPricing, true);
});
