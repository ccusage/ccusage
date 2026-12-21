import type { IndexedWorkerData, IndexedWorkerResultsMessage } from '@ccusage/internal/workers';
import type { CostMode } from '../../types.ts';
import type { CostForIdentity, PiJournal } from './replay.ts';
import type { PiUsageEntry } from './schema.ts';
import { realpath } from 'node:fs/promises';
import path from 'node:path';
import process from 'node:process';
import { Worker, isMainThread, parentPort, workerData } from 'node:worker_threads';
import { collectFilesRecursive } from '@ccusage/internal/fs';
import { compareStrings } from '@ccusage/internal/sort';
import { isRecord, nonEmptyString } from '@ccusage/internal/json-values';
import { decodeJSONLRecord, processJSONLValues } from '@ccusage/internal/jsonl-blocks';
import {
	collectIndexedFileWorkerResults,
	getDefaultWorkerThreadCount,
	getFileWorkerThreadCount,
	mapWithConcurrency,
} from '@ccusage/internal/workers';
import { Result } from '@praha/byethrow';
import { PiHistory, copiedPrefixes, replayOutput } from './replay.ts';
import { PI_SUBAGENT_ARTIFACTS_DIRECTORY, getPiAgentPaths } from './paths.ts';
import { extractPiAgentProject, extractPiAgentSessionId, parsePiAgentRecord } from './schema.ts';

type PiFileItem = {
	filePath: string;
	storeRoot: string;
};

type PiWorkerData = IndexedWorkerData<'ccusage:pi-usage-worker', PiFileItem>;

type PiWorkerResponse = IndexedWorkerResultsMessage<PiJournal>;

async function globPiAgentFiles(paths: string[]) {
	const files: PiFileItem[] = [];
	const byPath = new Map<string, number>();
	for (const storeRoot of paths) {
		const base = await realpath(storeRoot).catch(() => storeRoot);
		const pathsInStore = await collectFilesRecursive(storeRoot, {
			extension: '.jsonl',
			excludeDirectory: PI_SUBAGENT_ARTIFACTS_DIRECTORY,
		});
		for (const filePath of pathsInStore) {
			const name =
				base === storeRoot ? filePath : path.join(base, path.relative(storeRoot, filePath));
			const previous = byPath.get(name);
			byPath.set(filePath, previous ?? files.length);
			if (previous != null) continue;
			if (name !== filePath) byPath.set(name, files.length);
			files.push({ filePath, storeRoot });
		}
	}
	return { files, byPath };
}

function getJSONLWorkerThreadCount(fileCount: number): number {
	return getFileWorkerThreadCount({
		itemCount: fileCount,
		isMainThread,
		envValue: process.env.CCUSAGE_JSONL_WORKER_THREADS,
		isTest: import.meta.vitest != null,
		preferMoreWorkers: true,
	});
}

async function parsePiAgentFile({ filePath, storeRoot }: PiFileItem): Promise<PiJournal> {
	const project = extractPiAgentProject(filePath, storeRoot);
	const sessionId = extractPiAgentSessionId(filePath);
	const entries: PiUsageEntry[] = [];
	let leading = true;
	let history: PiHistory | undefined;
	const result = await Result.try({
		try: async () =>
			processJSONLValues(
				filePath,
				(line, block, start, end) => {
					if (!leading) return history != null || line.includes('"usage"');
					leading = false;
					if (!line.includes('session') && !line.includes('title') && !line.includes('\\u00')) {
						return line.includes('"usage"');
					}
					const value = decodeJSONLRecord(block, start, end);
					if (!isRecord(value)) return false;
					const type = nonEmptyString(value.type);
					leading = type === 'title';
					if (type === 'session') history = new PiHistory(value);
					return type !== 'session' && !leading && line.includes('"usage"');
				},
				(value) => {
					const parsed = parsePiAgentRecord(value, project, sessionId, history != null);
					if (parsed != null) entries.push(parsed);
					history?.record(value, entries.length);
				},
			),
		catch: (error) => error,
	});
	return Result.isFailure(result) ? { entries: [] } : { entries, history: history?.finish() };
}

async function collectWithPiWorkers(files: PiFileItem[]): Promise<PiJournal[] | null> {
	const workerCount = getJSONLWorkerThreadCount(files.length);
	return collectIndexedFileWorkerResults<PiFileItem, PiJournal, PiWorkerData>({
		items: files,
		workerCount,
		minBytesPerWorker:
			process.env.CCUSAGE_JSONL_WORKER_THREADS == null ? 2 * 1024 * 1024 : undefined,
		errorMessage: 'pi-agent usage worker exited with code {code}',
		createWorkerData: (items) =>
			({
				kind: 'ccusage:pi-usage-worker',
				items,
			}) satisfies PiWorkerData,
		createWorker: (workerData) =>
			new Worker(new URL('./worker.ts', import.meta.url), { workerData }),
	});
}

