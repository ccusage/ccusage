import assert from 'node:assert/strict';
import { renameSync } from 'node:fs';
import { test } from 'node:test';
import { createFixture } from 'fs-fixture';
import { withSqliteDatabase } from '../../src/internal/sqlite.ts';
import { loadOpenCodeRows } from '../../src/adapter/opencode/index.ts';
import { loadOpenCodeMessages } from '../../src/adapter/opencode/loader.ts';
async function withOpenCodeDir<T>(dir: string, run: () => Promise<T>): Promise<T> {
	const previous = process.env.OPENCODE_DATA_DIR;
	const workers = process.env.CCUSAGE_JSONL_WORKER_THREADS;
	process.env.OPENCODE_DATA_DIR = dir;
	try {
		return await run();
	} finally {
		if (workers == null) delete process.env.CCUSAGE_JSONL_WORKER_THREADS;
		else process.env.CCUSAGE_JSONL_WORKER_THREADS = workers;
		if (previous == null) {
			delete process.env.OPENCODE_DATA_DIR;
		} else {
			process.env.OPENCODE_DATA_DIR = previous;
		}
	}
}

function createV2Message(input: {
	created: number;
	model: string;
	provider: string;
	tokens: {
		input: number;
		output: number;
		reasoning?: number;
		read?: number;
		write?: number;
		total?: number;
	};
	cost: number;
	status?: string;
}): string {
	return JSON.stringify({
		role: 'assistant',
		model: { id: input.model, providerID: input.provider },
		time: { created: input.created },
		tokens: {
			input: input.tokens.input,
			output: input.tokens.output,
			reasoning: input.tokens.reasoning ?? 0,
			cache: { read: input.tokens.read ?? 0, write: input.tokens.write ?? 0 },
			total: input.tokens.total ?? 0,
		},
		cost: input.cost,
		status: input.status,
	});
}

