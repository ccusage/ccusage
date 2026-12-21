import type { GrokModelUsage, GrokUsageEntry, GrokWorkerData, GrokWorkerResponse } from './types.ts';
import path from 'node:path';
import process from 'node:process';
import { Worker, isMainThread, parentPort, workerData } from 'node:worker_threads';
import { readTextFile } from '@ccusage/internal/fs';
import { processJSONLFileByMarkers } from '@ccusage/internal/jsonl';
import { compareStrings } from '@ccusage/internal/sort';
import {
	collectIndexedFileWorkerResults,
	getDefaultWorkerThreadCount,
	getFileWorkerThreadCount,
	mapWithConcurrency,
} from '@ccusage/internal/workers';
import { Result } from '@praha/byethrow';
import { logger } from '../../logger.ts';
import { discoverGrokSessionFiles } from './paths.ts';

const GROK_JSONL_MARKERS = ['"turn_completed"'];
const COST_USD_TICKS_PER_USD = 1e10;

type SessionMeta = {
	sessionId: string;
	projectPath: string;
	defaultModel: string | undefined;
};

function asRecord(value: unknown): Record<string, unknown> | null {
	return value != null && typeof value === 'object' && !Array.isArray(value)
		? (value as Record<string, unknown>)
		: null;
}

function asNonEmptyString(value: unknown): string | undefined {
	if (typeof value !== 'string') {
		return undefined;
	}
	const trimmed = value.trim();
	return trimmed === '' ? undefined : trimmed;
}

function lenientU64(value: unknown): number {
	return typeof value === 'number' && Number.isFinite(value) && Number.isInteger(value) && value >= 0
		? value
		: 0;
}

function normalizeModelUsage(raw: Record<string, unknown>): GrokModelUsage {
	return {
		inputTokens: lenientU64(raw.inputTokens),
		outputTokens: lenientU64(raw.outputTokens),
		cacheReadTokens: lenientU64(raw.cachedReadTokens),
		cacheCreationTokens: lenientU64(raw.cacheCreationTokens),
		reasoningTokens: lenientU64(raw.reasoningTokens),
		costUsdTicks: lenientU64(raw.costUsdTicks),
	};
}

function decodeProjectPathSegment(value: string): string {
	try {
		return decodeURIComponent(value);
	} catch {
		return value;
	}
}

async function loadSessionMeta(updatesPath: string): Promise<SessionMeta> {
	const sessionDirectory = path.dirname(updatesPath);
	const sessionDirName = path.basename(sessionDirectory);
	const projectDirName = path.basename(path.dirname(sessionDirectory));
	let sessionId = sessionDirName === '' ? 'unknown' : sessionDirName;
	let projectPath =
		projectDirName === '' ? 'unknown' : decodeProjectPathSegment(projectDirName);
	let defaultModel: string | undefined;

	const summaryPath = path.join(sessionDirectory, 'summary.json');
	try {
		const parsed = JSON.parse(await readTextFile(summaryPath)) as unknown;
		const summary = asRecord(parsed);
		if (summary != null) {
			const info = asRecord(summary.info);
			const id = asNonEmptyString(info?.id);
			if (id != null) {
				sessionId = id;
			}
			const cwd = asNonEmptyString(info?.cwd) ?? asNonEmptyString(summary.git_root_dir);
			if (cwd != null) {
				projectPath = cwd;
			}
			defaultModel = asNonEmptyString(summary.current_model_id);
		}
	} catch (error) {
		const code =
			typeof error === 'object' && error != null && 'code' in error
				? (error as { code?: string }).code
				: undefined;
		if (code !== 'ENOENT') {
			logger.debug('Failed to read Grok session summary', summaryPath, error);
		}
	}

	return { sessionId, projectPath, defaultModel };
}

function valueAsTruncatedNumber(value: unknown): number | undefined {
	if (typeof value !== 'number' || !Number.isFinite(value)) {
		return undefined;
	}
	return Math.trunc(value);
}

