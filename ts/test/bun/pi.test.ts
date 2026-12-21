import assert from 'node:assert/strict';
import { symlink } from 'node:fs/promises';
import { test } from 'node:test';
import { createFixture } from 'fs-fixture';
import { detectPi, loadPiRows } from '../../src/adapter/pi/index.ts';
import { loadPiUsageEntries } from '../../src/adapter/pi/parser.ts';

const first = '2026-01-02T10:00:00.000Z';

function message(input: number, timestamp = first, model = 'gpt-5', total = 0.01) {
	const usage = { input, output: 1, cost: { total } };
	return JSON.stringify({
		type: 'message',
		timestamp,
		message: { role: 'assistant', model, usage },
	});
}

function report(
	piPath: string,
	kind: 'daily' | 'session',
	mode: 'auto' | 'display' | 'calculate' = 'auto',
) {
	return loadPiRows(kind, { piPath, offline: true, timezone: 'UTC', mode });
}

function session(lines: string[]) {
	return createFixture({ project: { 'session-id.jsonl': lines.join('\n') } });
}

void test('Pi scopes session IDs by project and orders sessions by cost then ID', async () => {
	const a = message(1, first, 'alpha', 1);
	const b = message(1, '2026-01-02T11:00:00.000Z', 'alpha', 2);
	const earlier = message(1, '2026-01-02T09:00:00.000Z', 'zulu', 2);
	await using fixture = await createFixture({
		a: { '2026_same.jsonl': a, '2026_z.jsonl': a },
		b: { '2026_same.jsonl': [b, earlier].join('\n') },
	});
	const rows = await report(fixture.path, 'session');
	assert.deepEqual(
		rows.map((row) => [row.period, row.metadata?.projectPath, row.totalCost]),
		[
			['same', 'b', 4],
			['same', 'a', 1],
			['z', 'a', 1],
		],
	);
	assert.deepEqual(rows[0]?.modelsUsed, ['[pi] zulu', '[pi] alpha']);
});

void test('Pi skips subagent-artifacts during detection and loading but keeps run-* children', async () => {
	const copies = (input: number) => ({
		'subagent-artifacts': { 'transcript.jsonl': message(input) },
	});
	const child = {
		'run-abc': { 'run-0': { 'session.jsonl': message(50, '2026-01-03T01:00:00.000Z') } },
	};
	await using fixture = await createFixture({
		sessions: {
			project: { 'root.jsonl': message(100), root: copies(999), ...copies(998), ...child },
		},
		artifactsOnly: { project: copies(777) },
		childOnly: { project: child },
	});
	const path = fixture.getPath('sessions');
	assert.equal(await detectPi(path), true);
	assert.equal(await detectPi(fixture.getPath('artifactsOnly')), false);
	assert.equal(await detectPi(fixture.getPath('childOnly')), true);
	const entries = await loadPiUsageEntries(path);
	assert.deepEqual(
		entries.map((entry) => entry.inputTokens),
		[100, 50],
	);
	const rows = await report(path, 'daily');
	assert.deepEqual(
		rows.map((row) => [row.period, row.inputTokens]),
		[
			['2026-01-02', 100],
			['2026-01-03', 50],
		],
	);
});

void test('Pi recognises the same journal through an aliased store root', async () => {
	await using fixture = await createFixture({
		store: { project: { '2026_one.jsonl': message(50) } },
	});
	const store = fixture.getPath('store');
	const alias = fixture.getPath('alias');
	await symlink(fixture.getPath('store/project'), alias, 'junction');
	for (const [paths, project] of [
		[[store, alias], 'project'],
		[[alias, store], 'unknown'],
	] as const) {
		const rows = await report(paths.join(','), 'session');
		assert.deepEqual(
			rows.map((r) => [r.period, r.metadata?.projectPath, r.inputTokens]),
			[['one', project, 50]],
		);
	}
});

