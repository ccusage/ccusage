import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { LiteLLMModelPricing } from '../../src/internal/pricing.ts';
import { scheduledRate } from '../../src/adapter/price-schedules.ts';

type ExpectedRate = readonly [
	input: number,
	output: number,
	cacheCreation: number,
	cacheRead: number,
];
type RateCase = readonly [
	model: string,
	time: number,
	context: number,
	provider: string | undefined,
	expected: ExpectedRate,
];
type NoRateCase = readonly [
	model: string,
	time: number,
	context: number,
	provider: string | undefined,
];

const at = (iso: string) => Date.parse(iso);

function assertRate(rate: LiteLLMModelPricing | undefined, expected: ExpectedRate, label: string) {
	assert.ok(rate != null, `${label}: expected a scheduled rate`);
	const actual: ExpectedRate = [
		(rate.input_cost_per_token ?? Number.NaN) * 1e6,
		(rate.output_cost_per_token ?? Number.NaN) * 1e6,
		(rate.cache_creation_input_token_cost ?? Number.NaN) * 1e6,
		(rate.cache_read_input_token_cost ?? Number.NaN) * 1e6,
	];
	assert.deepEqual(
		actual.map((value) => Number(value.toFixed(9))),
		expected.map((value) => Number(value.toFixed(9))),
		label,
	);
}

function label(model: string, time: number, provider: string | undefined, context: number) {
	return `${model} at ${new Date(time).toISOString()} context=${context} provider=${provider ?? 'omitted'}`;
}

function assertRates(cases: readonly RateCase[]) {
	for (const [model, time, context, provider, expected] of cases) {
		assertRate(
			scheduledRate(model, time, context, provider),
			expected,
			label(model, time, provider, context),
		);
	}
}

function assertNoRates(cases: readonly NoRateCase[]) {
	for (const [model, time, context, provider] of cases) {
		assert.equal(
			scheduledRate(model, time, context, provider),
			undefined,
			label(model, time, provider, context),
		);
	}
}

function requireRate(model: string, time: number, context: number, provider?: string) {
	const rate = scheduledRate(model, time, context, provider);
	assert.ok(rate != null, label(model, time, provider, context));
	return rate;
}

function costOf(rate: LiteLLMModelPricing) {
	return (
		100 * (rate.input_cost_per_token ?? 0) +
		50 * (rate.output_cost_per_token ?? 0) +
		20 * (rate.cache_creation_input_token_cost ?? 0) +
		10 * (rate.cache_read_input_token_cost ?? 0)
	);
}

function assertClose(actual: number, expected: number, label: string) {
	assert.ok(Math.abs(actual - expected) < 1e-12, `${label}: ${actual} != ${expected}`);
}

const grokCodeFastFlatRow = {
	input_cost_per_token: 1e-6,
	output_cost_per_token: 2e-6,
	cache_creation_input_token_cost: 1e-6,
	cache_read_input_token_cost: 0.2e-6,
} satisfies LiteLLMModelPricing;

const gemini4FlatRow = {
	input_cost_per_token: 4e-6,
	output_cost_per_token: 20e-6,
	cache_creation_input_token_cost: 4e-6,
	cache_read_input_token_cost: 0.2e-6,
} satisfies LiteLLMModelPricing;

