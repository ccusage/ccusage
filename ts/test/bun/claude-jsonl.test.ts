import assert from 'node:assert/strict';
import { utimes } from 'node:fs/promises';
import { test } from 'node:test';
import { createFixture } from 'fs-fixture';
import {
	loadDailyUsageData,
	loadSessionBlockData,
	loadSessionData,
} from '../../src/adapter/claude/data-loader.ts';
import { identifySessionBlocks } from '../../src/session-blocks.ts';

const timestamp = '2026-06-11T01:00:00.000Z';
const usage = { input_tokens: 12345, output_tokens: 678 };
const message = { id: 'msg', model: 'claude-sonnet-4-5', usage };
const entry = { timestamp, sessionId: 's', message, requestId: 'req', costUSD: 0.00125 };
const options = { offline: true, timezone: 'UTC', mode: 'display' } as const;

void test('Claude reads spaced JSON, Unicode and scientific notation and rejects malformed fields', async () => {
	const lines = [
		JSON.stringify({ ...entry, cwd: '作業', message: { ...message, content: [{ text: 'é' }] } })
			.replace('"usage":', '"usage" : ')
			.replace('0.00125', '1.25e-3'),
		JSON.stringify({ ...entry, requestId: null }),
		JSON.stringify({ ...entry, requestId: 'invalid1', message: { ...message, model: null } }),
		JSON.stringify({
			...entry,
			requestId: 'invalid2',
			message: { ...message, usage: { ...usage, speed: null } },
		}),
		JSON.stringify({
			...entry,
			requestId: 'invalid3',
			message: { ...message, usage: { ...usage, input_tokens: -1 } },
		}),
		'{"usage":false} {',
	];
	await using fixture = await createFixture({ projects: { p: { 's.jsonl': lines.join('\r\n') } } });
	const rows = await loadDailyUsageData({ ...options, claudePath: fixture.path });
	assert.deepEqual(
		rows.map((row) => [row.inputTokens, row.outputTokens, row.totalCost]),
		[[12345, 678, 0.00125]],
	);
});

void test('Restored logs survive --since and matching session costs sort by ID', async () => {
	const row = (sessionId: string) => JSON.stringify({ ...entry, sessionId, requestId: sessionId });
	await using fixture = await createFixture({
		projects: {
			a: { 'y.jsonl': row('y') },
			b: { 'x.jsonl': row('x') },
		},
	});
	const old = new Date('2020-01-01T00:00:00.000Z');
	await utimes(fixture.getPath('projects/b/x.jsonl'), old, old);
	const config = { ...options, claudePath: fixture.path, since: '20260610' };
	const rows = await loadDailyUsageData(config);
	assert.deepEqual(
		rows.map((row) => row.inputTokens),
		[24690],
	);
	assert.deepEqual(
		(await loadSessionData(config)).map((row) => row.sessionId),
		['x', 'y'],
	);
});

void test('restored agent progress uses the timestamp of its nested usage', async () => {
	const progress = JSON.stringify({
		sessionId: 's',
		timestamp: '2026-05-01T00:00:00Z',
		data: { message: entry },
	});
	for (const prefix of ['', '{"note":"' + 'x'.repeat(30_000) + '"}\n']) {
		await using fixture = await createFixture({
			projects: { p: { 's.jsonl': prefix + progress } },
		});
		const old = new Date('2026-05-01T00:00:00Z');
		await utimes(fixture.getPath('projects/p/s.jsonl'), old, old);
		const rows = await loadDailyUsageData({
			...options,
			claudePath: fixture.path,
			since: '20260610',
		});
		assert.deepEqual(
			rows.map((row) => row.inputTokens),
			[usage.input_tokens],
		);
	}
});

void test('Claude blocks count synthetic usage without naming it as a billable model', () => {
	const [block] = identifySessionBlocks([
		{
			timestamp: new Date(timestamp),
			costUSD: null,
			usage: {
				inputTokens: 2,
				outputTokens: 4,
				cacheCreationInputTokens: 0,
				cacheReadInputTokens: 0,
			},
			model: '<synthetic>',
		},
	]);
	assert.deepEqual(block?.models, []);
	assert.equal(block?.tokenCounts.outputTokens, 4);
});

