import type { CodexModelUsage, CodexUsageBucket } from './types.ts';

export type CodexUsageInput = {
	inputTokens: number;
	cachedInputTokens: number;
	cacheCreationTokens?: number;
	outputTokens: number;
	reasoningOutputTokens: number;
	totalTokens: number;
};

export function addCodexUsage(
	target: CodexUsageBucket,
	event: CodexUsageInput,
	longContext: boolean,
): void {
	accumulate(target, event);
	if (longContext) accumulate((target.longContext ??= createCodexUsage()), event);
}

function accumulate(target: CodexModelUsage, event: CodexUsageInput): void {
	target.inputTokens += event.inputTokens;
	target.cachedInputTokens += event.cachedInputTokens;
	target.cacheCreationTokens = (target.cacheCreationTokens ?? 0) + (event.cacheCreationTokens ?? 0);
	target.outputTokens += event.outputTokens;
	target.reasoningOutputTokens += event.reasoningOutputTokens;
	target.totalTokens += event.totalTokens;
}

export function createCodexUsage(): CodexModelUsage {
	return {
		inputTokens: 0,
		cachedInputTokens: 0,
		cacheCreationTokens: 0,
		outputTokens: 0,
		reasoningOutputTokens: 0,
		totalTokens: 0,
		isFallback: false,
	};
}