void test('DeepSeek schedules keep UTC windows and the September V4.1 Flash handoff', () => {
	assertRates([
		[
			'deepseek-v4-pro',
			at('2026-08-16T15:59:59.999Z'),
			0,
			undefined,
			[0.435, 0.87, 0.435, 0.003625],
		],
		['deepseek-v4-pro', at('2026-08-16T16:00:00Z'), 0, undefined, [0.66, 1.98, 0.66, 0.022]],
		['deepseek-v4-pro', at('2026-08-17T01:00:00Z'), 0, undefined, [1.32, 3.96, 1.32, 0.044]],
		['deepseek-v4-pro', at('2026-08-17T04:00:00Z'), 0, undefined, [0.66, 1.98, 0.66, 0.022]],
		['deepseek-v4-pro', at('2026-08-17T06:00:00Z'), 0, undefined, [1.32, 3.96, 1.32, 0.044]],
		['deepseek-v4-pro', at('2026-08-22T02:00:00Z'), 0, undefined, [0.66, 1.98, 0.66, 0.022]],
		['deepseek-v4-flash', at('2026-08-16T15:59:59.999Z'), 0, undefined, [0.14, 0.28, 0.14, 0.0028]],
		['deepseek-v4-flash', at('2026-08-17T01:00:00Z'), 0, undefined, [0.44, 1.32, 0.44, 0.014]],
		['deepseek-v4-flash', at('2026-09-09T05:00:00Z'), 0, undefined, [0.22, 0.66, 0.22, 0.007]],
		['deepseek-v4-flash', at('2026-09-10T03:59:59.999Z'), 0, undefined, [0.44, 1.32, 0.44, 0.014]],
		['deepseek-v4-flash', at('2026-09-10T04:00:00Z'), 0, undefined, [0.15, 0.6, 0.15, 0.003]],
		['deepseek-v4-flash', at('2026-09-10T04:00:00Z'), 250_000, undefined, [0.15, 0.6, 0.15, 0.003]],
		['deepseek-v4-flash', at('2026-09-10T06:00:00Z'), 0, undefined, [0.3, 1.2, 0.3, 0.006]],
		[
			'deepseek-v4-flash-vision-exp',
			at('2026-08-17T01:00:00Z'),
			0,
			undefined,
			[0.44, 1.32, 0.44, 0.014],
		],
		[
			'deepseek-v4-flash-vision-exp',
			at('2026-09-10T04:00:00Z'),
			0,
			undefined,
			[0.15, 0.6, 0.15, 0.003],
		],
		['deepseek-flash', at('2026-09-10T03:59:59.999Z'), 0, undefined, [0.3, 1.2, 0.3, 0.006]],
		['deepseek-flash', at('2026-09-10T04:00:00Z'), 0, undefined, [0.15, 0.6, 0.15, 0.003]],
		['deepseek-flash', at('2026-09-10T06:00:00Z'), 0, undefined, [0.3, 1.2, 0.3, 0.006]],
		['deepseek-flash', at('2026-11-18T09:00:00+08:00'), 0, undefined, [0.3, 1.2, 0.3, 0.006]],
		['deepseek-flash', at('2026-11-18T10:00:00Z'), 0, undefined, [0.15, 0.6, 0.15, 0.003]],
	]);
});

void test('Claude 4.6 schedules keep the 1M GA premium window and 200k whole-request threshold', () => {
	assertRates([
		['claude-sonnet-4-6', at('2026-03-12T23:59:59.999Z'), 200_001, undefined, [6, 22.5, 7.5, 0.6]],
		[
			'claude-sonnet-4-6',
			at('2026-03-12T23:59:59.999Z'),
			200_001,
			'anthropic',
			[6, 22.5, 7.5, 0.6],
		],
		[
			'claude-sonnet-4-6',
			at('2026-03-12T23:59:59.999Z'),
			200_001,
			'Anthropic',
			[6, 22.5, 7.5, 0.6],
		],
		['claude-opus-4-6', at('2026-03-12T23:59:59.999Z'), 200_001, 'unknown', [10, 37.5, 12.5, 1]],
	]);
	assertNoRates([
		['claude-sonnet-4-6', at('2026-03-12T23:59:59.999Z'), 200_000, undefined],
		['claude-sonnet-4-6', at('2026-03-12T23:59:59.999Z'), 200_001, 'google'],
		['claude-sonnet-4-6', at('2026-03-12T23:59:59.999Z'), 200_001, 'openrouter'],
		['claude-sonnet-4-6', at('2026-03-12T23:59:59.999Z'), 200_001, 'vertex-ai'],
		['claude-sonnet-4-6', at('2026-03-13T00:00:00Z'), 200_001, 'anthropic'],
		['claude-opus-4-6', at('2026-03-12T23:59:59.999Z'), 200_000, undefined],
		['claude-opus-4-6', at('2026-03-13T00:00:00Z'), 300_000, undefined],
	]);
});

