import type { DedupedCodexUsage } from './dedupe.ts';
import type { ParseSessionFileResult } from './parser.ts';
import type { IndexedWorkerData, IndexedWorkerResultsMessage } from '@ccusage/internal/workers';
import process from 'node:process';
import { Worker, isMainThread, parentPort, workerData } from 'node:worker_threads';
import {
	collectIndexedFileWorkerResults,
	getDefaultWorkerThreadCount,
	getFileWorkerThreadCount,
	mapWithConcurrency,
} from '@ccusage/internal/workers';
import { collectCodexUsageFileGroups } from './paths.ts';
import { CodexDedupe, createProvenance, tierBit } from './dedupe.ts';
import { configuredServiceTier } from './pricing.ts';
import { parseCodexSessionFile } from './parser.ts';
import { createReplayFilter } from './replay.ts';

type CodexFileParseTask = {
	sessionsDir: string;
	filePath: string;
};

type CodexWorkerData = IndexedWorkerData<'ccusage:codex-worker', CodexFileParseTask>;

type CodexWorkerResponse = IndexedWorkerResultsMessage<ParseSessionFileResult>;

async function parseCodexTask(task: CodexFileParseTask): Promise<ParseSessionFileResult> {
	try {
		return await parseCodexSessionFile(task);
	} catch {
		return { events: [] };
	}
}

async function collectWithCodexWorkers(
	tasks: CodexFileParseTask[],
): Promise<ParseSessionFileResult[] | null> {
	const workerCount = getFileWorkerThreadCount({
		itemCount: tasks.length,
		isMainThread,
		envValue: process.env.CCUSAGE_JSONL_WORKER_THREADS,
		isTest: import.meta.vitest != null,
		minItems: 4,
		preferMoreWorkers: true,
	});
	if (workerCount === 0) {
		return null;
	}
	return collectIndexedFileWorkerResults<
		CodexFileParseTask,
		ParseSessionFileResult,
		CodexWorkerData
	>({
		items: tasks,
		workerCount,
		minBytesPerWorker:
			process.env.CCUSAGE_JSONL_WORKER_THREADS == null ? 3 * 1024 * 1024 : undefined,
		errorMessage: 'ccusage codex worker exited with code {code}',
		createWorkerData: (items) => ({ kind: 'ccusage:codex-worker', items }),
		createWorker: (workerData) =>
			new Worker(new URL('./worker.ts', import.meta.url), { workerData }),
	});
}

export async function loadCodexDedupedUsage(
	useConfiguredTiers = true,
): Promise<DedupedCodexUsage[]> {
	const groups = await collectCodexUsageFileGroups();
	const tasks = groups.flatMap(({ source, files }) =>
		files.map((filePath) => ({ sessionsDir: source.dir, filePath })),
	);
	if (tasks.length === 0) {
		return [];
	}

	const homes = new Map<string, string>();
	if (useConfiguredTiers) {
		for (const { source, files } of groups) {
			if (files.length > 0) homes.set(source.dir, source.dedupeScope);
		}
	}
	const readSessions = async () =>
		(await collectWithCodexWorkers(tasks)) ??
		mapWithConcurrency(tasks, getDefaultWorkerThreadCount(tasks.length), parseCodexTask);
	const [sessions, configured] = await Promise.all([
		readSessions(),
		Promise.all(
			Array.from(
				new Set(homes.values()),
				async (home) => [home, tierBit(await configuredServiceTier(home))] as const,
			),
		),
	]);
	const tiers = new Map(configured);
	const filterReplay = createReplayFilter(sessions);
	const dedupe = new CodexDedupe();
	for (const [index, session] of sessions.entries()) {
		const home = homes.get(tasks[index]!.sessionsDir);
		const provenance = createProvenance(index, home == null ? undefined : tiers.get(home));
		for (const event of filterReplay(session)) {
			dedupe.record(event, provenance);
		}
		if (session.metadata != null) {
			dedupe.recordLineage(provenance, session.metadata);
		}
	}
	return dedupe.intoUsage();
}

async function runCodexWorker(data: CodexWorkerData): Promise<void> {
	// Keep parsed events moving to the parent while other rollouts are still decompressing.
	const maxEventsPerMessage = 4096;
	let results: CodexWorkerResponse['results'] = [];
	let count = 0;
	for (const { index, item } of data.items) {
		const result = await parseCodexTask(item);
		results.push({ index, result });
		count += result.events.length;
		if (count >= maxEventsPerMessage) {
			parentPort?.postMessage({ results } satisfies CodexWorkerResponse);
			results = [];
			count = 0;
		}
	}
	if (results.length > 0) parentPort?.postMessage({ results } satisfies CodexWorkerResponse);
}

function isCodexWorkerData(value: unknown): value is CodexWorkerData {
	return (
		value != null &&
		typeof value === 'object' &&
		'kind' in value &&
		value.kind === 'ccusage:codex-worker'
	);
}

if (!isMainThread && isCodexWorkerData(workerData)) {
	void runCodexWorker(workerData).catch(() => {
		process.exit(1);
	});
}