void test('Pi assigns each journal to its first matching root when store roots overlap', async () => {
	await using fixture = await createFixture({
		store: { project: { '2026_one.jsonl': message(50) } },
		other: { project: { '2026_two.jsonl': message(30) } },
	});
	const parent = fixture.getPath('store');
	const child = fixture.getPath('store/project');
	const other = fixture.getPath('other');
	for (const [paths, project] of [
		[[parent, child, other], 'project'],
		[[child, parent, other], 'unknown'],
	] as const) {
		const rows = await report(paths.join(','), 'session');
		assert.deepEqual(
			rows.map((row) => [row.period, row.metadata?.projectPath, row.inputTokens]),
			[
				['one', project, 50],
				['two', 'project', 30],
			],
		);
	}
});

void test('Pi resolves projects and session IDs against each selected store root', async () => {
	const file = (n: number) => ({ ['2026-01-01T00-00-00-000Z_s' + n + '.jsonl']: message(n * 11) });
	await using fixture = await createFixture({
		store: { sessions: file(1), nested: { deeper: file(2) }, ...file(3) },
		sessions: file(4),
	});
	const rows = await report(
		[fixture.getPath('store'), fixture.getPath('sessions')].join(','),
		'session',
	);
	assert.deepEqual(
		rows.map((row) => [row.period, row.metadata?.projectPath, row.inputTokens]),
		[
			['s1', 'sessions', 11],
			['s2', 'nested', 22],
			['s3', 'unknown', 33],
			['s4', 'unknown', 44],
		],
	);
});

function record(carrier: string, usage: object, id?: string, model?: string, timestamp = first) {
	if (carrier === 'assistant' || carrier === 'toolResult' || carrier === 'user') {
		return JSON.stringify({
			type: 'message',
			id,
			timestamp,
			message: { role: carrier, model, usage },
		});
	}
	return JSON.stringify({ type: carrier, id, timestamp, model, usage });
}

void test('Pi keeps distinct journal IDs and usage carriers in the same millisecond', async () => {
	const usage = {
		input: 10,
		output: 2,
		cacheRead: 1,
		cacheWrite: 3,
		totalTokens: 16,
		cost: { total: 0.01 },
	};
	const assistant = (id?: string) => record('assistant', usage, id);
	await using fixture = await session([
		assistant('a1'),
		assistant('a2'),
		assistant('a1'),
		assistant(),
		assistant(),
		record('usage', usage, 'u1'),
		record('model_usage', usage, 'm1'),
		record('toolResult', usage, 't1'),
		record('compaction', usage, 'c1'),
		record('branch_summary', usage, 'b1'),
	]);
	const entries = await loadPiUsageEntries(fixture.path);
	assert.deepEqual(
		entries.map(({ carrier, entryId }) => [carrier, entryId]),
		[
			['assistant', 'a1'],
			['assistant', 'a2'],
			['assistant', undefined],
			['usage', 'u1'],
			['model_usage', 'm1'],
			['toolResult', 't1'],
			['compaction', 'c1'],
			['branch_summary', 'b1'],
		],
	);
});

void test('Pi counts unlabelled usage without inventing a model', async () => {
	const line = (
		second: number,
		carrier: string,
		input: number,
		total: number,
		model?: string,
		output = 1,
	) =>
		record(
			carrier,
			{ input, output, cost: { total } },
			undefined,
			model,
			new Date(Date.parse(first) + second * 1000).toISOString(),
		);
	await using fixture = await session([
		line(0, 'assistant', 10, 0.5, 'gpt-5'),
		line(1, 'usage', 2, 0.2, 'side-model'),
		line(2, 'model_usage', 20, 0.25, 'judge-model', 2),
		line(3, 'toolResult', 3, 0.3),
		line(4, 'compaction', 4, 0.4),
		line(5, 'branch_summary', 5, 0.5),
		line(6, 'user', 99, 9, 'ignored', 99),
		line(7, 'custom', 99, 9, 'ignored', 99),
	]);
	const rows = await report(fixture.path, 'daily', 'display');
	assert.equal(rows.length, 1);
	const row = rows[0]!;
	assert.deepEqual([row.inputTokens, row.outputTokens, row.totalTokens], [44, 7, 51]);
	const models = ['[pi] gpt-5', '[pi] side-model', '[pi] judge-model'];
	assert.deepEqual(row.modelsUsed, models);
	assert.deepEqual(row.modelBreakdowns?.map((item) => item.modelName).sort(), models.toSorted());
	assert.ok(Math.abs(row.totalCost - 2.15) < 1e-12);
});

