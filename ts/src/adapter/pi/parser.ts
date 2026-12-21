import type { IndexedWorkerData, IndexedWorkerResultsMessage } from '@ccusage/internal/workers';
import type { PiUsageEntry } from './schema.ts';
import process from 'node:process';
import { Worker, isMainThread, parentPort, workerData } from 'node:worker_threads';
import { collectFilesRecursive } from '@ccusage/internal/fs';
import { compareStrings } from '@ccusage/internal/sort';
import { processJSONLValues } from '@ccusage/internal/jsonl-blocks';
import {
	collectIndexedFileWorkerResults,
	getDefaultWorkerThreadCount,
	getFileWorkerThreadCount,
	mapWithConcurrency,
} from '@ccusage/internal/workers';
import { Result } from '@praha/byethrow';
import { getTotalTokens } from '../../token-utils.ts';
import { PI_SUBAGENT_ARTIFACTS_DIRECTORY, getPiAgentPaths } from './paths.ts';
import { extractPiAgentProject, extractPiAgentSessionId, parsePiAgentRecord } from './schema.ts';

type PiFileItem = {
	filePath: string;
	storeRoot: string;
};

type PiWorkerData = IndexedWorkerData<'ccusage:pi-usage-worker', PiFileItem>;

type PiWorkerResponse = IndexedWorkerResultsMessage<PiUsageEntry[]>;

async function globPiAgentFiles(paths: string[]): Promise<PiFileItem[]> {
	const allFiles: PiFileItem[] = [];
	const seen = paths.length > 1 ? new Set<string>() : undefined;
	for (const storeRoot of paths) {
		const files = await collectFilesRecursive(storeRoot, {
			extension: '.jsonl',
			excludeDirectory: PI_SUBAGENT_ARTIFACTS_DIRECTORY,
		});
		for (const filePath of files) {
			// A nested root would otherwise give the same journal a second project identity.
			if (seen?.has(filePath)) continue;
			seen?.add(filePath);
			allFiles.push({ filePath, storeRoot });
		}
	}
	return allFiles;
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

async function parsePiAgentFile({ filePath, storeRoot }: PiFileItem): Promise<PiUsageEntry[]> {
	const project = extractPiAgentProject(filePath, storeRoot);
	const sessionId = extractPiAgentSessionId(filePath);
	const entries: PiUsageEntry[] = [];
	const result = await Result.try({
		try: async () =>
			processJSONLValues(filePath, '"usage"', (value) => {
				const parsed = parsePiAgentRecord(value);
				if (parsed == null) {
					return;
				}

				entries.push({
					...parsed,
					project,
					sessionId,
				});
			}),
		catch: (error) => error,
	});
	return Result.isFailure(result) ? [] : entries;
}

async function collectWithPiWorkers(files: PiFileItem[]): Promise<PiUsageEntry[][] | null> {
	const workerCount = getJSONLWorkerThreadCount(files.length);
	return collectIndexedFileWorkerResults<PiFileItem, PiUsageEntry[], PiWorkerData>({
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
type CostForIdentity = (entry: PiUsageEntry) => number | undefined | Promise<number | undefined>;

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
	files: PiUsageEntry[][],
	costOf: CostForIdentity,
): Promise<PiUsageEntry[]> {
	const records: JournalRecord[] = [];
	for (const [file, entries] of files.entries()) {
		for (const entry of entries) records.push({ entry, file });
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
		const output = entry.outputTokens || entry.tokenTotal - getTotalTokens(entry);
		const key = JSON.stringify([
			entry.carrier,
			entry.inputTokens,
			output,
			entry.cacheCreationTokens,
			entry.cacheReadTokens,
			entry.tokenTotal,
			(await costOf(entry)) ?? 0,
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
): Promise<PiUsageEntry[]> {
	const piPaths = getPiAgentPaths(piPath);
	if (piPaths.length === 0) {
		return [];
	}

	const files = await globPiAgentFiles(piPaths);
	if (files.length === 0) {
		return [];
	}

	const fileResults =
		(await collectWithPiWorkers(files)) ??
		(await mapWithConcurrency(files, getDefaultWorkerThreadCount(files.length), parsePiAgentFile));
	return dedupePiEntries(fileResults, costOf);
}

async function runPiUsageWorker(data: PiWorkerData): Promise<void> {
	const results: PiWorkerResponse['results'] = [];
	for (const { index, item } of data.items) {
		results.push({
			index,
			result: await parsePiAgentFile(item),
		});
	}
	parentPort?.postMessage({ results } satisfies PiWorkerResponse);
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

		it.skipIf(getPiAgentPaths().length === 0)(
			'loads local pi-agent usage data when the user has a sessions directory',
			async () => {
				const rows = await loadPiUsageEntries();

				expect(rows.length).toBeGreaterThan(0);
			},
		);
	});
}
