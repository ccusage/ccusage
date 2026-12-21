import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createFixture } from 'fs-fixture';
import { loadCodexReportRows } from '../../src/adapter/codex/index.ts';
import { loadCodexDedupedUsage } from '../../src/adapter/codex/loader.ts';
import { parseCodexSessionFile } from '../../src/adapter/codex/parser.ts';

async function withCodexHome<T>(home: string, workers: number, load: () => Promise<T>) {
	const previousHome = process.env.CODEX_HOME;
	const previousWorkers = process.env.CCUSAGE_JSONL_WORKER_THREADS;
	try {
		process.env.CODEX_HOME = home;
		process.env.CCUSAGE_JSONL_WORKER_THREADS = String(workers);
		return await load();
	} finally {
		if (previousHome == null) delete process.env.CODEX_HOME;
		else process.env.CODEX_HOME = previousHome;
		if (previousWorkers == null) delete process.env.CCUSAGE_JSONL_WORKER_THREADS;
		else process.env.CCUSAGE_JSONL_WORKER_THREADS = previousWorkers;
	}
}

function loadSessions(home: string, workers: number) {
	return withCodexHome(home, workers, loadCodexDedupedUsage);
}

void test('Codex sessions sort by decreasing cost, then by identifier for ties', async () => {
	const event = (timestamp: number, input: number) =>
		JSON.stringify({ timestamp, model: 'gpt-5', usage: { input } });
	await using fixture = await createFixture({
		sessions: {
			'a.jsonl': event(3, 4),
			'b.jsonl': event(1, 4),
			'c.jsonl': event(2, 100),
		},
	});
	const rows = await withCodexHome(fixture.path, 0, () =>
		loadCodexReportRows('session', { offline: true }, {}),
	);
	assert.deepEqual(
		rows.map((row) => 'sessionId' in row && row.sessionId),
		['c', 'a', 'b'],
	);
});

void test('Codex counts usage between large fields regardless of key order', async () => {
	const padding = '日本語'.repeat(1024);
	await using fixture = await createFixture({
		'result.jsonl': JSON.stringify({
			type: 'response_item',
			timestamp: '2026-01-01T00:00:00Z',
			before: padding,
			data: { model: 'gpt-5', usage: { input_tokens: 42, output_tokens: 5 } },
			after: padding,
		}),
	});
	const { events } = await parseCodexSessionFile({
		sessionsDir: fixture.path,
		filePath: fixture.getPath('result.jsonl'),
	});
	assert.deepEqual(
		events.map((event) => event.totalTokens),
		[47],
	);
});

void test('Codex recognises reordered payloads and keeps model context across malformed lines', async () => {
	const records = [
		'',
		'{"payload":{"type":"nested","model":"gpt-5-mini"},"type":"turn_context"}',
		'{"type":"event_msg","payload":{"type":"token_count"',
		'{"type":"event_msg","timestamp":"2026-01-01T00:00:00Z","payload":{"info":{"last_token_usage":{"input":7}},"type":"token_count"}}',
	];
	await using fixture = await createFixture({
		'rollout.jsonl.zst': Bun.zstdCompressSync(records.join('\r\n')),
	});
	const { events } = await parseCodexSessionFile({
		sessionsDir: fixture.path,
		filePath: fixture.getPath('rollout.jsonl.zst'),
	});
	assert.deepEqual(
		events.map(({ model, inputTokens }) => [model, inputTokens]),
		[['gpt-5-mini', 7]],
	);
});

void test('Codex follows a rollout compressed or restored between discovery and opening', async () => {
	const line = '{"timestamp":1,"model":"gpt-5","usage":{"input_tokens":23}}';
	await using fixture = await createFixture({
		'compressed.jsonl.zst': Bun.zstdCompressSync(line),
		'restored.jsonl': line,
	});
	for (const name of ['compressed.jsonl', 'restored.jsonl.zst']) {
		const { events } = await parseCodexSessionFile({
			sessionsDir: fixture.path,
			filePath: fixture.getPath(name),
		});
		assert.equal(events.length, 1);
		assert.equal(events[0]?.inputTokens, 23);
		assert.equal(events[0]?.sessionId, name.split('.')[0]);
	}
});

void test('Codex keeps complete records before a truncated Zstandard frame', async () => {
	const entry = '{"timestamp":1,"usage":{"input_tokens":19}}\n';
	await using fixture = await createFixture({
		'partial.jsonl.zst': Buffer.concat([
			Bun.zstdCompressSync(entry),
			Bun.zstdCompressSync(entry).subarray(0, -8),
		]),
	});
	const { events } = await parseCodexSessionFile({
		sessionsDir: fixture.path,
		filePath: fixture.getPath('partial.jsonl.zst'),
	});
	assert.deepEqual(
		events.map((event) => event.totalTokens),
		[19],
	);
});

void test('Codex preserves escaped keys and split UTF-8 when compressed data outgrows the buffer', async () => {
	const first = '{"timestamp":1,"us\\u0061ge":{"input":21}}';
	const last = JSON.stringify({ timestamp: 2, model: '日本語', usage: { output: 8 } });
	const padding = '{"payload":"' + 'x'.repeat(4096) + '"}\n';
	await using fixture = await createFixture({
		'large.jsonl.zst': Buffer.concat([
			Bun.zstdCompressSync(first + '\r\n' + padding.repeat(2100)),
			Bun.zstdCompressSync(last),
		]),
	});
	const { events } = await parseCodexSessionFile({
		sessionsDir: fixture.path,
		filePath: fixture.getPath('large.jsonl.zst'),
	});
	assert.deepEqual(
		events.map((event) => [event.model, event.totalTokens]),
		[
			['gpt-5', 21],
			['日本語', 8],
		],
	);
});

