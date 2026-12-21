import type { IndexedWorkerData, IndexedWorkerResultsMessage } from '@ccusage/internal/workers';
import type { ReportKind } from '../types.ts';
import type {
	OpenCodeMessageResult,
	OpenCodeParsedMessage,
	OpenCodeTokensNormalized,
	OpenCodeUsageEntry,
} from './schema.ts';
import path from 'node:path';
import process from 'node:process';
import { Worker, isMainThread, parentPort, workerData } from 'node:worker_threads';
import { readTextFile } from '@ccusage/internal/fs';
import { getSqliteDatabaseFactory, withSqliteDatabase } from '@ccusage/internal/sqlite';
import {
	collectIndexedFileWorkerResults,
	getFileWorkerThreadCount,
} from '@ccusage/internal/workers';
import { createFixture } from 'fs-fixture';
import { logger } from '../../logger.ts';
import { discoverOpenCodeMessageFiles, getOpenCodeDbPath, getOpenCodePaths } from './paths.ts';
import {
	parseJsonObject,
	parseOpenCodeMessagePayload,
	readSqliteF64,
	readSqliteI64,
	readSqliteU64,
} from './schema.ts';

type OpenCodeWorkerData = IndexedWorkerData<'ccusage:opencode-worker', string>;

type OpenCodeWorkerResponse = IndexedWorkerResultsMessage<OpenCodeMessageResult | null>;

export type OpenCodeLoadOptions = {
	reportKind?: ReportKind;
	since?: string;
	until?: string;
};

type OpenCodeEntryWithId = {
	id: string | null;
	entry: OpenCodeUsageEntry;
};

function parseOpenCodeMessageRecord(
	parsed: OpenCodeParsedMessage,
	columnId: string | null = null,
	columnSessionId: string | null = null,
	columnCreated: number | null = null,
): OpenCodeEntryWithId | null {
	const tokens: OpenCodeTokensNormalized | null = parsed.tokens;
	if (tokens == null) {
		return null;
	}
	const baseTokens =
		tokens.input + tokens.output + tokens.cacheWrite + tokens.cacheRead;
	const reportRemainder = Math.max(0, tokens.total - (baseTokens + tokens.reasoning));
	const extraTotalTokens = tokens.reasoning + reportRemainder;
	if (baseTokens + extraTotalTokens === 0) {
		return null;
	}
	if (parsed.model == null || parsed.providerID == null) {
		return null;
	}
	const created = parsed.created ?? columnCreated;
	if (created == null || created <= 0) {
		return null;
	}
	return {
		id: columnId ?? parsed.id,
		entry: {
			timestamp: new Date(created),
			sessionID: columnSessionId ?? parsed.sessionID ?? 'unknown',
			usage: {
				inputTokens: tokens.input,
				outputTokens: tokens.output,
				cacheCreationInputTokens: tokens.cacheWrite,
				cacheReadInputTokens: tokens.cacheRead,
			},
			reasoningTokens: tokens.reasoning,
			extraTotalTokens,
			model: parsed.model,
			providerID: parsed.providerID,
			costUSD: parsed.cost,
			aggregate: false,
		},
	};
}

function parseOpenCodeMessageText(value: string): OpenCodeMessageResult | null {
	const data = parseJsonObject(value);
	if (data == null) {
		return null;
	}
	const result = parseOpenCodeMessageRecord(parseOpenCodeMessagePayload(data));
	return result == null ? null : { id: result.id, entry: result.entry };
}

async function loadOpenCodeMessageFile(filePath: string): Promise<OpenCodeMessageResult | null> {
	try {
		const content = await readTextFile(filePath);
		return parseOpenCodeMessageText(content);
	} catch {
		return null;
	}
}

function getOpenCodeWorkerThreadCount(fileCount: number): number {
	return getFileWorkerThreadCount({
		itemCount: fileCount,
		isMainThread,
		moduleUrl: import.meta.url,
		envValue: process.env.CCUSAGE_JSONL_WORKER_THREADS,
		isTest: import.meta.vitest != null,
		preferMoreWorkers: true,
	});
}

