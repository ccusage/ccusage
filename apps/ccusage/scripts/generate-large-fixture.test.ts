import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdir, mkdtemp, readdir, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { describe, it } from 'node:test';
import { zstdDecompressSync } from 'node:zlib';

const generator = path.join(import.meta.dirname, 'generate-large-fixture.ts');

type Row = Record<string, unknown>;

function isRow(value: unknown): value is Row {
	return typeof value === 'object' && value !== null;
}

function sessionMeta(row: Row | undefined): { id: unknown; forkedFromId?: unknown } {
	assert.ok(row?.type === 'session_meta' && isRow(row.payload));
	return { id: row.payload.id, forkedFromId: row.payload.forked_from_id };
}

async function readJsonlFiles(root: string): Promise<{ path: string; rows: Row[] }[]> {
	const names = (await readdir(root, { recursive: true })).filter((name) =>
		/\.jsonl(?:\.zst)?$/u.test(name),
	);
	return Promise.all(
		names.map(async (name) => {
			const file = path.join(root, name);
			const data = await readFile(file);
			const text = (name.endsWith('.zst') ? zstdDecompressSync(data) : data).toString('utf8');
			return {
				path: file,
				rows: text
					.trimEnd()
					.split('\n')
					.map((line): Row => JSON.parse(line)),
			};
		}),
	);
}

async function fileDigests(root: string): Promise<Map<string, string>> {
	const names = (await readdir(root, { recursive: true })).sort();
	const digests = new Map<string, string>();
	for (const name of names) {
		const file = path.join(root, name);
		if (!(await stat(file)).isFile()) {
			continue;
		}
		digests.set(
			name,
			createHash('sha256')
				.update(await readFile(file))
				.digest('hex'),
		);
	}
	return digests;
}

function generatedTokens(stdout: string): number {
	const matches = [...stdout.matchAll(/^Tokens: (\d+)$/gmu)];
	assert.ok(matches.length > 0, stdout);
	return matches.reduce((total, match) => total + Number(match[1]), 0);
}