void test('OpenCode SQLite loader preserves v2 models, forks, compactions, aggregates, and dates', async () => {
	const day1 = Date.UTC(2026, 4, 1, 15, 30);
	const day2 = Date.UTC(2026, 4, 2, 16, 0);
	await using fixture = await createFixture({});
	const dbPath = fixture.getPath('opencode.db');
	withSqliteDatabase(dbPath, { readOnly: false }, (db) => {
		db.exec(
			'CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT);' +
				'CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL, seq INTEGER NOT NULL DEFAULT 0, time_created INTEGER NOT NULL, data TEXT NOT NULL);' +
				'CREATE TABLE session_v2 (id TEXT PRIMARY KEY, time_created INTEGER, cost REAL, tokens_input INTEGER, tokens_output INTEGER, tokens_cache_read INTEGER, tokens_cache_write INTEGER, tokens_reasoning INTEGER, model TEXT, fork_session_id TEXT, fork_boundary TEXT);' +
				'CREATE TABLE session (id TEXT PRIMARY KEY, time_created INTEGER, cost REAL, tokens_input INTEGER, tokens_output INTEGER, tokens_cache_read INTEGER, tokens_cache_write INTEGER, tokens_reasoning INTEGER, model TEXT);',
		);
		const insertMessage = db.prepare(
			'INSERT INTO session_message (id, session_id, type, seq, time_created, data) VALUES (?, ?, ?, ?, ?, ?)',
		);
		insertMessage.run(
			'p1',
			'parent',
			'assistant',
			1,
			day1,
			createV2Message({
				created: day1,
				model: 'claude-sonnet-4-5',
				provider: 'anthropic',
				tokens: { input: 100, output: 50, reasoning: 5, read: 20, write: 10, total: 200 },
				cost: 0.0123,
			}),
		);
		insertMessage.run(
			'p2',
			'parent',
			'assistant',
			2,
			day1 + 1000,
			createV2Message({
				created: day1 + 1000,
				model: 'gpt-5.2',
				provider: 'openai',
				tokens: { input: 10, output: 20, total: 30 },
				cost: 0.02,
			}),
		);
		insertMessage.run(
			'copied',
			'child',
			'assistant',
			1,
			day1,
			createV2Message({
				created: day1,
				model: 'claude-sonnet-4-5',
				provider: 'anthropic',
				tokens: { input: 1000, output: 1000, total: 2000 },
				cost: 5,
			}),
		);
		insertMessage.run(
			'own',
			'child',
			'assistant',
			2,
			day2,
			createV2Message({
				created: day2,
				model: 'gpt-5.2',
				provider: 'openai',
				tokens: { input: 10, output: 5, reasoning: 1, read: 1, write: 2, total: 20 },
				cost: 0.004,
			}),
		);
		insertMessage.run(
			'comp',
			'child',
			'compaction',
			3,
			day2 + 1000,
			createV2Message({
				created: day2 + 1000,
				model: 'gpt-5.2',
				provider: 'openai',
				tokens: { input: 2, output: 3, total: 5 },
				cost: 0.001,
				status: 'completed',
			}),
		);
		insertMessage.run(
			'comp-running',
			'child',
			'compaction',
			4,
			day2 + 2000,
			createV2Message({
				created: day2 + 2000,
				model: 'gpt-5.2',
				provider: 'openai',
				tokens: { input: 2, output: 3, total: 5 },
				cost: 0.9,
				status: 'running',
			}),
		);
		insertMessage.run('bad-json', 'bad', 'assistant', 1, day1, '{"tokens":{"input":5},"x":"\\x"}');
		db.prepare(
			'INSERT INTO session_v2 (id, time_created, cost, tokens_input, tokens_output, tokens_cache_read, tokens_cache_write, tokens_reasoning, model, fork_session_id, fork_boundary) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)',
		).run(
			'child',
			day2,
			0.005,
			12,
			8,
			1,
			2,
			1,
			null,
			'parent',
			JSON.stringify({ type: 'through', messageID: 'p1' }),
		);
		db.prepare(
			'INSERT INTO session_v2 (id, time_created, cost, tokens_input, tokens_output, tokens_cache_read, tokens_cache_write, tokens_reasoning, model) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)',
		).run(
			'agg',
			day2,
			0.5,
			1000,
			200,
			30,
			40,
			50,
			JSON.stringify({ id: 'claude-sonnet-4.5', providerID: 'anthropic' }),
		);
		db.prepare(
			'INSERT INTO session (id, time_created, cost, tokens_input, tokens_output, tokens_cache_read, tokens_cache_write, tokens_reasoning, model) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)',
		).run(
			'legacy-agg',
			day2,
			0.25,
			10,
			20,
			3,
			4,
			5,
			JSON.stringify({ id: 'gpt-5.2', providerID: 'openai' }),
		);
	});
	await withOpenCodeDir(fixture.path, async () => {
		const utcDaily = await loadOpenCodeRows('daily', { offline: true, timezone: 'UTC' }, {});
		assert.deepEqual(
			utcDaily.map((row) => ({
				period: row.period,
				inputTokens: row.inputTokens,
				outputTokens: row.outputTokens,
				cacheCreationTokens: row.cacheCreationTokens,
				cacheReadTokens: row.cacheReadTokens,
				totalTokens: row.totalTokens,
				modelsUsed: row.modelsUsed,
			})),
			[
				{
					period: '2026-05-01',
					inputTokens: 110,
					outputTokens: 70,
					cacheCreationTokens: 10,
					cacheReadTokens: 20,
					totalTokens: 230,
					modelsUsed: ['claude-sonnet-4-5', 'gpt-5.2'],
				},
				{
					period: '2026-05-02',
					inputTokens: 12,
					outputTokens: 8,
					cacheCreationTokens: 2,
					cacheReadTokens: 1,
					totalTokens: 25,
					modelsUsed: ['gpt-5.2'],
				},
			],
		);
		assert.ok(Math.abs(utcDaily[0]!.totalCost - 0.0323) < 1e-12);
		assert.ok(Math.abs(utcDaily[1]!.totalCost - 0.005) < 1e-12);
		const tokyoDaily = await loadOpenCodeRows(
			'daily',
			{ offline: true, timezone: 'Asia/Tokyo' },
			{},
		);
		assert.deepEqual(
			tokyoDaily.map((row) => [row.period, row.totalTokens]),
			[
				['2026-05-02', 230],
				['2026-05-03', 25],
			],
		);
		const windowDaily = await loadOpenCodeRows(
			'daily',
			{ offline: true, timezone: 'UTC', since: '20260502', until: '2026-05-02' },
			{},
		);
		assert.deepEqual(
			windowDaily.map((row) => [row.period, row.totalTokens]),
			[['2026-05-02', 25]],
		);
		const sessionRows = await loadOpenCodeRows('session', { offline: true, timezone: 'UTC' }, {});
		assert.equal(
			sessionRows.find((row) => row.period === 'child')?.metadata?.lastActivity,
			new Date(day2 + 1000).toISOString(),
		);
		assert.deepEqual(
			sessionRows.map((row) => [row.period, row.totalTokens, row.modelsUsed]),
			[
				['agg', 1320, ['claude-sonnet-4.5']],
				['legacy-agg', 42, ['gpt-5.2']],
				['parent', 230, ['claude-sonnet-4-5', 'gpt-5.2']],
				['child', 25, ['gpt-5.2']],
			],
		);
	});
});