async function collectOpenCodeMessagesWithWorkers(
	files: string[],
): Promise<Array<OpenCodeMessageResult | null> | null> {
	const workerCount = getOpenCodeWorkerThreadCount(files.length);
	return collectIndexedFileWorkerResults<string, OpenCodeMessageResult | null, OpenCodeWorkerData>({
		items: files,
		workerCount,
		moduleUrl: import.meta.url,
		errorMessage: 'ccusage opencode worker exited with code {code}',
		createWorkerData: (items) =>
			({
				kind: 'ccusage:opencode-worker',
				items,
			}) satisfies OpenCodeWorkerData,
		createWorker: (_moduleUrl, workerData) =>
			new Worker(new URL('./worker.ts', import.meta.url), { workerData }),
	});
}

class EntryCollector {
	readonly claimedIds = new Set<string>();
	readonly messageSessions = new Set<string>();
	messages: OpenCodeEntryWithId[] = [];
	compactions: OpenCodeEntryWithId[] = [];
	aggregates: OpenCodeEntryWithId[] = [];

	claim(id: string | null): boolean {
		if (id == null || id === '') {
			return true;
		}
		if (this.claimedIds.has(id)) {
			return false;
		}
		this.claimedIds.add(id);
		return true;
	}

	hasClaimed(id: string): boolean {
		return this.claimedIds.has(id);
	}

	pushMessage(record: OpenCodeEntryWithId): void {
		this.messageSessions.add(record.entry.sessionID);
		if (this.claim(record.id)) {
			this.messages.push(record);
		}
	}

	pushCompaction(record: OpenCodeEntryWithId): void {
		this.compactions.push(record);
	}

	pushAggregate(record: OpenCodeEntryWithId): void {
		this.aggregates.push(record);
	}

	finish(): OpenCodeUsageEntry[] {
		const entries: OpenCodeEntryWithId[] = [...this.messages];
		const aggregateSessions = new Set<string>();
		for (const record of this.aggregates) {
			if (this.messageSessions.has(record.entry.sessionID) || !this.claim(record.id)) {
				continue;
			}
			aggregateSessions.add(record.entry.sessionID);
			entries.push(record);
		}
		for (const record of this.compactions) {
			if (!aggregateSessions.has(record.entry.sessionID) && this.claim(record.id)) {
				entries.push(record);
			}
		}
		entries.sort((a, b) => a.entry.timestamp.getTime() - b.entry.timestamp.getTime());
		return entries.map((record) => record.entry);
	}
}

function getTableColumns(db: { prepare: (sql: string) => { all: () => unknown[] } }, table: string): string[] {
	try {
		const rows = db.prepare(`PRAGMA table_info(${table})`).all();
		const columns: string[] = [];
		for (const row of rows) {
			if (typeof row === 'object' && row != null && 'name' in row) {
				const name = (row as { name?: unknown }).name;
				if (typeof name === 'string') {
					columns.push(name);
				}
			}
		}
		return columns;
	} catch {
		return [];
	}
}

function hasAllColumns(columns: readonly string[], required: readonly string[]): boolean {
	return required.every((column) => columns.includes(column));
}

function queryAll(
	db: { prepare: (sql: string) => { all: (...params: unknown[]) => unknown[] } },
	sql: string,
	...params: unknown[]
): unknown[] {
	try {
		return db.prepare(sql).all(...params);
	} catch (error) {
		logger.debug('Failed to query OpenCode database:', error);
		return [];
	}
}

function loadLegacyMessageRows(
	db: { prepare: (sql: string) => { all: (...params: unknown[]) => unknown[] } },
	collector: EntryCollector,
): void {
	const columns = getTableColumns(db, 'message');
	if (!hasAllColumns(columns, ['id', 'session_id', 'data'])) {
		return;
	}
	for (const rawRow of queryAll(db, 'SELECT id, session_id, data FROM message')) {
		if (typeof rawRow !== 'object' || rawRow == null) {
			continue;
		}
		const row = rawRow as { id?: unknown; session_id?: unknown; data?: unknown };
		if (
			typeof row.id !== 'string' ||
			typeof row.session_id !== 'string' ||
			typeof row.data !== 'string'
		) {
			continue;
		}
		const data = parseJsonObject(row.data);
		if (data == null) {
			continue;
		}
		const result = parseOpenCodeMessageRecord(
			parseOpenCodeMessagePayload(data),
			row.id,
			row.session_id,
		);
		if (result != null) {
			collector.pushMessage(result);
		}
	}
}

type ForkCutoffs = Map<string, number>;