void test('Gemini 2.5 Pro keeps published rates, its 200k tier and the 2027 successor', () => {
	assertRates([
		['gemini-2.5-pro', at('2026-11-30T23:59:59.999Z'), 200_000, undefined, [1.25, 10, 1.25, 0.125]],
		['gemini-2-5-pro', at('2026-11-30T23:59:59.999Z'), 200_001, 'google', [2.5, 15, 2.5, 0.25]],
		[
			'google/gemini-2.5-pro',
			at('2026-11-30T23:59:59.999Z'),
			200_001,
			undefined,
			[2.5, 15, 2.5, 0.25],
		],
		['gemini-2.5-pro', at('2026-12-01T00:00:00Z'), 200_001, 'google', [0.75, 3.75, 0.75, 0.075]],
		['gemini-2.5-pro', at('2026-12-31T23:59:59.999Z'), 0, 'gemini', [0.75, 3.75, 0.75, 0.075]],
		['gemini-2.5-pro', at('2027-01-01T00:00:00Z'), 200_001, 'vertex-ai', [1.5, 7.5, 1.5, 0.15]],
		['gemini-2.5-pro', at('2027-01-02T00:00:00Z'), 0, undefined, [1.5, 7.5, 1.5, 0.15]],
	]);
	assertNoRates([
		['gemini-2.5-pro', at('2026-11-30T23:59:59.999Z'), 0, 'openrouter'],
		['gemini-2.5-pro', at('2026-11-30T23:59:59.999Z'), 0, 'custom'],
		['gemini-2.5-pro', at('2026-12-01T00:00:00Z'), 0, 'deepseek'],
	]);
});

void test('Gemini 2.5 Flash keeps one rate across the December and January changes', () => {
	assertRates([
		['gemini-2.5-flash', at('2026-01-02T00:00:00Z'), 0, undefined, [0.3, 2.5, 0.3, 0.03]],
		['gemini-2-5-flash', at('2026-11-30T23:59:59.999Z'), 0, 'google', [0.3, 2.5, 0.3, 0.03]],
		['gemini-2.5-flash', at('2026-12-01T00:00:00Z'), 0, 'gemini', [0.3, 2.5, 0.3, 0.03]],
		['gemini-2.5-flash', at('2026-12-02T00:00:00Z'), 0, 'google', [0.3, 2.5, 0.3, 0.03]],
		['gemini-2.5-flash', at('2027-01-01T00:00:00Z'), 0, 'google', [0.3, 2.5, 0.3, 0.03]],
		['gemini-2.5-flash', at('2027-01-02T00:00:00Z'), 0, undefined, [0.3, 2.5, 0.3, 0.03]],
	]);
});

void test('Gemini 4 Argon and Carbon step to higher rates on 1 December 2026 UTC', () => {
	for (const model of ['gemini-4-argon', 'gemini-4-carbon']) {
		assertRates([
			[model, at('2026-11-30T23:59:59.999Z'), 0, undefined, [2, 10, 2, 0.1]],
			[model, at('2026-12-01T00:00:00Z'), 0, 'google', [4, 20, 4, 0.2]],
			[model, at('2027-01-02T00:00:00Z'), 0, 'vertex-ai', [4, 20, 4, 0.2]],
		]);
	}
});

void test('Gemini 3.6, 3.7 and 3.8 Flash step on 1 January 2027 UTC', () => {
	for (const model of [
		'gemini-3.6-flash',
		'gemini-3-6-flash',
		'gemini-3.7-flash',
		'gemini-3-7-flash',
		'gemini-3.8-flash',
		'gemini-3-8-flash',
	]) {
		assertRates([
			[model, at('2026-01-02T00:00:00Z'), 0, undefined, [0.75, 3.75, 0.75, 0.075]],
			[model, at('2026-12-31T23:59:59.999Z'), 0, 'google', [0.75, 3.75, 0.75, 0.075]],
			[model, at('2027-01-01T00:00:00Z'), 0, 'google', [1.5, 7.5, 1.5, 0.15]],
		]);
	}
});