void test('Pi retains positive stored charges with zero tokens only for auto and display', async () => {
	const zero = (id: string, total: number) =>
		record(
			'usage',
			{ input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0, cost: { total } },
			id,
			'side-model',
		);
	await using fixture = await session([zero('w1', 0.25), zero('w2', 0)]);
	for (const mode of ['display', 'auto'] as const) {
		const rows = await report(fixture.path, 'daily', mode);
		assert.deepEqual(
			rows.map((row) => [row.totalTokens, row.totalCost]),
			[[0, 0.25]],
		);
	}
	assert.deepEqual(await report(fixture.path, 'daily', 'calculate'), []);
});

void test('Pi compares session activity chronologically across offsets', async () => {
	const log = (input: number, time: string) =>
		record('usage', { input, output: 1 }, 'u' + input, 'gpt-5', time);
	await using fixture = await session([
		log(1, '2026-01-01T11:00:00+02:00'),
		log(2, '2026-01-01T10:00:00.500Z'),
		log(3, '2026-01-01T10:00:00Z'),
	]);
	const rows = await report(fixture.path, 'session');
	assert.equal(rows.length, 1);
	assert.equal(rows[0]?.period, 'session-id');
	assert.deepEqual(rows[0]?.metadata, {
		firstActivity: '2026-01-01T09:00:00.000Z',
		lastActivity: '2026-01-01T10:00:00.500Z',
		projectPath: 'project',
	});
});

void test('Pi matches a copy without an ID only to an ID absent from its own file', async () => {
	const usage = { input: 50, output: 5, totalTokens: 55, cost: { total: 0.01 } };
	const old = record('assistant', usage, undefined, 'gpt-5');
	const current = record('assistant', usage, 'e1', 'gpt-5');
	await using fixture = await createFixture({
		'project-a': {
			'2026-01-02T09-00-00-000Z_migrated.jsonl': old,
			'2026-01-02T12-00-00-000Z_migrated.jsonl': current,
		},
		'project-b': {
			'2026-01-02T09-00-00-000Z_partial.jsonl': [current, old].join('\n'),
			'2026-01-02T12-00-00-000Z_partial.jsonl': current,
		},
	});
	const entries = await loadPiUsageEntries(fixture.path);
	assert.deepEqual(
		entries.map(({ sessionId, entryId }) => [sessionId, entryId]),
		[
			['migrated', 'e1'],
			['partial', 'e1'],
			['partial', undefined],
		],
	);
});

void test('Pi breaks equal session and cost ties by project, independent of first activity', async () => {
	await using fixture = await createFixture({
		a: { '2026_same.jsonl': message(1) },
		b: { '2026_same.jsonl': message(1, '2026-01-01T07:00:00Z') },
	});
	const rows = await report(fixture.path, 'session');
	assert.deepEqual(
		rows.map((row) => row.metadata?.projectPath),
		['a', 'b'],
	);
});