void describe('generate-large-fixture', () => {
	void it('matches the dominant Claude usage order and body statistics while exercising fallback shapes', async (t) => {
		const root = await mkdtemp(path.join(tmpdir(), 'ccusage-fixture-test-'));
		t.after(async () => rm(root, { recursive: true, force: true }));

		const result = spawnSync(
			process.execPath,
			[generator, '--output-dir', root, '--size-mib', '16'],
			{ encoding: 'utf8' },
		);
		assert.equal(result.status, 0, result.stderr);

		const modernOrder = [
			'parentUuid',
			'isSidechain',
			'message',
			'requestId',
			'type',
			'uuid',
			'timestamp',
			'userType',
			'entrypoint',
			'cwd',
			'sessionId',
			'version',
			'gitBranch',
		];
		const files = await readdir(root, { recursive: true });
		let directUsage = 0;
		let modernUsage = 0;
		let metadataFirstUsage = 0;
		let wrappedUsage = 0;
		let userRows = 0;
		let lineBytes = 0;
		let quotes = 0;
		let bodyBytes = 0;
		let escapes = 0;
		let nonAsciiBytes = 0;
		for (const file of files.filter((name) => name.endsWith('.jsonl'))) {
			const lines = (await readFile(path.join(root, file), 'utf8')).trimEnd().split('\n');
			for (const line of lines) {
				const row = JSON.parse(line) as {
					type: string;
					message?: { usage?: unknown; content?: unknown };
					data?: { message?: { message?: { usage?: unknown } } };
				};
				userRows += Number(row.type === 'user');
				wrappedUsage += Number(row.data?.message?.message?.usage !== undefined);
				if (row.message?.usage === undefined) {
					continue;
				}
				directUsage += 1;
				const keys = Object.keys(row).filter((key) => modernOrder.includes(key));
				modernUsage += Number(keys.join() === modernOrder.join());
				const messageIndex = keys.indexOf('message');
				metadataFirstUsage += Number(
					['type', 'timestamp', 'sessionId', 'version'].every(
						(key) => keys.indexOf(key) < messageIndex,
					),
				);
				lineBytes += Buffer.byteLength(line);
				quotes += line.match(/"/gu)?.length ?? 0;
				const body = JSON.stringify(row.message.content);
				bodyBytes += Buffer.byteLength(body);
				escapes += body.match(/\\./gu)?.length ?? 0;
				nonAsciiBytes += Buffer.byteLength(body.replace(/\p{ASCII}/gu, ''));
			}
		}

		const modernShare = modernUsage / (directUsage + wrappedUsage);
		assert.ok(modernShare >= 0.97 && modernShare <= 0.995, `Modern usage share: ${modernShare}`);
		assert.ok(metadataFirstUsage > 0);
		assert.equal(modernUsage + metadataFirstUsage, directUsage);
		assert.ok(wrappedUsage > 0);
		assert.ok(userRows > 0);
		const meanLineBytes = lineBytes / directUsage;
		assert.ok(meanLineBytes >= 2800 && meanLineBytes <= 3200, `Mean line bytes: ${meanLineBytes}`);
		const meanQuotes = quotes / directUsage;
		assert.ok(meanQuotes >= 177 && meanQuotes <= 206, `Mean quotes: ${meanQuotes}`);
		const escapesPerKiB = (escapes * 1024) / bodyBytes;
		assert.ok(escapesPerKiB >= 6 && escapesPerKiB <= 10, `Escapes per KiB: ${escapesPerKiB}`);
		const nonAsciiShare = nonAsciiBytes / bodyBytes;
		assert.ok(nonAsciiShare >= 0.02 && nonAsciiShare <= 0.04, `Non-ASCII share: ${nonAsciiShare}`);
	});

	void it('dates each file by its last record and forks some Codex rollouts', async (t) => {
		const root = await mkdtemp(path.join(tmpdir(), 'ccusage-fixture-test-'));
		t.after(async () => rm(root, { recursive: true, force: true }));
		const claudeDir = path.join(root, 'claude');
		const codexDir = path.join(root, 'codex');

		const result = spawnSync(
			process.execPath,
			[
				generator,
				'--output-dir',
				claudeDir,
				'--codex-output-dir',
				codexDir,
				'--size-mib',
				'8',
				'--codex-size-mib',
				'32',
			],
			{ encoding: 'utf8' },
		);
		assert.equal(result.status, 0, result.stderr);

		let datedFiles = 0;
		for (const file of await readJsonlFiles(claudeDir)) {
			const times = file.rows.flatMap((row) =>
				typeof row.timestamp === 'string' ? [Date.parse(row.timestamp)] : [],
			);
			if (times.length === 0) {
				continue;
			}
			datedFiles += 1;
			assert.equal((await stat(file.path)).mtimeMs, Math.max(...times), file.path);
		}
		assert.ok(datedFiles > 0);

		const rollouts = (await readJsonlFiles(codexDir)).map((file) => ({
			...file,
			meta: sessionMeta(file.rows[0]),
		}));
		const ids = new Set(rollouts.map((rollout) => rollout.meta.id));
		const forks = rollouts.filter((rollout) => rollout.meta.forkedFromId !== undefined);
		assert.ok(forks.length > 0);
		for (const fork of forks) {
			assert.ok(
				ids.has(fork.meta.forkedFromId ?? ''),
				`parent ${String(fork.meta.forkedFromId)} is generated`,
			);
		}
		assert.ok(
			forks.some((fork) =>
				fork.rows.some(
					(row) =>
						row.type === 'token_usage_record' &&
						isRow(row.payload) &&
						row.payload.thread_id === fork.meta.forkedFromId,
				),
			),
			'a user fork carries usage records copied from its parent',
		);
	});

	void it('ends some parent transcripts with an undated tail beside several subagent transcripts', async (t) => {
		const root = await mkdtemp(path.join(tmpdir(), 'ccusage-fixture-test-'));
		t.after(async () => rm(root, { recursive: true, force: true }));

		const result = spawnSync(
			process.execPath,
			[generator, '--output-dir', root, '--claude-shape', 'many-small-files', '--size-mib', '8'],
			{ encoding: 'utf8' },
		);
		assert.equal(result.status, 0, result.stderr);

		const files = await readJsonlFiles(root);
		const subagents = new Map<string, number>();
		for (const file of files) {
			const parts = path.relative(root, file.path).split(path.sep);
			if (parts.at(-2) === 'subagents') {
				const session = parts.slice(0, -2).join(path.sep);
				subagents.set(session, (subagents.get(session) ?? 0) + 1);
			}
		}
		const undatedTails = files.filter((file) => {
			const tail = file.rows.slice(-1);
			return (
				tail.every((row) => row.timestamp === undefined) &&
				Buffer.byteLength(JSON.stringify(tail)) > 16 * 1024 &&
				(subagents.get(path.relative(root, file.path).replace(/\.jsonl$/u, '')) ?? 0) >= 3
			);
		});
		assert.ok(undatedTails.length > 0, 'a parent with several subagents ends in an undated tail');
	});

	void it('writes requestless proxy transcripts whose lines chain through parentUuid', async (t) => {
		const root = await mkdtemp(path.join(tmpdir(), 'ccusage-fixture-test-'));
		t.after(async () => rm(root, { recursive: true, force: true }));

		const result = spawnSync(
			process.execPath,
			[generator, '--output-dir', root, '--claude-shape', 'requestless-proxy', '--size-mib', '8'],
			{ encoding: 'utf8' },
		);
		assert.equal(result.status, 0, result.stderr);

		let assistantRows = 0;
		for (const file of await readJsonlFiles(root)) {
			let previousUuid: unknown = null;
			for (const row of file.rows) {
				if (row.uuid === undefined) {
					continue;
				}
				assert.equal(row.parentUuid, previousUuid);
				previousUuid = row.uuid;
				if (row.type === 'assistant') {
					assistantRows += 1;
					assert.equal(row.requestId, undefined);
				}
			}
		}
		assert.ok(assistantRows > 0);
	});

	void it('spreads the many-small-files shape over many project directories', async (t) => {
		const root = await mkdtemp(path.join(tmpdir(), 'ccusage-fixture-test-'));
		t.after(async () => rm(root, { recursive: true, force: true }));

		const result = spawnSync(
			process.execPath,
			[generator, '--output-dir', root, '--claude-shape', 'many-small-files', '--size-mib', '8'],
			{ encoding: 'utf8' },
		);
		assert.equal(result.status, 0, result.stderr);

		const files = await readJsonlFiles(root);
		const projects = new Set(
			files.map((file) => path.relative(root, file.path).split(path.sep)[1]),
		);
		assert.ok(files.length >= 500, `Files: ${files.length}`);
		assert.ok(projects.size >= 400, `Projects: ${projects.size}`);
	});

	void it('writes an OpenCode WAL database whose v2 payloads put long content before the tokens', async (t) => {
		const root = await mkdtemp(path.join(tmpdir(), 'ccusage-fixture-test-'));
		t.after(async () => rm(root, { recursive: true, force: true }));
		const opencodeDir = path.join(root, 'opencode');

		const result = spawnSync(
			process.execPath,
			[
				generator,
				'--output-dir',
				path.join(root, 'claude'),
				'--size-mib',
				'1',
				'--opencode-output-dir',
				opencodeDir,
				'--opencode-size-mib',
				'8',
			],
			{ encoding: 'utf8' },
		);
		assert.equal(result.status, 0, result.stderr);

		const dbPath = path.join(opencodeDir, 'opencode.db');
		const db = new DatabaseSync(dbPath, { readOnly: true });
		t.after(() => db.close());
		assert.equal(db.prepare('PRAGMA journal_mode').get()?.journal_mode, 'wal');
		assert.ok(
			db
				.prepare("SELECT 1 FROM sqlite_master WHERE name = 'session_message_time_created_idx'")
				.get(),
		);
		const rows = db
			.prepare('SELECT type, time_created, data FROM session_message ORDER BY rowid')
			.all();
		const assistants = rows.filter((row) => row.type === 'assistant');
		assert.ok(rows.some((row) => row.type === 'user'));
		assert.ok(assistants.length >= 200, `Assistant rows: ${assistants.length}`);

		let largest = 0;
		for (const row of assistants) {
			assert.equal(typeof row.data, 'string');
			const data = String(row.data);
			largest = Math.max(largest, data.length);
			const payload: unknown = JSON.parse(data);
			assert.ok(isRow(payload) && isRow(payload.time));
			assert.equal(payload.time.created, row.time_created);
			const keys = Object.keys(payload);
			assert.ok(keys.indexOf('content') < keys.indexOf('tokens'), keys.join(','));
			assert.ok(data.indexOf('"tokens"') > data.length / 2, 'tokens sit after the content');
		}
		assert.ok(largest > 32_000 && largest <= 49_152, `Largest payload: ${largest}`);
		const { size } = await stat(dbPath);
		assert.ok(size > 7 * 1024 * 1024 && size < 10 * 1024 * 1024, `Database size: ${size}`);
	});

	void it('holds the 60,000 messages fixed as OpenCode fork counts and indexes change', async (t) => {
		const root = await mkdtemp(path.join(tmpdir(), 'ccusage-forks-'));
		t.after(async () => rm(root, { recursive: true, force: true }));
		const forks = path.join(root, 'forks');
		const result = spawnSync(
			process.execPath,
			[
				generator,
				'--output-dir',
				path.join(root, 'claude'),
				'--size-mib',
				'1',
				'--opencode-forks-output-dir',
				forks,
			],
			{ encoding: 'utf8' },
		);
		assert.equal(result.status, 0, result.stderr);

		const baseline = path.join(forks, 'before-0', 'opencode.db');
		const cases = await readdir(forks);
		assert.equal(cases.length, 14);
		for (const count of [0, 10, 50, 100, 200]) {
			for (const kind of count === 0 ? ['before', 'indexed'] : ['before', 'indexed', 'through']) {
				const name = `${kind}-${count}`;
				const db = new DatabaseSync(path.join(forks, name, 'opencode.db'), { readOnly: true });
				try {
					db.prepare('ATTACH DATABASE ? AS baseline').run(baseline);
					assert.equal(
						db.prepare('SELECT count(*) AS n FROM main.session_v2').get()?.n,
						count,
						name,
					);
					assert.equal(
						db.prepare('SELECT count(*) AS n FROM main.session_message').get()?.n,
						60_000,
						name,
					);
					assert.equal(
						db
							.prepare(`SELECT count(*) AS n FROM main.session_message AS m
							JOIN baseline.session_message AS b USING (id, session_id, seq, type, time_created, data)
							WHERE m.rowid = b.rowid`)
							.get()?.n,
						60_000,
						name,
					);
					const through = kind === 'through';
					assert.equal(
						db
							.prepare(`SELECT count(*) AS n FROM main.session_message AS copy
							JOIN main.session_v2 AS fork ON fork.id = copy.session_id
							JOIN main.session_message AS boundary ON boundary.id = json_extract(fork.fork_boundary, '$.messageID')
							WHERE boundary.session_id = fork.fork_session_id AND boundary.seq = copy.seq + ?
								AND json_extract(fork.fork_boundary, '$.type') = ?`)
							.get(through ? 0 : 5, through ? 'through' : 'before')?.n,
						count,
						name,
					);
					assert.deepEqual(
						db
							.prepare(`SELECT group_concat(col.name ORDER BY col.seqno) AS columns
							FROM pragma_index_list('session_message', 'main') AS idx
							JOIN pragma_index_info(idx.name, 'main') AS col
							WHERE idx.origin != 'pk' GROUP BY idx.name`)
							.all()
							.map((row) => row.columns),
						kind === 'indexed' ? ['session_id,seq'] : [],
						name,
					);
				} finally {
					db.close();
				}
			}
		}
	});

	void it('writes Antigravity WAL databases with the parser schema, skewed sizes and seeded tokens', async (t) => {
		const root = await mkdtemp(path.join(tmpdir(), 'ccusage-antigravity-test-'));
		t.after(async () => rm(root, { recursive: true, force: true }));
		const antigravityDir = path.join(root, 'antigravity');

		const result = spawnSync(
			process.execPath,
			[
				generator,
				'--output-dir',
				path.join(root, 'claude'),
				'--size-mib',
				'1',
				'--antigravity-output-dir',
				antigravityDir,
				'--antigravity-size-mib',
				'8',
			],
			{ encoding: 'utf8' },
		);
		assert.equal(result.status, 0, result.stderr);
		assert.equal(generatedTokens(result.stdout), 2_297_472);

		const conversations = path.join(antigravityDir, 'conversations');
		const entries = await readdir(conversations);
		const dbNames = entries.filter((name) => name.endsWith('.db')).sort();
		assert.equal(dbNames.length, 4);
		assert.equal(entries.length, dbNames.length, 'no WAL or SHM files remain');

		const sizes: number[] = [];
		let payloadBytes = 0;
		let otherBytes = 0;
		for (const name of dbNames) {
			const dbPath = path.join(conversations, name);
			sizes.push((await stat(dbPath)).size);
			const db = new DatabaseSync(dbPath, { readOnly: true });
			try {
				assert.equal(db.prepare('PRAGMA page_size').get()?.page_size, 32_768);
				assert.equal(db.prepare('PRAGMA journal_mode').get()?.journal_mode, 'wal');
				assert.deepEqual(
					db
						.prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
						.all()
						.map((row) => row.name),
					['gen_metadata', 'steps', 'trajectory_metadata_blob'],
				);
				const columns = (table: string) =>
					db
						.prepare(`PRAGMA table_info('${table}')`)
						.all()
						.map((row) => row.name);
				assert.deepEqual(columns('gen_metadata'), ['idx', 'data', 'size']);
				assert.deepEqual(columns('steps'), [
					'idx',
					'step_type',
					'status',
					'has_subtrajectory',
					'metadata',
					'error_details',
					'permissions',
					'task_details',
					'render_info',
					'step_payload',
					'step_format',
				]);
				assert.deepEqual(columns('trajectory_metadata_blob'), ['data']);

				const stepCount = Number(db.prepare('SELECT count(*) AS n FROM steps').get()?.n);
				const generationCount = Number(
					db.prepare('SELECT count(*) AS n FROM gen_metadata').get()?.n,
				);
				assert.ok(stepCount >= 20, `Steps: ${stepCount}`);
				assert.ok(generationCount >= 8, `Generations: ${generationCount}`);
				assert.ok(db.prepare('SELECT count(*) AS n FROM trajectory_metadata_blob').get()?.n === 1);
				payloadBytes += Number(
					db.prepare('SELECT coalesce(sum(length(step_payload)), 0) AS n FROM steps').get()?.n,
				);
				otherBytes +=
					Number(db.prepare('SELECT coalesce(sum(length(metadata)), 0) AS n FROM steps').get()?.n) +
					Number(
						db.prepare('SELECT coalesce(sum(length(data)), 0) AS n FROM gen_metadata').get()?.n,
					) +
					Number(
						db
							.prepare('SELECT coalesce(sum(length(data)), 0) AS n FROM trajectory_metadata_blob')
							.get()?.n,
					);
			} finally {
				db.close();
			}
		}
		const totalSize = sizes.reduce((total, size) => total + size, 0);
		assert.ok(totalSize > 7 * 1024 * 1024 && totalSize < 11 * 1024 * 1024, `${totalSize}`);
		assert.ok(Math.max(...sizes) > Math.min(...sizes) * 10);
		assert.ok(payloadBytes > otherBytes * 4, `${payloadBytes} vs ${otherBytes}`);
	});

	void it('writes dsh session logs in the expected layout with skewed sizes and seeded tokens', async (t) => {
		const root = await mkdtemp(path.join(tmpdir(), 'ccusage-dsh-test-'));
		t.after(async () => rm(root, { recursive: true, force: true }));
		const dshDir = path.join(root, 'dsh');

		const result = spawnSync(
			process.execPath,
			[
				generator,
				'--output-dir',
				path.join(root, 'claude'),
				'--size-mib',
				'1',
				'--dsh-output-dir',
				dshDir,
				'--dsh-size-mib',
				'8',
			],
			{ encoding: 'utf8' },
		);
		assert.equal(result.status, 0, result.stderr);
		const tokens = generatedTokens(result.stdout);
		assert.equal(tokens, 66_496_207);

		const relativeFiles = (await readdir(dshDir, { recursive: true })).filter((name) =>
			name.endsWith('.jsonl'),
		);
		assert.equal(relativeFiles.length, 47);
		const sizes: number[] = [];
		let totalSize = 0;
		let parsedTokens = 0;
		for (const name of relativeFiles) {
			const parts = name.split(path.sep);
			assert.equal(parts[0], 'sessions');
			assert.equal(parts.length, 4);
			assert.equal(parts[3], 'session.v4.jsonl');
			const filePath = path.join(dshDir, name);
			const content = await readFile(filePath);
			sizes.push(content.byteLength);
			totalSize += content.byteLength;
			const rows = content
				.toString('utf8')
				.trimEnd()
				.split('\n')
				.map((line): Row => JSON.parse(line));
			assert.equal(rows[0]?.type, 'session');
			assert.equal(rows[0]?.id, parts[2]);
			assert.ok(rows.some((row) => row.type === 'request/header'));
			const assistants = rows.filter((row) => row.type === 'assistant/message');
			assert.ok(assistants.length > 0);
			for (const row of assistants) {
				assert.ok(isRow(row.data) && isRow(row.data.usage));
				const usage = row.data.usage;
				const total =
					Number(usage.inputTokens) +
					Number(usage.outputTokens) +
					Number(usage.cacheReadTokens ?? 0) +
					Number(usage.cacheWriteTokens ?? 0);
				assert.equal(usage.totalTokens, total);
				parsedTokens += total;
			}
		}
		assert.equal(parsedTokens, tokens);
		assert.ok(totalSize > 7 * 1024 * 1024 && totalSize < 9 * 1024 * 1024, `${totalSize}`);
		assert.ok(Math.max(...sizes) > Math.min(...sizes) * 100);
	});

	void it('generates deterministic Antigravity and dsh fixtures for the same seed', async (t) => {
		const root = await mkdtemp(path.join(tmpdir(), 'ccusage-seeded-test-'));
		t.after(async () => rm(root, { recursive: true, force: true }));
		const generate = (name: string) =>
			spawnSync(
				process.execPath,
				[
					generator,
					'--output-dir',
					path.join(root, name, 'claude'),
					'--size-mib',
					'1',
					'--antigravity-output-dir',
					path.join(root, name, 'antigravity'),
					'--antigravity-size-mib',
					'8',
					'--dsh-output-dir',
					path.join(root, name, 'dsh'),
					'--dsh-size-mib',
					'8',
				],
				{ encoding: 'utf8' },
			);
		const first = generate('first');
		const second = generate('second');
		assert.equal(first.status, 0, first.stderr);
		assert.equal(second.status, 0, second.stderr);
		assert.equal(generatedTokens(first.stdout), 2_297_472 + 66_496_207);
		for (const fixture of ['antigravity', 'dsh']) {
			assert.deepEqual(
				await fileDigests(path.join(root, 'first', fixture)),
				await fileDigests(path.join(root, 'second', fixture)),
				fixture,
			);
		}
	});

	for (const option of [
		'--codex-output-dir',
		'--opencode-forks-output-dir',
		'--antigravity-output-dir',
		'--dsh-output-dir',
	]) {
		void it(`rejects a non-empty ${option} before writing the Claude fixture`, async (t) => {
			const root = await mkdtemp(path.join(tmpdir(), 'ccusage-fixture-test-'));
			t.after(async () => rm(root, { recursive: true, force: true }));
			const claudeDir = path.join(root, 'claude');
			const occupied = path.join(root, 'occupied');
			await mkdir(occupied);
			await writeFile(path.join(occupied, 'existing.jsonl'), '');

			const result = spawnSync(
				process.execPath,
				[
					generator,
					'--output-dir',
					claudeDir,
					option,
					occupied,
					'--size-mib',
					'1',
					'--codex-size-mib',
					'1',
				],
				{ encoding: 'utf8' },
			);

			assert.notEqual(result.status, 0);
			assert.ok(result.stderr.includes(`${option} must be absent or empty`), result.stderr);
			assert.deepEqual(await readdir(claudeDir), []);
		});
	}
});