void test('Gemini TTS and Robotics schedules step on 1 January 2027 UTC', () => {
	const cases: RateCase[] = [
		['gemini-3.8-flash-tts', at('2026-12-31T23:59:59.999Z'), 0, undefined, [0.5, 9, 0.5, 0.05]],
		['gemini-3.8-flash-tts', at('2027-01-01T00:00:00Z'), 0, 'google', [1, 18, 1, 0.1]],
		['gemini-3-8-flash-tts', at('2027-01-02T00:00:00Z'), 0, undefined, [1, 18, 1, 0.1]],
		[
			'gemini-3.8-flash-lite-tts',
			at('2026-12-31T23:59:59.999Z'),
			0,
			undefined,
			[0.5, 6, 0.5, 0.05],
		],
		['gemini-3.8-flash-lite-tts', at('2027-01-01T00:00:00Z'), 0, 'google', [1, 12, 1, 0.1]],
		['gemini-3-8-flash-lite-tts', at('2027-01-02T00:00:00Z'), 0, undefined, [1, 12, 1, 0.1]],
		['gemini-robotics-er-2-preview', at('2026-12-31T23:59:59.999Z'), 0, undefined, [1, 5, 1, 0.1]],
		['gemini-robotics-er-2-preview', at('2027-01-01T00:00:00Z'), 0, 'google', [2, 10, 2, 0.2]],
		[
			'gemini-robotics-er-2-streaming-preview',
			at('2026-12-31T23:59:59.999Z'),
			0,
			undefined,
			[1, 5, 1, 0.1],
		],
		[
			'gemini-robotics-er-2-streaming-preview',
			at('2027-01-01T00:00:00Z'),
			0,
			'google',
			[2, 10, 2, 0.2],
		],
	];
	assertRates(cases);
});

void test('Grok Code Fast aliases share the May 2026 switch and 200k whole-request tier', () => {
	for (const model of ['grok-code-fast-1', 'grok-code-fast', 'grok-code-fast-1-0825']) {
		assertRates([
			[model, at('2026-05-15T14:59:11.999Z'), 250_000, undefined, [0.2, 1.5, 0.2, 0.02]],
			[model, at('2026-05-15T14:59:12Z'), 199_999, undefined, [1, 2, 1, 0.2]],
			[model, at('2026-05-15T14:59:12Z'), 200_000, undefined, [2, 4, 2, 0.4]],
		]);
	}
});

void test('Provider routes restrict schedules to direct or host billing vendors', () => {
	assertRates([
		['deepseek-v4-flash', at('2026-08-17T01:00:00Z'), 0, 'DeepSeek', [0.44, 1.32, 0.44, 0.014]],
		[
			'deepseek-v4-flash',
			at('2026-08-17T01:00:00Z'),
			0,
			'deepseek-official',
			[0.44, 1.32, 0.44, 0.014],
		],
		[
			'deepseek-v4-flash',
			at('2026-08-17T01:00:00Z'),
			0,
			'deepseek_account',
			[0.44, 1.32, 0.44, 0.014],
		],
		['gemini-4-argon', at('2026-11-30T23:59:59.999Z'), 0, 'gemini', [2, 10, 2, 0.1]],
		['gemini-4-argon', at('2026-11-30T23:59:59.999Z'), 0, 'google-vertex', [2, 10, 2, 0.1]],
		['gemini-4-argon', at('2026-11-30T23:59:59.999Z'), 0, 'vertex_ai', [2, 10, 2, 0.1]],
		['gemini-4-argon', at('2026-11-30T23:59:59.999Z'), 0, 'Vertex-AI', [2, 10, 2, 0.1]],
		['gemini-4-argon', at('2026-11-30T23:59:59.999Z'), 0, 'google_vertex_ai', [2, 10, 2, 0.1]],
		['gemini-4-argon', at('2026-11-30T23:59:59.999Z'), 0, 'UNKNOWN', [2, 10, 2, 0.1]],
		['gemini-4-argon', at('2026-11-30T23:59:59.999Z'), 0, '', [2, 10, 2, 0.1]],
		['grok-code-fast-1', at('2026-05-15T14:59:12Z'), 0, 'xai', [1, 2, 1, 0.2]],
		['claude-sonnet-4-6', at('2026-03-12T00:00:00Z'), 200_001, 'anthropic', [6, 22.5, 7.5, 0.6]],
	]);
	assertNoRates([
		['deepseek-v4-flash', at('2026-08-17T01:00:00Z'), 0, 'google'],
		['deepseek-v4-flash', at('2026-08-17T01:00:00Z'), 0, 'openrouter'],
		['gemini-4-argon', at('2026-11-30T23:59:59.999Z'), 0, 'deepseek'],
		['gemini-4-argon', at('2026-11-30T23:59:59.999Z'), 0, 'custom'],
		['grok-code-fast-1', at('2026-05-15T14:59:12Z'), 0, 'google'],
		['grok-code-fast-1', at('2026-05-15T14:59:12Z'), 0, 'openrouter'],
		['claude-sonnet-4-6', at('2026-03-12T00:00:00Z'), 200_001, 'openrouter'],
		['gemini-2.5-pro-image', at('2026-12-01T00:00:00Z'), 0, undefined],
		['grok-code-fast-2', at('2026-05-15T14:59:12Z'), 0, undefined],
	]);
});

