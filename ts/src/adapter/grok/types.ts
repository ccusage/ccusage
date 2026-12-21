import type { IndexedWorkerData, IndexedWorkerResultsMessage } from '@ccusage/internal/workers';

export type GrokModelUsage = {
	inputTokens: number;
	outputTokens: number;
	cacheReadTokens: number;
	cacheCreationTokens: number;
	reasoningTokens: number;
	costUsdTicks: number;
};

export type GrokUsageEntry = {
	timestamp: string;
	timestampMs: number;
	sessionId: string;
	projectPath: string;
	model: string;
	inputTokens: number;
	outputTokens: number;
	cacheCreationTokens: number;
	cacheReadTokens: number;
	totalTokens: number;
	reasoningTokens: number;
	recordedCost: number | null;
	eventId: string | null;
};

export type GrokWorkerData = IndexedWorkerData<'ccusage:grok-worker', string>;

export type GrokWorkerResponse = IndexedWorkerResultsMessage<GrokUsageEntry[]>;