type JournalRecord = { entry: PiUsageEntry; file: number };

function compareCalls({ entry: a }: JournalRecord, { entry: b }: JournalRecord): number {
	return (
		a.timestampMs - b.timestampMs ||
		compareStrings(a.project, b.project) ||
		compareStrings(a.sessionId, b.sessionId) ||
		compareStrings(a.timestamp, b.timestamp) ||
		compareStrings(a.model ?? '', b.model ?? '')
	);
}

async function dedupePiEntries(
	journals: PiJournal[],
	skips: Map<number, number>,
	costOf: CostForIdentity,
): Promise<PiUsageEntry[]> {
	const records: JournalRecord[] = [];
	for (const [file, { entries }] of journals.entries()) {
		for (let i = skips.get(file) ?? 0; i < entries.length; i++) {
			records.push({ entry: entries[i]!, file });
		}
	}
	records.sort(compareCalls);
	const result: PiUsageEntry[] = [];
	for (let start = 0; start < records.length;) {
		const first = records[start]!;
		let end = start + 1;
		while (end < records.length && compareCalls(first, records[end]!) === 0) end++;
		if (end === start + 1) {
			result.push(first.entry);
		} else {
			await appendDistinctCalls(result, records.slice(start, end), costOf);
		}
		start = end;
	}
	return result;
}

async function appendDistinctCalls(
	result: PiUsageEntry[],
	calls: JournalRecord[],
	costOf: CostForIdentity,
): Promise<void> {
	const groups = new Map<string, { ids: Set<string>; files: Map<number, Set<string>> }>();
	const keys: string[] = [];
	for (const { entry, file } of calls) {
		// A partial copy can include output in the reported total alone. Only
		// compare that remainder as output when the billed cost also matches.
		const output = replayOutput(entry);
		const price = costOf(entry);
		const cost = price == null || typeof price === 'number' ? price : await price;
		const key = JSON.stringify([
			entry.carrier,
			entry.inputTokens,
			output,
			entry.cacheCreationTokens,
			entry.cacheReadTokens,
			entry.tokenTotal,
			cost ?? 0,
		]);
		if (entry.entryId != null) {
			let group = groups.get(key);
			if (group == null) {
				group = { ids: new Set(), files: new Map() };
				groups.set(key, group);
			}
			let own = group.files.get(file);
			if (own == null) {
				own = new Set();
				group.files.set(file, own);
			}
			own.add(entry.entryId);
			group.ids.add(entry.entryId);
		}
		keys.push(key);
	}
	const seen = new Set<string>();
	for (const [index, { entry, file }] of calls.entries()) {
		const key = keys[index]!;
		if (entry.entryId == null) {
			// A migrated journal adds IDs. A legacy call can be a copy only if another
			// file has a matching ID absent from this one.
			const group = groups.get(key);
			if (group != null && group.files.get(file)?.size !== group.ids.size) continue;
		}
		const identity = entry.entryId == null ? key : `${key}\0${entry.entryId}`;
		if (seen.has(identity)) continue;
		seen.add(identity);
		result.push(entry);
	}
}

export async function loadPiUsageEntries(
	piPath?: string,
	costOf: CostForIdentity = (entry) => entry.cost,
	mode: CostMode = 'auto',
): Promise<PiUsageEntry[]> {
	const piPaths = getPiAgentPaths(piPath);
	if (piPaths.length === 0) {
		return [];
	}

	const { files, byPath } = await globPiAgentFiles(piPaths);
	if (files.length === 0) {
		return [];
	}

	const fileResults =
		(await collectWithPiWorkers(files)) ??
		(await mapWithConcurrency(files, getDefaultWorkerThreadCount(files.length), parsePiAgentFile));
	const skips = await copiedPrefixes(files, byPath, fileResults, costOf, mode);
	return dedupePiEntries(fileResults, skips, costOf);
}

const WORKER_BATCH_ENTRIES = 256;

async function runPiUsageWorker(data: PiWorkerData): Promise<void> {
	let results: PiWorkerResponse['results'] = [];
	let count = 0;
	function flush(): void {
		parentPort?.postMessage({ results } satisfies PiWorkerResponse);
		results = [];
		count = 0;
	}
	for (const { index, item } of data.items) {
		const journal = await parsePiAgentFile(item);
		results.push({ index, result: journal });
		count += journal.entries.length;
		if (count >= WORKER_BATCH_ENTRIES) flush();
	}
	if (results.length !== 0) flush();
}

function isPiWorkerData(value: unknown): value is PiWorkerData {
	return (
		value != null &&
		typeof value === 'object' &&
		'kind' in value &&
		value.kind === 'ccusage:pi-usage-worker'
	);
}