void test('Claude rejects impossible dates and normalises offsets and whole seconds to UTC', async () => {
	const rows = [
		'2026-02-30T00:00:00.000Z',
		'2026-01-01T25:00:00.000Z',
		'2026-01-01T23:59:59-24:00',
		'2026-01-01T23:59:59.1Z',
		'2026-01-02T01:00:00+03:00',
		'2026-01-01T23:59:59.314-05:30',
		'2026-01-03T23:59:59Z',
	].map((timestamp, index) => JSON.stringify({ ...entry, timestamp, requestId: String(index) }));
	await using fixture = await createFixture({ projects: { a: { 's.jsonl': rows.join('\n') } } });
	const config = { ...options, claudePath: fixture.path };
	const days = await loadDailyUsageData({ ...config, order: 'asc' });
	assert.deepEqual(
		days.map((row) => [row.date, row.inputTokens]),
		[
			['2026-01-01', 12345],
			['2026-01-02', 12345],
			['2026-01-03', 12345],
		],
	);
	const [session] = await loadSessionData(config);
	assert.equal(session?.firstActivity, '2026-01-01T22:00:00.000Z');
	assert.equal(session?.lastActivityTimestamp, '2026-01-03T23:59:59.000Z');
});

void test('Claude keeps replay links across repeated requests and session changes in workers', async () => {
	const changes = [
		[3, 0, true, 2],
		[1, 1, true, 3],
		[3, 1, true, 4],
		[3, 1, true, 3],
		[2, 2, false, 5],
		[1, 1, false, 5],
		[1, 1, false, 5],
	] as const;
	const lines = changes.map(([request, session, isSidechain, input], i) =>
		JSON.stringify({
			timestamp: `2026-09-01T12:00:0${i}.000Z`,
			sessionId: String(session),
			requestId: `req${request}`,
			isSidechain,
			costUSD: (i + 1) / 100,
			message: { ...message, usage: { input_tokens: input, output_tokens: 1 } },
		}),
	);
	const files = Object.fromEntries(
		Array.from({ length: 8 }, (_, i) => [`empty-${i}.jsonl`, '{}\n']),
	);
	await using fixture = await createFixture({
		projects: { p: { ...files, 'session.jsonl': lines.join('\n') } },
	});
	const previous = process.env.CCUSAGE_JSONL_WORKER_THREADS;
	try {
		for (const threads of [0, 3]) {
			process.env.CCUSAGE_JSONL_WORKER_THREADS = String(threads);
			const [row] = await loadDailyUsageData({ ...options, claudePath: fixture.path });
			assert.equal(row?.inputTokens, 10);
			assert.equal(row?.outputTokens, 2);
			assert.equal(row?.totalCost, 0.11);
		}
	} finally {
		if (previous == null) delete process.env.CCUSAGE_JSONL_WORKER_THREADS;
		else process.env.CCUSAGE_JSONL_WORKER_THREADS = previous;
	}
});

void test('Claude joins response blocks across their own tool results and stops at a new prompt', async () => {
	const block = (uuid: string, parentUuid: string | null, second: number, output: number) =>
		JSON.stringify({
			type: 'assistant',
			sessionId: 's',
			uuid,
			parentUuid,
			timestamp: `2026-06-11T01:00:0${second}.000Z`,
			message: {
				...message,
				usage: { input_tokens: 12, output_tokens: output },
				content: [{ type: 'tool_use', id: uuid }],
			},
		});
	const reply = (uuid: string, parentUuid: string, content: unknown) =>
		JSON.stringify({ type: 'user', sessionId: 's', uuid, parentUuid, message: { content } });
	const rows = [
		block('a', null, 1, 1),
		'{"parentUuid":"a","type":"system","uuid":',
		reply('b', 'a', [{ type: 'tool_result', tool_use_id: 'a', content: 'あ'.repeat(90_000) }]),
		block('c', 'b', 2, 3),
		reply('d', 'c', 'another prompt'),
		block('e', 'd', 3, 2),
		reply('f', 'e', [{ type: 'tool_result', tool_use_id: 'a' }]),
		block('g', 'f', 4, 4),
	];
	const files = Object.fromEntries(
		Array.from({ length: 8 }, (_, i) => [`empty-${i}.jsonl`, '{}\n']),
	);
	await using fixture = await createFixture({
		projects: { p: { ...files, 's.jsonl': rows.join('\n') } },
	});
	for (const singleThread of [true, false]) {
		const config = { ...options, claudePath: fixture.path, singleThread };
		for (const report of [await loadDailyUsageData(config), await loadSessionData(config)]) {
			assert.deepEqual(
				report.map((row) => [row.inputTokens, row.outputTokens]),
				[[36, 9]],
			);
		}
		const [block] = await loadSessionBlockData(config);
		assert.equal(block?.tokenCounts.inputTokens, 36);
		assert.equal(block?.tokenCounts.outputTokens, 9);
	}
});