void test('Pi compares copies by effective output and billed cost, retaining the first breakdown', async () => {
	const usage = { input: 10, totalTokens: 15, cost: { total: 0.5 } };
	await using fixture = await session([
		record('assistant', usage, undefined, 'gpt-5'),
		record('assistant', { ...usage, output: 5 }, undefined, 'gpt-5'),
	]);
	for (const mode of ['auto', 'display'] as const) {
		const [row] = await report(fixture.path, 'daily', mode);
		assert.deepEqual(
			[row?.inputTokens, row?.outputTokens, row?.totalTokens, row?.totalCost],
			[10, 0, 15, 0.5],
		);
	}
	const [recalculated] = await report(fixture.path, 'daily', 'calculate');
	assert.equal(recalculated?.totalTokens, 30);
});

void test('Pi does not require a rate for total-only records or count unpriced copies twice', async () => {
	const usage = { totalTokens: 15 };
	await using fixture = await session([
		record('usage', usage, undefined, 'unknown-model-x'),
		record('usage', { ...usage, cost: { total: 0 } }, undefined, 'unknown-model-x'),
	]);
	for (const mode of ['auto', 'calculate'] as const) {
		const [row] = await report(fixture.path, 'daily', mode);
		assert.equal(row?.totalTokens, 15);
		assert.equal(row?.totalCost, 0);
		assert.notEqual(row?.modelBreakdowns?.[0]?.missingPricing, true);
	}
});

void test('Pi matches serial and worker JSONL results', async () => {
	const sessions: Record<string, Record<string, string>> = {};
	for (let i = 0; i < 65; i++) {
		const project = 'project-' + (i % 3);
		const usage = { input: i + 1, output: 1, cost: { total: 0.01 } };
		const time = new Date(Date.parse(first) + (i % 60) * 1000).toISOString();
		const files = (sessions[project] ??= {});
		files['2026-01-01T00-00-00-000Z_session-' + i + '.jsonl'] = record(
			'usage',
			usage,
			'u' + i,
			'gpt-5',
			time,
		);
	}
	await using fixture = await createFixture({ sessions });
	const previousWorkers = process.env.CCUSAGE_JSONL_WORKER_THREADS;
	try {
		process.env.CCUSAGE_JSONL_WORKER_THREADS = '0';
		const serial = await loadPiUsageEntries(fixture.getPath('sessions'));
		process.env.CCUSAGE_JSONL_WORKER_THREADS = '2';
		const worker = await loadPiUsageEntries(fixture.getPath('sessions'));
		assert.deepEqual(worker, serial);
		assert.equal(worker.length, 65);
	} finally {
		if (previousWorkers == null) {
			delete process.env.CCUSAGE_JSONL_WORKER_THREADS;
		} else {
			process.env.CCUSAGE_JSONL_WORKER_THREADS = previousWorkers;
		}
	}
});

void test('Pi workers drop only a verified replay prefix across result batches', async () => {
	const files: Record<string, string> = {};
	for (let i = 0; i < 70; i++) {
		const header = {
			type: 'session',
			id: 'h' + i,
			timestamp: first,
			parentSession: i === 0 ? undefined : 'h' + (i - 1),
		};
		const rows = Array.from({ length: 12 }, (_, j) => message(j + 1, first, 'm' + j));
		rows.push(message(20 + i, first, 'own'));
		files['2026_f' + i + '.jsonl'] = [JSON.stringify(header), ...rows].join('\n');
	}
	await using fixture = await createFixture({ store: { project: files } });
	const store = fixture.getPath('store');
	const previous = process.env.CCUSAGE_JSONL_WORKER_THREADS;
	try {
		process.env.CCUSAGE_JSONL_WORKER_THREADS = '0';
		const serial = await loadPiUsageEntries(store);
		assert.equal(serial.length, 12 + 70);
		process.env.CCUSAGE_JSONL_WORKER_THREADS = '2';
		assert.deepEqual(await loadPiUsageEntries(store), serial);
	} finally {
		if (previous == null) delete process.env.CCUSAGE_JSONL_WORKER_THREADS;
		else process.env.CCUSAGE_JSONL_WORKER_THREADS = previous;
	}
});
