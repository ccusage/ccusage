import type { AgentUsageRow } from '../types.ts';

export type RawUsage = {
	input_tokens: number;
	cached_input_tokens: number;
	cache_creation_tokens: number;
	output_tokens: number;
	reasoning_output_tokens: number;
	total_tokens: number;
};

export type ParsedTokenCountLine = {
	timestamp: string;
	lastUsage: RawUsage | null;
	totalUsage: RawUsage | null;
	model: string | undefined;
};

export type CodexServiceTier = 'standard' | 'fast' | 'flex' | 'ultrafast';

export type TokenUsageEvent = {
	timestampMs: number;
	lastActivity: string;
	sessionId: string;
	model: string;
	responseId?: string;
	recordResponseId?: string;
	serviceTier?: CodexServiceTier;
	isFallbackModel?: boolean;
	inputTokens: number;
	cachedInputTokens: number;
	cacheCreationTokens?: number;
	outputTokens: number;
	reasoningOutputTokens: number;
	totalTokens: number;
};

export type CodexModelUsage = {
	inputTokens: number;
	cachedInputTokens: number;
	cacheCreationTokens?: number;
	outputTokens: number;
	reasoningOutputTokens: number;
	totalTokens: number;
	isFallback?: boolean;
};

export type CodexUsageBucket = CodexModelUsage & { longContext?: CodexModelUsage };
export type CodexPricedUsage = CodexUsageBucket & { tiers?: Map<number, CodexUsageBucket> };

export type CodexGroup = {
	row: AgentUsageRow;
	models: Map<string, CodexPricedUsage>;
	reasoningOutputTokens: number;
	lastActivity: string;
};

export type CodexSpeed = 'auto' | 'standard' | 'fast' | 'flex';

export type CodexReportRow =
	| {
			date: string;
			inputTokens: number;
			cachedInputTokens: number;
			cacheCreationTokens?: number;
			outputTokens: number;
			reasoningOutputTokens: number;
			totalTokens: number;
			costUSD: number;
			models: Record<string, CodexModelUsage>;
	  }
	| {
			month: string;
			inputTokens: number;
			cachedInputTokens: number;
			cacheCreationTokens?: number;
			outputTokens: number;
			reasoningOutputTokens: number;
			totalTokens: number;
			costUSD: number;
			models: Record<string, CodexModelUsage>;
	  }
	| {
			sessionId: string;
			lastActivity: string;
			sessionFile: string;
			directory: string;
			inputTokens: number;
			cachedInputTokens: number;
			cacheCreationTokens?: number;
			outputTokens: number;
			reasoningOutputTokens: number;
			totalTokens: number;
			costUSD: number;
			models: Record<string, CodexModelUsage>;
	  };