function loadForkCutoffs(
	db: { prepare: (sql: string) => { all: (...params: unknown[]) => unknown[] } },
	sessionV2Columns: readonly string[],
	sessionMessageColumns: readonly string[],
): ForkCutoffs {
	const cutoffs: ForkCutoffs = new Map();
	if (
		!hasAllColumns(sessionV2Columns, ['id', 'fork_session_id', 'fork_boundary']) ||
		!hasAllColumns(sessionMessageColumns, ['id', 'session_id', 'seq'])
	) {
		return cutoffs;
	}
	const forks = queryAll(
		db,
		'SELECT id, fork_session_id, fork_boundary FROM session_v2 WHERE fork_session_id IS NOT NULL AND fork_boundary IS NOT NULL',
	);
	for (const rawFork of forks) {
		if (typeof rawFork !== 'object' || rawFork == null) {
			continue;
		}
		const fork = rawFork as {
			id?: unknown;
			fork_session_id?: unknown;
			fork_boundary?: unknown;
		};
		if (
			typeof fork.id !== 'string' ||
			typeof fork.fork_session_id !== 'string' ||
			typeof fork.fork_boundary !== 'string' ||
			fork.id === '' ||
			fork.fork_session_id === ''
		) {
			continue;
		}
		const boundary = parseJsonObject(fork.fork_boundary);
		if (boundary == null) {
			continue;
		}
		const boundaryType = boundary.type;
		const boundaryMessageId = boundary.messageID;
		if (typeof boundaryType !== 'string' || typeof boundaryMessageId !== 'string') {
			continue;
		}
		const parentRows = queryAll(
			db,
			'SELECT seq FROM session_message WHERE session_id = ? AND id = ? LIMIT 1',
			fork.fork_session_id,
			boundaryMessageId,
		);
		const parentRow = parentRows[0];
		if (typeof parentRow !== 'object' || parentRow == null) {
			continue;
		}
		const boundarySeq = readSqliteI64((parentRow as { seq?: unknown }).seq);
		if (boundarySeq == null) {
			continue;
		}
		if (boundaryType === 'through') {
			cutoffs.set(fork.id, boundarySeq);
		} else if (boundaryType === 'before') {
			const maxRows = queryAll(
				db,
				'SELECT MAX(seq) AS max_seq FROM session_message WHERE session_id = ? AND seq < ?',
				fork.fork_session_id,
				boundarySeq,
			);
			const maxRow = maxRows[0];
			if (typeof maxRow !== 'object' || maxRow == null) {
				continue;
			}
			const lastSeq = readSqliteI64((maxRow as { max_seq?: unknown }).max_seq);
			if (lastSeq != null) {
				cutoffs.set(fork.id, lastSeq);
			}
		}
	}
	return cutoffs;
}

function loadSessionMessageRows(
	db: { prepare: (sql: string) => { all: (...params: unknown[]) => unknown[] } },
	columns: readonly string[],
	forkCutoffs: ForkCutoffs,
	collector: EntryCollector,
): void {
	if (!hasAllColumns(columns, ['id', 'session_id', 'type', 'data'])) {
		return;
	}
	const timeColumn = columns.includes('time_created') ? 'time_created' : 'NULL';
	const seqColumn = columns.includes('seq') ? 'seq' : 'NULL';
	const rows = queryAll(
		db,
		`SELECT id, session_id, type, data, ${timeColumn} AS time_created, ${seqColumn} AS seq FROM session_message WHERE type IN ('assistant', 'compaction')`,
	);
	for (const rawRow of rows) {
		if (typeof rawRow !== 'object' || rawRow == null) {
			continue;
		}
		const row = rawRow as {
			id?: unknown;
			session_id?: unknown;
			type?: unknown;
			data?: unknown;
			time_created?: unknown;
			seq?: unknown;
		};
		if (
			typeof row.id !== 'string' ||
			typeof row.session_id !== 'string' ||
			(row.type !== 'assistant' && row.type !== 'compaction') ||
			typeof row.data !== 'string'
		) {
			continue;
		}
		const seq = readSqliteI64(row.seq);
		const cutoff = forkCutoffs.get(row.session_id);
		if (cutoff != null && seq != null && seq <= cutoff) {
			continue;
		}
		const data = parseJsonObject(row.data);
		if (data == null) {
			continue;
		}
		const parsed = parseOpenCodeMessagePayload(data, true);
		if (row.type === 'compaction' && parsed.status !== 'completed') {
			continue;
		}
		const result = parseOpenCodeMessageRecord(
			parsed,
			row.id,
			row.session_id,
			readSqliteI64(row.time_created),
		);
		if (result == null) {
			continue;
		}
		if (row.type === 'compaction') {
			collector.pushCompaction(result);
		} else {
			collector.pushMessage(result);
		}
	}
}

