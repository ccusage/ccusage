import type { SqliteDatabase, SqliteStatement } from '@ccusage/internal/sqlite';
import type {
	IndexedWorkerItem,
	IndexedWorkerData,
	IndexedWorkerResultsMessage,
} from '@ccusage/internal/workers';
import type { ReportKind } from '../types.ts';
import type {
	OpenCodeMessageResult,
	OpenCodeParsedMessage,
	OpenCodeTokensNormalized,
	OpenCodeUsageEntry,
} from './schema.ts';
import { statSync } from 'node:fs';
import path from 'node:path';
import process from 'node:process';
import { Worker, isMainThread, parentPort, workerData } from 'node:worker_threads';
import { readTextFile } from '@ccusage/internal/fs';
import { getSqliteDatabaseFactory, withSqliteDatabase } from '@ccusage/internal/sqlite';
import {
	collectIndexedFileWorkerResults,
	collectIndexedWorkerResults,
	getFileWorkerThreadCount,
} from '@ccusage/internal/workers';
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

const MAX_SESSION_WORKERS = 8;
const SQLITE_BYTES_PER_WORKER = 16 * 1024 * 1024;
const RANGES_PER_WORKER = 12;

function prepareMessageQuery(db: SqliteDatabase, sql: (data: string) => string): SqliteStatement {
	if (typeof Bun !== 'undefined') {
		try {
			// Avoid copying large message bodies into JS while preserving invalid rows for the usual parser.
			return db.prepare(
				sql(
					"CASE WHEN typeof(data) = 'text' AND json_valid(data) THEN json_remove(data, '$.content') ELSE data END AS data",
				),
			);
		} catch (error) {
			logger.debug('Unable to omit SQLite message bodies:', error);
		}
	}
	return db.prepare(sql('data'));
}

function parseOpenCodeMessageRecord(
	parsed: OpenCodeParsedMessage,
	columnId: string | null = null,
	columnSessionId: string | null = null,
	columnCreated: number | null = null,
): OpenCodeMessageResult | null {
	const tokens: OpenCodeTokensNormalized | null = parsed.tokens;
	if (tokens == null) {
		return null;
	}
	const baseTokens = tokens.input + tokens.output + tokens.cacheWrite + tokens.cacheRead;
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
		errorMessage: 'ccusage opencode worker exited with code {code}',
		createWorkerData: (items) =>
			({
				kind: 'ccusage:opencode-worker',
				items,
			}) satisfies OpenCodeWorkerData,
		createWorker: (workerData) =>
			new Worker(new URL('./worker.ts', import.meta.url), { workerData }),
	});
}

class EntryCollector {
	readonly claimedIds = new Set<string>();
	readonly messageSessions = new Set<string>();
	messages: OpenCodeMessageResult[] = [];
	compactions: OpenCodeMessageResult[] = [];
	aggregates: OpenCodeMessageResult[] = [];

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

	pushMessage(record: OpenCodeMessageResult): void {
		this.messageSessions.add(record.entry.sessionID);
		if (this.claim(record.id)) {
			this.messages.push(record);
		}
	}

	pushCompaction(record: OpenCodeMessageResult): void {
		this.compactions.push(record);
	}

	pushAggregate(record: OpenCodeMessageResult): void {
		this.aggregates.push(record);
	}