void test('OpenCode provider probes match Rust direct, host and unknown routing costs', () => {
	const probeTime = at('2026-01-02T00:00:00Z');
	const allowedGrokProviders = ['xai', 'XAI', 'unknown', '', '  ', undefined];
	for (const provider of allowedGrokProviders) {
		const rate = requireRate('grok-code-fast-1', probeTime, 0, provider);
		assertClose(costOf(rate), 0.0000992, `grok-code-fast-1 ${provider ?? 'omitted'}`);
	}
	const foreignGrokProviders = ['google', 'openrouter', 'custom', 'bedrock'];
	for (const provider of foreignGrokProviders) {
		assert.equal(
			scheduledRate('grok-code-fast-1', probeTime, 0, provider),
			undefined,
			`grok-code-fast-1 ${provider}`,
		);
		assertClose(costOf(grokCodeFastFlatRow), 0.000222, `grok-code-fast-1 flat ${provider}`);
	}
	const allowedArgonProviders = [
		'google',
		'gemini',
		'vertex-ai',
		'google-vertex',
		'vertex_ai',
		'unknown',
		undefined,
	];
	for (const provider of allowedArgonProviders) {
		const rate = requireRate('gemini-4-argon', probeTime, 0, provider);
		assertClose(costOf(rate), 0.000741, `gemini-4-argon ${provider ?? 'omitted'}`);
	}
	const foreignArgonProviders = ['custom', 'openrouter'];
	for (const provider of foreignArgonProviders) {
		assert.equal(
			scheduledRate('gemini-4-argon', probeTime, 0, provider),
			undefined,
			`gemini-4-argon ${provider}`,
		);
		assertClose(costOf(gemini4FlatRow), 0.001482, `gemini-4-argon flat ${provider}`);
	}
});

void test('Schedules share rate rows across aliases and normalised model spellings', () => {
	const grokTime = at('2027-01-02T00:00:00Z');
	const grok = requireRate('grok-code-fast-1', grokTime, 0);
	assert.strictEqual(requireRate('grok-code-fast', grokTime, 0), grok);
	assert.strictEqual(requireRate('grok-code-fast-1-0825', grokTime, 0), grok);
	const flash = requireRate('gemini-3.8-flash', grokTime, 0);
	assert.strictEqual(requireRate('gemini-3-8-flash', grokTime, 0), flash);
	assert.strictEqual(requireRate('gemini-3.7-flash', grokTime, 0), flash);
	assert.strictEqual(requireRate('gemini-3.6-flash', grokTime, 0), flash);
	const argon = requireRate('gemini-4-argon', grokTime, 0);
	assert.strictEqual(requireRate('gemini-4-carbon', grokTime, 0), argon);
	const robotics = requireRate('gemini-robotics-er-2-preview', grokTime, 0);
	assert.strictEqual(requireRate('gemini-robotics-er-2-streaming-preview', grokTime, 0), robotics);
	const v4Flash = requireRate('deepseek-v4-flash', at('2026-08-17T01:00:00Z'), 0);
	assert.strictEqual(
		requireRate('deepseek-v4-flash-vision-exp', at('2026-08-17T01:00:00Z'), 0),
		v4Flash,
	);
	assert.strictEqual(
		requireRate('deepseek-v4-flash', at('2026-09-10T04:00:00Z'), 0),
		requireRate('deepseek-flash', at('2026-09-10T04:00:00Z'), 0),
	);
	assert.strictEqual(
		requireRate('gemini-2.5-pro', at('2026-12-01T00:00:00Z'), 0),
		requireRate('gemini-3.8-flash', at('2026-12-01T00:00:00Z'), 0),
	);
});