function parseSessionModel(value: unknown): { model: string; provider: string } {
	if (typeof value !== 'string') {
		return { model: 'unknown', provider: 'unknown' };
	}
	const trimmed = value.trim();
	if (trimmed === '') {
		return { model: 'unknown', provider: 'unknown' };
	}
	let parsed: unknown;
	try {
		parsed = JSON.parse(trimmed) as unknown;
	} catch {
		return { model: trimmed, provider: 'unknown' };
	}
	if (typeof parsed === 'string') {
		const model = parsed.trim();
		return model === ''
			? { model: 'unknown', provider: 'unknown' }
			: { model, provider: 'unknown' };
	}
	if (typeof parsed === 'object' && parsed != null && !Array.isArray(parsed)) {
		const object = parsed as Record<string, unknown>;
		const rawModel = typeof object.id === 'string' ? object.id : object.modelID;
		const model = typeof rawModel === 'string' ? rawModel.trim() : '';
		if (model === '') {
			return { model: 'unknown', provider: 'unknown' };
		}
		const rawProvider =
			typeof object.providerID === 'string' ? object.providerID : object.provider;
		const provider = typeof rawProvider === 'string' ? rawProvider.trim() : '';
		return { model, provider: provider === '' ? 'unknown' : provider };
	}
	return { model: trimmed, provider: 'unknown' };
}

function loadSessionAggregateRows(
	db: { prepare: (sql: string) => { all: (...params: unknown[]) => unknown[] } },
	table: 'session_v2' | 'session',
	columns: readonly string[],
	collector: EntryCollector,
): void {
	if (
		!hasAllColumns(columns, [
			'id',
			'time_created',
			'cost',
			'tokens_input',
			'tokens_output',
			'tokens_cache_read',
			'tokens_cache_write',
		])
	) {
		return;
	}
	const reasoningColumn = columns.includes('tokens_reasoning') ? 'tokens_reasoning' : '0';
	const modelColumn = columns.includes('model') ? 'model' : 'NULL';
	const rows = queryAll(
		db,
		`SELECT id, time_created, cost, tokens_input, tokens_output, tokens_cache_read, tokens_cache_write, ${reasoningColumn} AS tokens_reasoning, ${modelColumn} AS model FROM ${table}`,
	);
	for (const rawRow of rows) {
		if (typeof rawRow !== 'object' || rawRow == null) {
			continue;
		}
		const row = rawRow as Record<string, unknown>;
		if (typeof row.id !== 'string') {
			continue;
		}
		const parsedModel = parseSessionModel(row.model);
		const input = readSqliteU64(row.tokens_input);
		const output = readSqliteU64(row.tokens_output);
		const cacheRead = readSqliteU64(row.tokens_cache_read);
		const cacheWrite = readSqliteU64(row.tokens_cache_write);
		const reasoning = readSqliteU64(row.tokens_reasoning);
		const cost = readSqliteF64(row.cost);
		const baseTokens = input + output + cacheRead + cacheWrite;
		const extraTotalTokens = reasoning;
		const recordedCost = cost != null && cost > 0 ? cost : null;
		const costOnly = recordedCost != null;
		if (baseTokens + extraTotalTokens === 0 && !costOnly) {
			continue;
		}
		const created = readSqliteI64(row.time_created);
		if (created == null || created <= 0) {
			continue;
		}
		collector.pushAggregate({
			id: `session:${row.id}`,
			entry: {
				timestamp: new Date(created),
				sessionID: row.id,
				usage: {
					inputTokens: input,
					outputTokens: output,
					cacheCreationInputTokens: cacheWrite,
					cacheReadInputTokens: cacheRead,
				},
				reasoningTokens: reasoning,
				extraTotalTokens,
				model: parsedModel.model,
				providerID: parsedModel.provider,
				costUSD: cost,
				aggregate: true,
			},
		});
	}
}