if (!isMainThread && isPiWorkerData(workerData)) {
	void runPiUsageWorker(workerData).catch(() => {
		process.exit(1);
	});
}

if (import.meta.vitest != null) {
	const { createFixture } = await import('fs-fixture');

	describe('loadPiUsageEntries', () => {
		it('loads assistant usage entries from real JSONL files', async () => {
			await using fixture = await createFixture({
				sessions: {
					project: {
						'session-id.jsonl': [
							JSON.stringify({
								type: 'message',
								timestamp: '2026-04-22T01:02:03.000Z',
								message: {
									role: 'user',
									usage: {
										input: 999,
										output: 999,
									},
								},
							}),
							JSON.stringify({
								type: 'message',
								timestamp: '2026-04-22T01:02:04.000Z',
								message: {
									role: 'assistant',
									model: 'gpt-5.4',
									usage: {
										input: 100,
										output: 50,
										cacheRead: 10,
										cacheWrite: 20,
										totalTokens: 180,
										cost: { total: 0.05 },
									},
								},
							}),
						].join('\n'),
					},
				},
			});

			await expect(loadPiUsageEntries(fixture.getPath('sessions'))).resolves.toEqual([
				{
					timestamp: '2026-04-22T01:02:04.000Z',
					timestampMs: Date.parse('2026-04-22T01:02:04.000Z'),
					model: 'gpt-5.4',
					inputTokens: 100,
					outputTokens: 50,
					cacheCreationTokens: 20,
					cacheReadTokens: 10,
					cost: 0.05,
					project: 'project',
					sessionId: 'session-id',
					tokenTotal: 180,
					carrier: 'assistant',
					entryId: undefined,
				},
			]);
		});

		it('loads assistant usage entries from comma-separated explicit paths', async () => {
			const createMessage = (input: number): string =>
				`${JSON.stringify({
					type: 'message',
					timestamp: '2026-04-22T01:02:04.000Z',
					message: {
						role: 'assistant',
						model: 'gpt-5.4',
						usage: {
							input,
							output: 1,
							totalTokens: input + 1,
						},
					},
				})}\n`;
			await using fixture1 = await createFixture({
				sessions: {
					project: {
						'a.jsonl': createMessage(10),
					},
				},
			});
			await using fixture2 = await createFixture({
				sessions: {
					project: {
						'b.jsonl': createMessage(20),
					},
				},
			});

			await expect(
				loadPiUsageEntries(`${fixture1.getPath('sessions')},${fixture2.getPath('sessions')}`),
			).resolves.toMatchObject([{ inputTokens: 10 }, { inputTokens: 20 }]);
		});

		it('deduplicates repeated pi usage records by project, session, timestamp, and total tokens', async () => {
			const line = JSON.stringify({
				type: 'message',
				timestamp: '2026-04-22T01:02:04.000Z',
				message: {
					role: 'assistant',
					model: 'gpt-5.4',
					usage: {
						input: 100,
						output: 50,
						totalTokens: 150,
					},
				},
			});
			await using fixture = await createFixture({
				sessions: {
					project: {
						'session-id.jsonl': `${line}\n${line}\n`,
					},
				},
			});

			await expect(loadPiUsageEntries(fixture.getPath('sessions'))).resolves.toHaveLength(1);
		});

		it('keeps distinct pi usage records that share timestamp and total tokens but differ in token breakdown', async () => {
			const base = {
				type: 'message',
				timestamp: '2026-04-22T01:02:04.000Z',
				message: {
					role: 'assistant',
					model: 'gpt-5.4',
				},
			};
			await using fixture = await createFixture({
				sessions: {
					project: {
						'session-id.jsonl': [
							JSON.stringify({
								...base,
								message: {
									...base.message,
									usage: {
										input: 100,
										output: 50,
										totalTokens: 150,
									},
								},
							}),
							JSON.stringify({
								...base,
								message: {
									...base.message,
									usage: {
										input: 90,
										output: 60,
										totalTokens: 150,
									},
								},
							}),
						].join('\n'),
					},
				},
			});

			await expect(loadPiUsageEntries(fixture.getPath('sessions'))).resolves.toHaveLength(2);
		});

		describe('forked journals', () => {
			const timestamp = '2026-06-12T02:03:04.000Z';
			const header = { type: 'session', id: 'original', timestamp };
			const fork = { ...header, id: 'fork', parentSession: 'original' };
			const call = {
				type: 'message',
				timestamp,
				message: { role: 'assistant', model: 'gpt-5.4', usage: { input: 10, cost: { total: 2 } } },
			};
			const root = { type: 'message', id: 'root', message: { role: 'user' } };
			const paid = { ...call, id: 'paid', parentId: 'root' };
			const zeroed = {
				...paid,
				message: { ...call.message, usage: { input: 10, cost: { total: 0 } } },
			};

			async function journalCalls(journals: Record<string, unknown[]>) {
				const files = Object.fromEntries(
					Object.entries(journals).map(([name, rows]) => [
						name + '.jsonl',
						rows.map((row) => JSON.stringify(row)).join('\n'),
					]),
				);
				await using fixture = await createFixture({ sessions: { project: files } });
				const entries = await loadPiUsageEntries(fixture.getPath('sessions'));
				return entries.map((entry) => entry.sessionId).sort();
			}

			it('matches a branched path by entry ID and keeps new calls with identical tokens', async () => {
				expect(
					await journalCalls({
						parent: [header, root, { ...paid, id: 'sibling' }, paid],
						child: [{ type: 'title' }, fork, root, paid, { ...paid, id: 'new' }],
					}),
				).toEqual(['child', 'parent', 'parent']);
			});

			it('matches by position across generations without consuming the parent twice', async () => {
				const local = { ...call, timestamp: '2026-06-12T02:03:05.000Z' };
				const later = {
					...fork,
					id: 'third',
					timestamp: local.timestamp,
					parentSession: './child.jsonl',
				};
				expect(
					await journalCalls({
						parent: [header, call],
						child: [fork, call, local],
						grandchild: [later, call, local],
					}),
				).toEqual(['child', 'parent']);
			});

			it('requires the copied prefix to predate the fork and stop at the first difference', async () => {
				const later = { ...call, timestamp: '2026-06-12T02:03:05.000Z' };
				const tail = { ...call, message: { ...call.message, model: 'another' } };
				expect(
					await journalCalls({
						parent: [header, call, later, tail],
						child: [fork, call, later, tail],
					}),
				).toEqual(['child', 'child', 'parent', 'parent', 'parent']);
			});

			it('accepts a zeroed bill only through a known inheritance marker', async () => {
				const boundary = {
					type: 'custom',
					customType: 'tan-fork-boundary',
					id: 'mark',
					parentId: 'paid',
				};
				for (const [marker, expected] of [
					[undefined, 1],
					['paid', 1],
					['absent', 2],
				] as const) {
					const child = { ...fork, inheritedThroughEntryId: marker };
					expect(
						await journalCalls({
							parent: [header, root, paid],
							child: [child, root, zeroed, boundary],
						}),
					).toHaveLength(expected);
				}
			});

			it('uses the discarded-turn marker to identify a re-journalled assistant call', async () => {
				const replacement = {
					id: 'replacement',
					parentId: 'root',
					type: 'model_usage',
					purpose: 'discarded-turn',
					timestamp,
					model: paid.message.model,
					usage: paid.message.usage,
				};
				const marker = {
					type: 'branch_summary',
					id: 'marker',
					parentId: 'root',
					details: { kind: 'discarded-entry-branch', discardedEntryId: 'paid' },
				};
				expect(
					await journalCalls({
						parent: [header, root, replacement, marker],
						child: [fork, root, paid],
					}),
				).toEqual(['parent']);
				expect(
					await journalCalls({ parent: [header, root, replacement], child: [fork, root, paid] }),
				).toEqual(['child', 'parent']);
			});

			it('matches filled cost components without replacing the reported cost', async () => {
				const amount = 0.000125 + 0.00007000000000000001;
				const source = {
					...call,
					message: {
						...call.message,
						usage: { input: 10, cost: { input: 0.000125, output: 0.00007000000000000001 } },
					},
				};
				const copy = {
					...call,
					message: { ...call.message, usage: { input: 10, cost: { total: amount } } },
				};
				expect(await journalCalls({ parent: [header, source], child: [fork, copy] })).toEqual([
					'parent',
				]);
				expect(await journalCalls({ parent: [header, source], child: [fork, zeroed] })).toEqual([
					'child',
					'parent',
				]);
			});

			it('keeps unrelated usage on ambiguous, broken or circular ancestry', async () => {
				expect(
					await journalCalls({ parent: [header, call], other: [header], child: [fork, call] }),
				).toEqual(['child', 'parent']);
				for (const ref of ['fork', 'missing']) {
					expect(
						await journalCalls({
							parent: [{ ...header, parentSession: ref }, call],
							child: [fork, call],
						}),
					).toEqual(['child', 'parent']);
				}
				for (const link of [
					{ ...root, parentId: 'root' },
					{ ...root, parentId: 'missing' },
					{ ...root, id: 'paid' },
				]) {
					expect(
						await journalCalls({ parent: [header, root, paid], child: [fork, link, paid] }),
					).toEqual(['child', 'parent']);
				}
			});
		});

		it.skipIf(getPiAgentPaths().length === 0)(
			'loads local pi-agent usage data when the user has a sessions directory',
			async () => {
				const rows = await loadPiUsageEntries();

				expect(rows.length).toBeGreaterThan(0);
			},
		);
	});
}