void test('Codex prefers current and uncompressed rollouts over duplicate archives', async () => {
	const data = '{"timestamp":1,"usage":{"input":21}}';
	const other = '{"timestamp":2,"usage":{"input":64}}';
	await using fixture = await createFixture({
		sessions: {
			'foo.jsonl': data,
			'foo.jsonl.zst': Bun.zstdCompressSync(other),
			'bar.jsonl.zst': Bun.zstdCompressSync(data.replace('21', '9')),
			notjsonl: other,
		},
		archived_sessions: { 'bar.jsonl': other },
	});
	const rows = await loadSessions(fixture.path, 0);
	assert.deepEqual(
		rows.map(({ sessionId, usage }) => [sessionId, usage.input_tokens]),
		[
			['bar', 9],
			['foo', 21],
		],
	);
});

for (const workers of [0, 2]) {
	void test(`Codex reconciles forks with a later archived parent and keeps the child's own turns (${workers} workers)`, async () => {
		const parent = [
			'{"type":"session_meta","timestamp":1,"payload":{"id":"p"}}',
			'{"timestamp":2,"usage":{"input_tokens":17}}',
			'{"timestamp":3,"type":"token_usage_record","payload":{"response_id":"c","usage":{"input_tokens":5}}}',
			'{"timestamp":4,"type":"compacted","payload":{"compaction_response_id":"c"}}',
			'{"timestamp":12,"usage":{"input_tokens":25}}',
		];
		const child = [
			'  ',
			'{"type":"session_meta","timestamp":6,"payload":{"id":"b","forked_from_id":"p"}}',
			'{"timestamp":6,"usage":{"input_tokens":17}}',
			'{"timestamp":7,"type":"token_usage_record","payload":{"thread_id":"p","response_id":"c","usage":{"input_tokens":5}}}',
			'{"timestamp":7,"type":"compacted","payload":{"compaction_response_id":"c"}}',
			'{"timestamp":8,"usage":{"input_tokens":31}}',
			'{"timestamp":9,"type":"event_msg","payload":{"type":"thread_settings_applied","thread_id":"b"}}',
			'{"timestamp":10,"usage":{"input_tokens":17}}',
		];
		await using fixture = await createFixture({
			sessions: {
				'child.jsonl': child.join('\n'),
				'empty.jsonl': '',
				'other.jsonl': '{"timestamp":11,"usage":{"input_tokens":3}}',
			},
			archived_sessions: {
				'parent.jsonl.zst': Bun.zstdCompressSync(parent.join('\n')),
			},
		});
		const rows = await loadSessions(fixture.path, workers);
		assert.deepEqual(
			rows.map(({ sessionId, usage }) => [sessionId, usage.input_tokens]),
			[
				['child', 17],
				['other', 3],
				['parent', 17],
				['parent', 25],
				['parent', 5],
			],
		);
	});
}

void test('Codex workers retain subsequent files after sending large session results', async () => {
	const logs = Object.fromEntries(
		Array.from({ length: 6 }, (_, file) => [
			'rollout-' + file + '.jsonl',
			Array.from({ length: 2100 }, (_, index) =>
				JSON.stringify({
					timestamp: 10000 * (file + 1) + index,
					model: 'gpt-5',
					usage: { input_tokens: index + 1 },
				}),
			).join('\n'),
		]),
	);
	await using fixture = await createFixture({ sessions: logs });
	const serial = await loadSessions(fixture.path, 0);
	assert.equal(serial.length, 12_600);
	assert.deepEqual(await loadSessions(fixture.path, 2), serial);
});

void test('Codex distinguishes models, token counts and repetitions at the same instant across copies', async () => {
	const usage = [
		'{"timestamp":1000,"model":"gpt-5","usage":{"input_tokens":11}}',
		'{"timestamp":1000,"model":"gpt-5-mini","usage":{"input_tokens":11}}',
		'{"timestamp":1000,"model":"gpt-5","usage":{"input_tokens":42}}',
		'{"timestamp":1000,"model":"gpt-5","usage":{"input_tokens":42}}',
	];
	await using fixture = await createFixture({
		sessions: {
			'a.jsonl': usage.join('\n'),
			'b.jsonl': usage.toReversed().join('\n'),
		},
	});
	const rows = await loadSessions(fixture.path, 0);
	assert.deepEqual(
		rows
			.map(({ sessionId, model, usage }) => [sessionId, model, usage.input_tokens] as const)
			.sort((a, b) => a[1].localeCompare(b[1]) || a[2] - b[2]),
		[
			['a', 'gpt-5', 11],
			['a', 'gpt-5', 42],
			['a', 'gpt-5', 42],
			['a', 'gpt-5-mini', 11],
		],
	);
});

void test('Codex preserves alias priority, rejects malformed aliases and clamps cache counts', async () => {
	const usage = [
		'{"timestamp":1,"usage":{"input_tokens":88,"prompt_tokens":{},"output_tokens":2}}',
		'{"timestamp":2,"usage":{"prompt_tokens":7,"input_tokens":"10","cache_read_input_tokens":6,"cache_write_input_tokens":9,"completion_tokens":1}}',
	];
	await using fixture = await createFixture({ 'limits.jsonl': usage.join('\n') });
	const { events } = await parseCodexSessionFile({
		sessionsDir: fixture.path,
		filePath: fixture.getPath('limits.jsonl'),
	});
	assert.equal(events.length, 1);
	assert.equal(events[0]!.inputTokens, 10);
	assert.equal(events[0]!.cachedInputTokens, 6);
	assert.equal(events[0]!.cacheCreationTokens, 4);
	assert.equal(events[0]!.totalTokens, 11);
});