function loadDatabaseEntries(
	openCodePath: string,
	options: OpenCodeLoadOptions,
	collector: EntryCollector,
): void {
	const dbPath = getOpenCodeDbPath(openCodePath);
	if (dbPath == null || getSqliteDatabaseFactory() == null) {
		return;
	}
	const allowAggregateFallback =
		(options.reportKind ?? 'daily') === 'session' &&
		options.since == null &&
		options.until == null;
	const result = withSqliteDatabase(
		dbPath,
		{ readOnly: true },
		(db) => {
			const messageColumns = getTableColumns(db, 'message');
			if (messageColumns.length > 0) {
				loadLegacyMessageRows(db, collector);
			}
			const sessionMessageColumns = getTableColumns(db, 'session_message');
			const sessionMessageExists = sessionMessageColumns.length > 0;
			if (sessionMessageExists) {
				const sessionV2Columns = getTableColumns(db, 'session_v2');
				const forkCutoffs = loadForkCutoffs(db, sessionV2Columns, sessionMessageColumns);
				loadSessionMessageRows(db, sessionMessageColumns, forkCutoffs, collector);
			}
			if (allowAggregateFallback) {
				const sessionV2Columns = getTableColumns(db, 'session_v2');
				if (sessionV2Columns.length > 0) {
					loadSessionAggregateRows(db, 'session_v2', sessionV2Columns, collector);
				}
				if (sessionMessageExists) {
					const sessionColumns = getTableColumns(db, 'session');
					if (sessionColumns.length > 0) {
						loadSessionAggregateRows(db, 'session', sessionColumns, collector);
					}
				}
			}
			return true;
		},
		logger.warn,
	);
	if (result == null) {
		return;
	}
}

export async function loadOpenCodeMessages(
	options: OpenCodeLoadOptions = {},
): Promise<OpenCodeUsageEntry[]> {
	const openCodePaths = getOpenCodePaths();
	if (openCodePaths.length === 0) {
		return [];
	}

	const collector = new EntryCollector();
	for (const openCodePath of openCodePaths) {
		loadDatabaseEntries(openCodePath, options, collector);

		const files = await discoverOpenCodeMessageFiles(openCodePath);
		const retainedFiles = files.filter((file) => {
			const stem = path.parse(file).name;
			return stem === '' || !collector.hasClaimed(stem);
		});
		const messageResults =
			(await collectOpenCodeMessagesWithWorkers(retainedFiles)) ??
			(await Promise.all(retainedFiles.map(loadOpenCodeMessageFile)));
		for (const result of messageResults) {
			if (result == null) {
				continue;
			}
			collector.pushMessage({ id: result.id, entry: result.entry });
		}
	}

	return collector.finish();
}

async function runOpenCodeWorker(data: OpenCodeWorkerData): Promise<void> {
	const results: OpenCodeWorkerResponse['results'] = [];
	for (const { index, item } of data.items) {
		results.push({
			index,
			result: await loadOpenCodeMessageFile(item),
		});
	}
	parentPort?.postMessage({ results } satisfies OpenCodeWorkerResponse);
}

function isOpenCodeWorkerData(value: unknown): value is OpenCodeWorkerData {
	return (
		value != null &&
		typeof value === 'object' &&
		'kind' in value &&
		value.kind === 'ccusage:opencode-worker'
	);
}

if (!isMainThread && isOpenCodeWorkerData(workerData)) {
	void runOpenCodeWorker(workerData).catch(() => {
		process.exit(1);
	});
}