void test('OpenCode legacy SQLite rows win over duplicate message files', async () => {
	const created = Date.UTC(2026, 4, 1, 1, 2, 3);
	await using fixture = await createFixture({
		storage: {
			message: {
				ses: {
					'dup.json': JSON.stringify({
						id: 'dup',
						sessionID: 'file-duplicate',
						providerID: 'openai',
						modelID: 'gpt-5',
						time: { created },
						tokens: { input: 999 },
					}),
					'other.json': JSON.stringify({
						id: 'other',
						sessionID: 'file-session',
						providerID: 'openai',
						modelID: 'gpt-5',
						time: { created },
						tokens: { input: 20, output: 5 },
						cost: 0.02,
					}),
				},
			},
		},
	});
	withSqliteDatabase(fixture.getPath('opencode.db'), { readOnly: false }, (db) => {
		db.exec('CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, data TEXT)');
		db.prepare('INSERT INTO message (id, session_id, data) VALUES (?, ?, ?)').run(
			'dup',
			'legacy-session',
			JSON.stringify({
				providerID: 'openai',
				modelID: 'gpt-5',
				time: { created },
				tokens: { input: 10 },
				cost: 0.01,
			}),
		);
	});
	await withOpenCodeDir(fixture.path, async () => {
		const entries = await loadOpenCodeMessages({ reportKind: 'daily' });
		assert.deepEqual(
			[...entries]
				.sort((left, right) => left.sessionID.localeCompare(right.sessionID))
				.map((entry) => [entry.sessionID, entry.usage.inputTokens, entry.costUSD]),
			[
				['file-session', 20, 0.02],
				['legacy-session', 10, 0.01],
			],
		);
	});
});

void test('OpenCode validates skipped content and keeps row order across sparse ranges', async () => {
	await using fixture = await createFixture({});
	const text =
		'{"id":" msg-1 ","sessionID":" session-a ","providerID":"top",' +
		'"modelID":"top-model","model":{"id":"","modelID":"model-2","providerID":"provider-é"},' +
		'"time":{"created":1200,"completed":1300},' +
		'"tokens":{"input":1,"input":2,"output":3,"reasoning":4,"cache":{"read":5,"write":6},"total":20},' +
		'"cost":0.5,"status":" completed ","content":[{"type":"text","text":"' +
		' quoted \\"text\\" and escaped unicode \\u00e9 '.repeat(120) +
		'"}]}';
	withSqliteDatabase(fixture.getPath('opencode.db'), {}, (db) => {
		db.exec('CREATE TABLE session_message (id TEXT, session_id TEXT, type TEXT, data TEXT)');
		const insert = db.prepare(
			'INSERT INTO session_message(rowid,id,session_id,type,data) VALUES(?,?,?,?,?)',
		);
		for (const index of [-30, -17, 0, 15, 46]) {
			insert.run(index, String(index), String(index), 'assistant', text);
		}
		insert.run(37, 'broken', 'invalid', 'assistant', text.slice(0, -4) + '\\x"}]}');
		insert.run(38, 'broken-2', 'invalid', 'assistant', text.replace('"input":1,', '"input":1,,'));
		insert.run(39, 'dup', 'invalid', 'assistant', text + '\n{}');
		insert.run(40, 'blob', 'invalid', 'assistant', Buffer.from(text));
	});
	await withOpenCodeDir(fixture.path, async () => {
		for (const threads of [0, 3]) {
			process.env.CCUSAGE_JSONL_WORKER_THREADS = String(threads);
			const entries = await loadOpenCodeMessages();
			assert.deepEqual(
				entries.map((entry) => entry.sessionID),
				['-30', '-17', '0', '15', '46'],
			);
			for (const entry of entries) {
				assert.equal(entry.providerID, 'provider-é');
				assert.equal(entry.model, 'model-2');
				assert.equal(entry.usage.inputTokens, 2);
				assert.equal(entry.costUSD, 0.5);
			}
		}
	});
});