function isInstantMillis(value: number): boolean {
	return Number.isFinite(value) && Math.abs(value) <= 8_640_000_000_000_000;
}

function resolveTimestampMs(
	envelopeTimestamp: unknown,
	meta: Record<string, unknown> | null,
): number | undefined {
	const agentMillis = valueAsTruncatedNumber(meta?.agentTimestampMs);
	if (agentMillis != null && agentMillis > 0 && isInstantMillis(agentMillis)) {
		return agentMillis;
	}
	const seconds = valueAsTruncatedNumber(envelopeTimestamp);
	if (seconds != null && seconds > 0) {
		const millis = seconds * 1000;
		if (Number.isSafeInteger(millis) && isInstantMillis(millis)) {
			return millis;
		}
	}
	return undefined;
}

function modelUsageRows(
	usage: Record<string, unknown>,
	defaultModel: string | undefined,
): Array<[string, GrokModelUsage]> | null {
	const rawModelUsage = usage.modelUsage;
	if (rawModelUsage != null) {
		const map = asRecord(rawModelUsage);
		if (map == null) {
			return null;
		}
		const keys = Object.keys(map);
		if (keys.length > 0) {
			keys.sort(compareStrings);
			const rows: Array<[string, GrokModelUsage]> = [];
			for (const key of keys) {
				const raw = asRecord(map[key]);
				if (raw == null) {
					return null;
				}
				rows.push([key, normalizeModelUsage(raw)]);
			}
			return rows;
		}
	}

	return [
		[
			defaultModel ?? 'unknown',
			{
				inputTokens: lenientU64(usage.inputTokens),
				outputTokens: lenientU64(usage.outputTokens),
				cacheReadTokens: lenientU64(usage.cachedReadTokens),
				cacheCreationTokens: lenientU64(usage.cacheCreationTokens),
				reasoningTokens: lenientU64(usage.reasoningTokens),
				costUsdTicks: lenientU64(usage.costUsdTicks),
			},
		],
	];
}

async function parseGrokSessionFile(file: string): Promise<GrokUsageEntry[]> {
	const meta = await loadSessionMeta(file);
	const entries: GrokUsageEntry[] = [];
	const seen = new Set<string>();

	const result = await Result.try({
		try: async () =>
			processJSONLFileByMarkers(
				file,
				GROK_JSONL_MARKERS,
				(line) => {
					const parseResult = parseJsonRecord(line);
					if (parseResult == null) {
						return;
					}
					const params = asRecord(parseResult.params);
					const update = asRecord(params?.update);
					if (update?.sessionUpdate !== 'turn_completed') {
						return;
					}
					const usage = asRecord(update.usage);
					if (usage == null) {
						return;
					}
					const rows = modelUsageRows(usage, meta.defaultModel);
					if (rows == null || rows.length === 0) {
						return;
					}

					const processed = rows
						.map(([model, modelUsage]) => {
							const cacheRead = Math.min(modelUsage.cacheReadTokens, modelUsage.inputTokens);
							const uncached = modelUsage.inputTokens - cacheRead;
							const cacheCreation = Math.min(modelUsage.cacheCreationTokens, uncached);
							const uncachedInput = uncached - cacheCreation;
							const totalTokens =
								uncachedInput +
								modelUsage.outputTokens +
								cacheCreation +
								cacheRead;
							return {
								model,
								modelUsage,
								uncachedInput,
								cacheRead,
								cacheCreation,
								totalTokens,
							};
						})
						.filter(
							(row) => row.totalTokens + row.modelUsage.reasoningTokens > 0,
						);
					if (processed.length === 0) {
						return;
					}

					const metaRecord = asRecord(params?._meta);
					const timestampMs = resolveTimestampMs(parseResult.timestamp, metaRecord);
					if (timestampMs == null) {
						return;
					}
					const sessionId = asNonEmptyString(params?.sessionId) ?? meta.sessionId;
					const eventId = asNonEmptyString(metaRecord?.eventId) ?? null;
					const timestamp = new Date(timestampMs).toISOString();

					for (const row of processed) {
						const dedupeKey =
							eventId != null
								? `event\0${eventId}\0${row.model}`
								: `content\0${sessionId}\0${timestampMs}\0${row.model}\0${row.uncachedInput}\0${row.modelUsage.outputTokens}\0${row.cacheRead}\0${row.cacheCreation}\0${row.modelUsage.reasoningTokens}`;
						if (seen.has(dedupeKey)) {
							continue;
						}
						seen.add(dedupeKey);
						const recordedCost =
							row.modelUsage.costUsdTicks > 0
								? row.modelUsage.costUsdTicks / COST_USD_TICKS_PER_USD
								: null;
						entries.push({
							timestamp,
							timestampMs,
							sessionId,
							projectPath: meta.projectPath,
							model: row.model,
							inputTokens: row.uncachedInput,
							outputTokens: row.modelUsage.outputTokens,
							cacheCreationTokens: row.cacheCreation,
							cacheReadTokens: row.cacheRead,
							totalTokens: row.totalTokens,
							reasoningTokens: row.modelUsage.reasoningTokens,
							recordedCost,
							eventId,
						});
					}
				},
				{ callbackMode: 'sync' },
			),
		catch: (error) => error,
	});
	if (Result.isFailure(result)) {
		logger.debug('Failed to read Grok session file', file, result.error);
	}
	return entries;
}