	finish(): OpenCodeUsageEntry[] {
		const entries: OpenCodeMessageResult[] = [...this.messages];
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

function getTableColumns(db: SqliteDatabase, table: string): string[] {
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

function queryAll(db: SqliteDatabase, sql: string): unknown[] {
	try {
		return db.prepare(sql).all();
	} catch (error) {
		logger.debug('Failed to query OpenCode database:', error);
		return [];
	}
}

function* messageRows(
	prepare: () => SqliteStatement,
	args: unknown[] = [],
	strict = false,
): Generator<unknown> {
	try {
		const statement = prepare();
		yield* statement.iterate?.(...args) ?? statement.all(...args);
	} catch (error) {
		if (strict) throw error;
		logger.debug('Unable to read all OpenCode messages:', error);
	}
}

function loadLegacyMessageRows(db: SqliteDatabase, collector: EntryCollector): void {
	const columns = getTableColumns(db, 'message');
	if (!hasAllColumns(columns, ['id', 'session_id', 'data'])) {
		return;
	}
	const rows = messageRows(() =>
		prepareMessageQuery(db, (data) => `SELECT id, session_id, ${data} FROM message NOT INDEXED`),
	);
	for (const rawRow of rows) {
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
	db: SqliteDatabase,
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
	const boundaries = queryAll(
		db,
		`
		SELECT f.id, f.fork_session_id AS parent, f.fork_boundary, m.seq
		FROM session_v2 AS f
		JOIN session_message AS m ON m.session_id = f.fork_session_id
			AND m.id = CASE WHEN json_valid(f.fork_boundary) THEN json_extract(f.fork_boundary, '$.messageID') END
		WHERE f.fork_session_id IS NOT NULL AND f.fork_boundary IS NOT NULL
	`,
	);
	const before = new Map<string, { id: string; seq: number }[]>();
	let upperBound = -Infinity;
	for (const raw of boundaries) {
		const { id, parent, fork_boundary, seq: value } = raw as Record<string, unknown>;
		if (
			typeof id !== 'string' ||
			id === '' ||
			typeof parent !== 'string' ||
			parent === '' ||
			typeof fork_boundary !== 'string'
		)
			continue;
		const boundary = parseJsonObject(fork_boundary);
		if (typeof boundary?.messageID !== 'string') continue;
		const seq = readSqliteI64(value);
		if (seq == null) continue;
		if (boundary.type === 'through') {
			cutoffs.set(id, seq);
		} else if (boundary.type === 'before') {
			const pending = before.get(parent) ?? [];
			pending.push({ id, seq });
			before.set(parent, pending);
			upperBound = Math.max(upperBound, seq);
		}
	}
	if (before.size === 0) return cutoffs;
	for (const pending of before.values()) pending.sort((a, b) => a.seq - b.seq);

	// Fork-local messages can occupy gaps in the parent sequence. Stop at the first strictly earlier parent row.
	const rows = messageRows(
		() =>
			db.prepare(`
			SELECT session_id, seq FROM session_message
			WHERE session_id IN (SELECT value FROM json_each(?)) AND seq < ?
			ORDER BY session_id DESC, seq DESC
		`),
		[JSON.stringify(Array.from(before.keys())), upperBound],
	);
	for (const raw of rows) {
		const { session_id, seq: value } = raw as Record<string, unknown>;
		if (typeof session_id !== 'string') continue;
		const pending = before.get(session_id);
		if (pending == null) continue;
		const seq = readSqliteI64(value);
		if (seq == null) continue;
		while (pending.length > 0 && pending[pending.length - 1]!.seq > seq) {
			cutoffs.set(pending.pop()!.id, seq);
		}
		if (pending.length === 0) before.delete(session_id);
		if (before.size === 0) break;
	}
	return cutoffs;
}

type RowRange = { first: number; last: number };
type SessionBatch = { messages: OpenCodeMessageResult[]; compactions: OpenCodeMessageResult[] };
type SessionWorkerData = IndexedWorkerData<'ccusage:opencode-sqlite', RowRange> & {
	dbPath: string;
	identity: string;
	columns: string[];
	forkCutoffs: ForkCutoffs;
};

function sessionMessageQuery(
	db: SqliteDatabase,
	columns: string[],
	partitioned: boolean,
): SqliteStatement {
	const time = columns.includes('time_created') ? 'time_created' : 'NULL';
	const seq = columns.includes('seq') ? 'seq' : 'NULL';
	const range = partitioned ? 'AND rowid BETWEEN ? AND ? ORDER BY rowid' : '';
	return prepareMessageQuery(
		db,
		(data) =>
			`SELECT id, session_id, type, ${data}, ${time} AS time_created, ${seq} AS seq
		 FROM session_message NOT INDEXED WHERE type IN ('assistant', 'compaction') ${range}`,
	);
}

function readSessionMessages(
	prepare: () => SqliteStatement,
	forkCutoffs: ForkCutoffs,
	range?: RowRange,
): SessionBatch {
	const batch: SessionBatch = { messages: [], compactions: [] };
	const rows =
		range == null ? messageRows(prepare) : messageRows(prepare, [range.first, range.last], true);
	for (const rawRow of rows) {
		if (typeof rawRow !== 'object' || rawRow == null) {
			continue;
		}
		const row = rawRow as Record<string, unknown>;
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
		if (result != null) {
			(row.type === 'compaction' ? batch.compactions : batch.messages).push(result);
		}
	}
	return batch;
}

function databaseIdentity(dbPath: string): string | undefined {
	try {
		const { dev, ino } = statSync(dbPath, { bigint: true });
		return `${dev}:${ino}`;
	} catch {
		return undefined;
	}
}

function runSessionWorker(data: SessionWorkerData): void {
	if (databaseIdentity(data.dbPath) !== data.identity) throw new Error('OpenCode database changed');
	const results = withSqliteDatabase(data.dbPath, { readOnly: true }, (db) => {
		if (databaseIdentity(data.dbPath) !== data.identity)
			throw new Error('OpenCode database changed');
		queryAll(db, 'PRAGMA mmap_size=268435456');
		const statement = sessionMessageQuery(db, data.columns, true);
		return data.items.map(({ index, item }) => ({
			index,
			result: readSessionMessages(() => statement, data.forkCutoffs, item),
		}));
	});
	if (results != null) {
		parentPort?.postMessage({ results } satisfies IndexedWorkerResultsMessage<SessionBatch>);
	}
}

function dataVersion(db: SqliteDatabase): number | undefined {
	const row = queryAll(db, 'PRAGMA data_version')[0];
	return row != null &&
		typeof row === 'object' &&
		'data_version' in row &&
		typeof row.data_version === 'number'
		? row.data_version
		: undefined;
}

type PartitionedMessages = { version: number; batches: SessionBatch[] };

async function readPartitionedMessages(
	db: SqliteDatabase,
	dbPath: string,
	identity: string,
): Promise<PartitionedMessages | null> {
	const workerCount = getFileWorkerThreadCount({
		itemCount: MAX_SESSION_WORKERS,
		isMainThread,
		isTest: import.meta.vitest != null,
		minItems: 1,
		envValue: process.env.CCUSAGE_JSONL_WORKER_THREADS,
		maxWorkers: Math.floor(statSync(dbPath).size / SQLITE_BYTES_PER_WORKER),
		preferMoreWorkers: true,
	});
	if (workerCount < 2) return null;
	const version = dataVersion(db);
	const columns = getTableColumns(db, 'session_message');
	if (
		version == null ||
		columns.some((name) => name.toLowerCase() === 'rowid') ||
		!hasAllColumns(columns, ['id', 'session_id', 'type', 'data'])
	) {
		return null;
	}
	const bounds = queryAll(
		db,
		`SELECT (SELECT MIN(rowid) FROM session_message) AS first,
		(SELECT MAX(rowid) FROM session_message) AS last`,
	)[0] as RowRange | undefined;
	if (bounds == null || !Number.isSafeInteger(bounds.first) || !Number.isSafeInteger(bounds.last)) {
		return null;
	}
	const span = bounds.last - bounds.first + 1;
	if (span < workerCount || !Number.isSafeInteger(span)) return null;

	const chunks = Array.from({ length: workerCount }, (): IndexedWorkerItem<RowRange>[] => []);
	// Payloads often grow with session history. Alternate direction to spread adjacent large rows.
	const width = Math.ceil(span / (workerCount * RANGES_PER_WORKER));
	for (let index = 0; index * width < span; index++) {
		const first = bounds.first + index * width;
		const last = Math.min(bounds.last, first + width - 1);
		const column = index % workerCount;
		const target = Math.floor(index / workerCount) % 2 === 0 ? column : workerCount - column - 1;
		chunks[target]!.push({ index, item: { first, last } });
	}
	const forkCutoffs = loadForkCutoffs(db, getTableColumns(db, 'session_v2'), columns);
	const batches = await collectIndexedWorkerResults<RowRange, SessionBatch>(
		chunks,
		(items) =>
			new Worker(new URL('./worker.ts', import.meta.url), {
				workerData: {
					kind: 'ccusage:opencode-sqlite',
					dbPath,
					identity,
					columns,
					forkCutoffs,
					items,
				} satisfies SessionWorkerData,
			}),
		'ccusage OpenCode SQLite worker exited with code {code}',
	);
	return { version, batches };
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
		const rawProvider = typeof object.providerID === 'string' ? object.providerID : object.provider;
		const provider = typeof rawProvider === 'string' ? rawProvider.trim() : '';
		return { model, provider: provider === '' ? 'unknown' : provider };
	}
	return { model: trimmed, provider: 'unknown' };
}

function loadSessionAggregateRows(
	db: SqliteDatabase,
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

async function loadDatabaseEntries(
	openCodePath: string,
	options: OpenCodeLoadOptions,
	collector: EntryCollector,
): Promise<void> {
	const dbPath = getOpenCodeDbPath(openCodePath);
	const open = getSqliteDatabaseFactory();
	if (dbPath == null || open == null) return;
	const identity = databaseIdentity(dbPath);
	let db = open(dbPath, { readOnly: true });
	try {
		let parallel: PartitionedMessages | null = null;
		if (identity != null && databaseIdentity(dbPath) === identity) {
			parallel = await readPartitionedMessages(db, dbPath, identity).catch((error: unknown) => {
				logger.debug('Unable to partition OpenCode messages:', error);
				return null;
			});
			// data_version belongs to a connection and cannot detect a replaced database file.
			if (databaseIdentity(dbPath) !== identity) {
				const currentPath = getOpenCodeDbPath(openCodePath);
				if (currentPath == null) return;
				const replacement = open(currentPath, { readOnly: true });
				db.close();
				db = replacement;
				parallel = null;
			}
		}
		// Pin one snapshot for the legacy rows, the version check and any serial fallback.
		db.exec('BEGIN');
		loadLegacyMessageRows(db, collector);
		const columns = getTableColumns(db, 'session_message');
		const sessionV2 = getTableColumns(db, 'session_v2');
		if (hasAllColumns(columns, ['id', 'session_id', 'type', 'data'])) {
			const batches =
				parallel != null && parallel.version === dataVersion(db)
					? parallel.batches
					: [
							readSessionMessages(
								() => sessionMessageQuery(db, columns, false),
								loadForkCutoffs(db, sessionV2, columns),
							),
						];
			for (const { messages, compactions } of batches) {
				for (const message of messages) collector.pushMessage(message);
				for (const compaction of compactions) collector.pushCompaction(compaction);
			}
		}
		if (options.reportKind === 'session' && options.since == null && options.until == null) {
			loadSessionAggregateRows(db, 'session_v2', sessionV2, collector);
			if (columns.length > 0) {
				loadSessionAggregateRows(db, 'session', getTableColumns(db, 'session'), collector);
			}
		}
		db.exec('COMMIT');
	} finally {
		db.close();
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
		try {
			await loadDatabaseEntries(openCodePath, options, collector);
		} catch (error) {
			logger.debug('Unable to load the OpenCode database:', error);
		}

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

function isOpenCodeWorkerData(value: unknown): value is OpenCodeWorkerData | SessionWorkerData {
	return (
		value != null &&
		typeof value === 'object' &&
		'kind' in value &&
		(value.kind === 'ccusage:opencode-worker' || value.kind === 'ccusage:opencode-sqlite') &&
		'items' in value &&
		Array.isArray(value.items)
	);
}

if (!isMainThread && isOpenCodeWorkerData(workerData)) {
	if (workerData.kind === 'ccusage:opencode-sqlite') {
		runSessionWorker(workerData);
	} else {
		void runOpenCodeWorker(workerData).catch(() => {
			process.exit(1);
		});
	}
}

if (import.meta.vitest != null) {
	const { createFixture } = await import('fs-fixture');

	it.skipIf(getSqliteDatabaseFactory() == null)(
		'resolves sparse fork boundaries in a fixed number of queries',
		() => {
			withSqliteDatabase(':memory:', {}, (db) => {
				db.exec(`
					CREATE TABLE session_v2 (id TEXT, fork_session_id TEXT, fork_boundary TEXT);
					CREATE TABLE session_message (session_id TEXT, id TEXT, seq INTEGER);
					INSERT INTO session_message VALUES
						('parent', 'boundary', 30), ('parent', 'earlier', 4),
						('parent', 'tie', 30), ('other', 'boundary', 11), ('other', 'earlier', 6);
					INSERT INTO session_v2 VALUES
						('broken', 'parent', '{'),
						('first', 'parent', '{"type":"before","messageID":"earlier"}'),
						('missing', 'parent', '{"type":"through","messageID":"unknown"}'),
						('other-child', 'other', '{"type":"before","messageID":"boundary"}'),
						('inclusive', 'parent', '{"type":"through","messageID":"boundary"}');
				`);
				const insert = db.prepare('INSERT INTO session_v2 VALUES (?, ?, ?)');
				const prepare = vi.spyOn(db, 'prepare');
				const expected = new Map([
					['other-child', 6],
					['inclusive', 30],
				]);
				const measure = (start: number, count: number) => {
					for (let i = start; i < count; i++) {
						insert.run(`child-${i}`, 'parent', '{"type":"before","messageID":"boundary"}');
						expected.set(`child-${i}`, 4);
					}
					prepare.mockClear();
					const result = loadForkCutoffs(
						db,
						['id', 'fork_session_id', 'fork_boundary'],
						['id', 'session_id', 'seq'],
					);
					expect(result).toEqual(expected);
					return prepare.mock.calls.length;
				};
				const small = measure(0, 5);
				expect(measure(5, 200)).toBe(small);
				expect(small).toBeLessThanOrEqual(2);
			});
		},
	);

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
