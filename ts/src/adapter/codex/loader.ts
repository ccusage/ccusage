import type { CodexUsageSource } from './paths.ts';
import type { DedupedCodexUsage } from './dedupe.ts';
import type { ForkReplayInput } from './parser.ts';
import type { TokenUsageEvent } from './types.ts';
import type {
	IndexedWorkerData,
	IndexedWorkerResultsMessage,
} from '@ccusage/internal/workers';
import process from 'node:process';
import { Worker, isMainThread, parentPort, workerData } from 'node:worker_threads';
import {
	collectIndexedFileWorkerResults,
	getDefaultWorkerThreadCount,
	getFileWorkerThreadCount,
	mapWithConcurrency,
} from '@ccusage/internal/workers';
import { collectCodexUsageFileGroups } from './paths.ts';
import { CodexDedupe, createProvenance } from './dedupe.ts';
import { parseCodexSessionFile } from './parser.ts';
import { buildReplayPlan, probeFileMetadata, type CodexFile } from './replay.ts';

export type CodexFileParseTask = {
	sessionsDir: string;
	filePath: string;
	forkReplay?: ForkReplayInput;
};

type CodexWorkerData = IndexedWorkerData<'ccusage:codex-worker', CodexFileParseTask>;

type CodexWorkerResponse = IndexedWorkerResultsMessage<TokenUsageEvent[]>;

async function parseCodexTask(task: CodexFileParseTask): Promise<TokenUsageEvent[]> {
	try {
		const parsed = await parseCodexSessionFile({
			sessionsDir: task.sessionsDir,
			filePath: task.filePath,
			...(task.forkReplay != null ? { forkReplay: task.forkReplay } : {}),
		});
		return parsed.events;
	} catch {
		return [];
	}
}

async function collectWithCodexWorkers(
	tasks: CodexFileParseTask[],
): Promise<TokenUsageEvent[][] | null> {
	const workerCount = getFileWorkerThreadCount({
		itemCount: tasks.length,
		isMainThread,
		moduleUrl: import.meta.url,
		envValue: process.env.CCUSAGE_JSONL_WORKER_THREADS,
		isTest: import.meta.vitest != null,
		minItems: 4,
		maxWorkers: 9,
		preferMoreWorkers: true,
	});
	if (workerCount === 0) {
		return null;
	}
	return collectIndexedFileWorkerResults<CodexFileParseTask, TokenUsageEvent[], CodexWorkerData>(
		{
			items: tasks,
			workerCount,
			moduleUrl: import.meta.url,
			errorMessage: 'ccusage codex worker exited with code {code}',
			createWorkerData: (items) => ({ kind: 'ccusage:codex-worker', items }),
			createWorker: (_moduleUrl, workerData) =>
				new Worker(new URL('./worker.ts', import.meta.url), { workerData }),
		},
	);
}

export async function loadCodexDedupedUsage(): Promise<DedupedCodexUsage[]> {
	const groups = await collectCodexUsageFileGroups();
	const files: CodexFile[] = [];
	for (const group of groups) {
		const source: CodexUsageSource = group.source;
		for (const filePath of group.files) {
			files.push({ source, path: filePath, index: files.length });
		}
	}
	if (files.length === 0) {
		return [];
	}

	const metadataByPath = await probeFileMetadata(files);
	const plan = await buildReplayPlan(files, metadataByPath);
	const tasks = files.map<CodexFileParseTask>((file) => {
		const forkReplay = plan.forkReplay(file.path);
		return {
			sessionsDir: file.source.dir,
			filePath: file.path,
			...(forkReplay != null ? { forkReplay } : {}),
		};
	});
	const results =
		(await collectWithCodexWorkers(tasks)) ??
		(await mapWithConcurrency(tasks, Math.max(1, getDefaultWorkerThreadCount(tasks.length)), parseCodexTask));

	const dedupe = new CodexDedupe();
	dedupe.recordLineageEdges(plan.lineageEdges);
	for (let index = 0; index < files.length; index++) {
		const file = files[index]!;
		const provenance = createProvenance(file.index, 0);
		const events = results[index]!;
		for (const event of events) {
			if (plan.isReplayedCompaction(file.path, event.responseId)) {
				continue;
			}
			dedupe.record(event, provenance);
		}
		const metadata = metadataByPath.get(file.path);
		if (metadata != null) {
			dedupe.recordLineage(provenance, metadata);
		}
	}
	return dedupe.intoUsage();
}

async function runCodexWorker(data: CodexWorkerData): Promise<void> {
	const results: CodexWorkerResponse['results'] = [];
	for (const { index, item } of data.items) {
		results.push({ index, result: await parseCodexTask(item) });
	}
	parentPort?.postMessage({ results } satisfies CodexWorkerResponse);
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