function parseJsonRecord(line: string): Record<string, unknown> | null {
	try {
		return asRecord(JSON.parse(line) as unknown);
	} catch {
		return null;
	}
}

function getGrokWorkerThreadCount(fileCount: number): number {
	return getFileWorkerThreadCount({
		itemCount: fileCount,
		isMainThread,
		moduleUrl: import.meta.url,
		envValue: process.env.CCUSAGE_JSONL_WORKER_THREADS,
		isTest: import.meta.vitest != null,
		preferMoreWorkers: true,
	});
}

async function collectWithGrokWorkers(files: string[]): Promise<GrokUsageEntry[][] | null> {
	const workerCount = getGrokWorkerThreadCount(files.length);
	return collectIndexedFileWorkerResults<string, GrokUsageEntry[], GrokWorkerData>({
		items: files,
		workerCount,
		moduleUrl: import.meta.url,
		errorMessage: 'ccusage grok worker exited with code {code}',
		createWorkerData: (items) =>
			({
				kind: 'ccusage:grok-worker',
				items,
			}) satisfies GrokWorkerData,
		createWorker: (_moduleUrl, workerData) =>
			new Worker(new URL('./worker.ts', import.meta.url), { workerData }),
	});
}

export async function loadGrokUsageEntries(): Promise<GrokUsageEntry[]> {
	const files = await discoverGrokSessionFiles();
	if (files.length === 0) {
		return [];
	}

	const fileResults =
		(await collectWithGrokWorkers(files)) ??
		(await mapWithConcurrency(
			files,
			getDefaultWorkerThreadCount(files.length),
			parseGrokSessionFile,
		));

	const seenEvents = new Set<string>();
	const entries: GrokUsageEntry[] = [];
	for (const fileEntries of fileResults) {
		for (const entry of fileEntries) {
			if (entry.eventId != null) {
				const eventKey = `${entry.eventId}\0${entry.model}`;
				if (seenEvents.has(eventKey)) {
					continue;
				}
				seenEvents.add(eventKey);
			}
			entries.push(entry);
		}
	}
	return entries.sort((a, b) => a.timestampMs - b.timestampMs);
}

async function runGrokWorker(data: GrokWorkerData): Promise<void> {
	const results: GrokWorkerResponse['results'] = [];
	for (const { index, item } of data.items) {
		results.push({ index, result: await parseGrokSessionFile(item) });
	}
	parentPort?.postMessage({ results } satisfies GrokWorkerResponse);
}

if (!isMainThread && asRecord(workerData)?.kind === 'ccusage:grok-worker') {
	void runGrokWorker(workerData as GrokWorkerData).catch(() => {
		process.exit(1);
	});
}