void test('OpenCode discards parallel reads when a writer commits during the scan', async () => {
	await using fixture = await createFixture({});
	const dbPath = fixture.getPath('opencode.db');
	const message = JSON.stringify({
		time: { created: 1000 },
		modelID: 'gpt-5',
		providerID: 'openai',
		tokens: { input: 7 },
	});
	withSqliteDatabase(dbPath, {}, (db) => {
		db.exec('PRAGMA journal_mode = WAL');
		db.exec('CREATE TABLE session_message (id TEXT, session_id TEXT, type TEXT, data TEXT)');
		const insert = db.prepare("INSERT INTO session_message VALUES (?,?,'assistant',?)");
		insert.run('1', 'a', message);
		insert.run('2', 'b', message);
	});
	await withOpenCodeDir(fixture.path, async () => {
		process.env.CCUSAGE_JSONL_WORKER_THREADS = '2';
		const pending = loadOpenCodeMessages();
		withSqliteDatabase(dbPath, {}, (db) => {
			// The initial partitions end at rowid 2. Only a fresh serial read can include rowid 3.
			db.prepare("INSERT INTO session_message VALUES ('3','c','assistant',?)").run(message);
		});
		assert.deepEqual(
			(await pending).map((entry) => entry.sessionID),
			['a', 'b', 'c'],
		);
	});
});

void test('OpenCode keeps rowid order with a covering index and equal timestamps', async () => {
	await using fixture = await createFixture({});
	const message = JSON.stringify({
		time: { created: 1000 },
		modelID: 'gpt-5',
		providerID: 'openai',
		tokens: { input: 7 },
	});
	withSqliteDatabase(fixture.getPath('opencode.db'), {}, (db) => {
		db.exec('CREATE TABLE session_message (id TEXT, session_id TEXT, type TEXT, data TEXT)');
		db.exec('CREATE INDEX by_type ON session_message(type, session_id DESC, id, data)');
		const insert = db.prepare("INSERT INTO session_message VALUES (?,?,'assistant',?)");
		for (const name of ['a', 'c', 'b', 'd']) insert.run(name, name, message);
	});
	await withOpenCodeDir(fixture.path, async () => {
		for (const threads of [0, 3]) {
			process.env.CCUSAGE_JSONL_WORKER_THREADS = String(threads);
			const entries = await loadOpenCodeMessages();
			assert.deepEqual(
				entries.map((entry) => entry.sessionID),
				['a', 'c', 'b', 'd'],
			);
		}
	});
});

void test('OpenCode never combines the original database with a replacement', async () => {
	await using fixture = await createFixture({});
	const original = fixture.getPath('opencode.db');
	const replacement = fixture.getPath('replaced.db');
	for (const [dbPath, input] of [
		[original, 7],
		[replacement, 42],
	] as const) {
		const data = JSON.stringify({
			time: { created: 1000 },
			modelID: 'gpt-5',
			providerID: 'openai',
			tokens: { input },
		});
		withSqliteDatabase(dbPath, {}, (db) => {
			db.exec('CREATE TABLE message (id TEXT, session_id TEXT, data TEXT)');
			db.prepare("INSERT INTO message VALUES ('old','legacy',?)").run(data);
			db.exec('CREATE TABLE session_message (id TEXT, session_id TEXT, type TEXT, data TEXT)');
			const insert = db.prepare("INSERT INTO session_message VALUES (?,?,'assistant',?)");
			for (const name of ['a', 'b', 'c', 'd']) insert.run(name, name, data);
		});
	}
	await withOpenCodeDir(fixture.path, async () => {
		process.env.CCUSAGE_JSONL_WORKER_THREADS = '3';
		const pending = loadOpenCodeMessages();
		renameSync(replacement, original);
		const entries = await pending;
		assert.equal(entries.length, 5);
		assert.equal(new Set(entries.map((entry) => entry.usage.inputTokens)).size, 1);
	});
});

void test('a broken SQLite table leaves healthy tables and message files available', async () => {
	const data = JSON.stringify({
		time: { created: 1000 },
		modelID: 'gpt-5',
		providerID: 'openai',
		tokens: { input: 7 },
	});
	await using fixture = await createFixture({
		storage: {
			message: {
				'file.json': JSON.stringify({ ...JSON.parse(data), id: 'file', sessionID: 'file' }),
			},
		},
	});
	withSqliteDatabase(fixture.getPath('opencode.db'), {}, (db) => {
		db.exec('CREATE TABLE message (id TEXT, session_id TEXT, data TEXT)');
		db.prepare("INSERT INTO message VALUES ('healthy','legacy',?)").run(data);
		db.exec(`CREATE VIEW session_message AS SELECT 'id' AS id, 's' AS session_id,
			'assistant' AS type, json_extract('malformed', '$.data') AS data`);
	});
	await withOpenCodeDir(fixture.path, async () => {
		const entries = await loadOpenCodeMessages();
		assert.deepEqual(
			entries.map((entry) => entry.sessionID),
			['legacy', 'file'],
		);
	});
});