if (import.meta.vitest != null) {
	describe('loadOpenCodeMessages', () => {
		afterEach(() => {
			vi.unstubAllEnvs();
		});

		it('loads OpenCode message JSON files', async () => {
			await using fixture = await createFixture({
				storage: {
					message: {
						'message.json': JSON.stringify({
							id: 'msg-1',
							sessionID: 'session-a',
							providerID: 'openai',
							modelID: 'gpt-5',
							time: { created: Date.UTC(2026, 4, 1, 1, 2, 3) },
							tokens: {
								input: 100,
								output: 50,
								cache: {
									write: 20,
									read: 10,
								},
							},
							cost: 0.02,
						}),
					},
				},
			});
			vi.stubEnv('OPENCODE_DATA_DIR', fixture.path);

			await expect(loadOpenCodeMessages()).resolves.toMatchObject([
				{
					sessionID: 'session-a',
					model: 'gpt-5',
					providerID: 'openai',
					usage: {
						inputTokens: 100,
						outputTokens: 50,
						cacheCreationInputTokens: 20,
						cacheReadInputTokens: 10,
					},
					costUSD: 0.02,
				},
			]);
		});

		it('loads OpenCode messages from comma-separated OPENCODE_DATA_DIR entries', async () => {
			const createMessage = (id: string, sessionID: string, input: number): string =>
				JSON.stringify({
					id,
					sessionID,
					providerID: 'openai',
					modelID: 'gpt-5',
					time: { created: Date.UTC(2026, 4, 1, 1, 2, 3) },
					tokens: {
						input,
						output: 1,
					},
				});
			await using fixture1 = await createFixture({
				storage: {
					message: {
						'a.json': createMessage('msg-a', 'session-a', 10),
					},
				},
			});
			await using fixture2 = await createFixture({
				storage: {
					message: {
						'b.json': createMessage('msg-b', 'session-b', 20),
					},
				},
			});
			vi.stubEnv('OPENCODE_DATA_DIR', `${fixture1.path},${fixture2.path}`);

			await expect(loadOpenCodeMessages()).resolves.toMatchObject([
				{ sessionID: 'session-a', usage: { inputTokens: 10 } },
				{ sessionID: 'session-b', usage: { inputTokens: 20 } },
			]);
		});

		it.skipIf(getSqliteDatabaseFactory() == null)(
			'deduplicates OpenCode DB messages across comma-separated OPENCODE_DATA_DIR entries',
			async () => {
				const createDbMessage = (fixturePath: string, input: number): void => {
					withSqliteDatabase(
						fixturePath,
						{ readOnly: false },
						(db) => {
							db.exec('CREATE TABLE message (id TEXT, session_id TEXT, data TEXT)');
							db.prepare('INSERT INTO message (id, session_id, data) VALUES (?, ?, ?)').run(
								'msg-1',
								'session-a',
								JSON.stringify({
									providerID: 'openai',
									modelID: 'gpt-5',
									time: { created: Date.UTC(2026, 4, 1, 1, 2, 3) },
									tokens: {
										input,
										output: 1,
									},
								}),
							);
						},
						logger.warn,
					);
				};
				await using fixture1 = await createFixture({});
				await using fixture2 = await createFixture({});
				createDbMessage(fixture1.getPath('opencode.db'), 10);
				createDbMessage(fixture2.getPath('opencode.db'), 20);
				vi.stubEnv('OPENCODE_DATA_DIR', `${fixture1.path},${fixture2.path}`);

				await expect(loadOpenCodeMessages()).resolves.toMatchObject([
					{ sessionID: 'session-a', usage: { inputTokens: 10 } },
				]);
				await expect(loadOpenCodeMessages()).resolves.toHaveLength(1);
			},
		);

		it('loads billable OpenCode messages without cache token fields', async () => {
			await using fixture = await createFixture({
				storage: {
					message: {
						'message.json': JSON.stringify({
							id: 'msg-1',
							sessionID: 'session-a',
							providerID: 'openai',
							modelID: 'gpt-5',
							time: { created: Date.UTC(2026, 4, 1, 1, 2, 3) },
							tokens: {
								input: 100,
								output: 50,
							},
						}),
					},
				},
			});
			vi.stubEnv('OPENCODE_DATA_DIR', fixture.path);

			await expect(loadOpenCodeMessages()).resolves.toMatchObject([
				{
					sessionID: 'session-a',
					model: 'gpt-5',
					providerID: 'openai',
					usage: {
						inputTokens: 100,
						outputTokens: 50,
						cacheCreationInputTokens: 0,
						cacheReadInputTokens: 0,
					},
				},
			]);
		});

		it('ignores non-billable OpenCode message files', async () => {
			await using fixture = await createFixture({
				storage: {
					message: {
						'message.json': JSON.stringify({
							id: 'msg-1',
							sessionID: 'session-a',
							providerID: 'openai',
							modelID: 'gpt-5',
							time: { created: Date.UTC(2026, 4, 1, 1, 2, 3) },
							tokens: {
								input: 0,
								output: 0,
								cache: {
									write: 0,
									read: 0,
								},
							},
						}),
					},
				},
			});
			vi.stubEnv('OPENCODE_DATA_DIR', fixture.path);

			await expect(loadOpenCodeMessages()).resolves.toEqual([]);
		});
	});
}