void test('Claude deduplicates each advisor separately from its requestless parent', async () => {
	const block = (uuid: string, parentUuid: string | null, second: number) =>
		JSON.stringify({
			type: 'assistant',
			sessionId: 's',
			uuid,
			parentUuid,
			timestamp: `2026-06-11T01:00:0${second}.000Z`,
			message: {
				...message,
				usage: {
					input_tokens: 100,
					output_tokens: second * 2 - 1,
					iterations: [
						{
							type: 'advisor_message',
							model: 'claude-opus-4-5',
							input_tokens: 10,
							output_tokens: second * 2,
						},
					],
				},
			},
		});
	const files = Object.fromEntries(
		Array.from({ length: 8 }, (_, i) => [`empty-${i}.jsonl`, '{}\n']),
	);
	const lines = [block('a', null, 1), block('b', 'a', 2)];
	await using fixture = await createFixture({
		projects: { p: { ...files, 's.jsonl': lines.join('\n') } },
	});
	for (const singleThread of [true, false]) {
		const config = { ...options, claudePath: fixture.path, singleThread };
		const [daily] = await loadDailyUsageData(config);
		const [session] = await loadSessionData(config);
		const [block] = await loadSessionBlockData(config);
		for (const usage of [daily, session, block?.tokenCounts]) {
			assert.equal(usage?.inputTokens, 110);
			assert.equal(usage?.outputTokens, 7);
		}
	}
});

void test('Claude joins overlapping timestamp and response matches only in their own session', async () => {
	const row = (sessionId: string, uuid: string, parentUuid: string | null, second: number) =>
		JSON.stringify({
			type: 'assistant',
			uuid,
			parentUuid,
			sessionId,
			timestamp: `2026-06-${sessionId === 'first' ? 11 : 12}T01:00:0${second}.000Z`,
			message,
		});
	const lines = [
		row('first', 'a', null, 1),
		row('first', 'b', null, 2),
		row('first', 'c', 'a', 2),
		row('first', 'd', 'b', 3),
		row('second', 'a', null, 4),
		row('second', 'e', 'd', 5),
	];
	await using fixture = await createFixture({
		projects: { p: { 's.jsonl': lines.join('\n') } },
	});
	const config = { ...options, claudePath: fixture.path };
	const daily = await loadDailyUsageData({ ...config, order: 'asc' });
	assert.deepEqual(
		daily.map((row) => [row.date, row.inputTokens]),
		[
			['2026-06-11', usage.input_tokens],
			['2026-06-12', usage.input_tokens * 2],
		],
	);
	assert.deepEqual(
		(await loadSessionData(config)).map((row) => [row.sessionId, row.inputTokens]),
		[['s', usage.input_tokens * 3]],
	);
});

void test('Claude worker batches retain missing prices and replay order after a since probe', async () => {
	const files = Object.fromEntries(
		Array.from({ length: 137 }, (_, i) => [
			`session-${i}.jsonl`,
			JSON.stringify({
				timestamp,
				requestId: `req-${i % 63}`,
				sessionId: 'shared',
				message: {
					...message,
					model: i % 2 === 0 ? 'claude-opus-4-70' : message.model,
					usage: { ...usage, input_tokens: i + 1 },
				},
			}),
		]),
	);
	await using fixture = await createFixture({ projects: { p: files } });
	const config = {
		...options,
		claudePath: fixture.path,
		mode: 'calculate',
		since: '20260601',
	} as const;
	const previous = process.env.CCUSAGE_JSONL_WORKER_THREADS;
	try {
		process.env.CCUSAGE_JSONL_WORKER_THREADS = '2';
		const expected = await loadDailyUsageData({ ...config, singleThread: true });
		assert.ok(expected[0]?.modelBreakdowns.some((model) => model.missingPricing));
		assert.deepEqual(await loadDailyUsageData(config), expected);
		assert.deepEqual(
			await loadSessionData(config),
			await loadSessionData({ ...config, singleThread: true }),
		);
	} finally {
		if (previous == null) delete process.env.CCUSAGE_JSONL_WORKER_THREADS;
		else process.env.CCUSAGE_JSONL_WORKER_THREADS = previous;
	}
});
