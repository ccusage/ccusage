import path from 'node:path';
import { isRecord, nonEmptyString } from '@ccusage/internal/json-values';
import { parseTsTimestamp } from '@ccusage/internal/timestamp';

export type PiUsageCarrier =
	| 'assistant'
	| 'toolResult'
	| 'compaction'
	| 'branch_summary'
	| 'usage'
	| 'model_usage';

export type PiUsageEntry = {
	project: string;
	sessionId: string;
	timestamp: string;
	timestampMs: number;
	model: string | undefined;
	inputTokens: number;
	outputTokens: number;
	cacheCreationTokens: number;
	cacheReadTokens: number;
	cost: number | undefined;
	tokenTotal: number;
	carrier: PiUsageCarrier;
	entryId: string | undefined;
	filledCost?: number;
};

function tokenCount(value: unknown): number {
	return typeof value === 'number' && Number.isInteger(value) && value >= 0 ? value : 0;
}

function costTotal(value: unknown): number | undefined {
	if (!isRecord(value)) {
		return undefined;
	}
	const total = value.total;
	return typeof total === 'number' && Number.isFinite(total) ? total : undefined;
}

function usageCarrier(
	type: string | undefined,
	role: string | undefined,
): PiUsageCarrier | undefined {
	if (type == null || type === 'message') {
		return role === 'assistant' || role === 'toolResult' ? role : undefined;
	}
	switch (type) {
		case 'usage':
		case 'model_usage':
		case 'compaction':
		case 'branch_summary':
			return type;
		default:
			return undefined;
	}
}

function costComponent(value: unknown): number {
	return typeof value === 'number' && Number.isFinite(value) ? value : 0;
}

function filledAssistantCost(cost: unknown): number | undefined {
	if (!isRecord(cost)) return 0;
	if (cost.total != null) return;
	return (
		costComponent(cost.input) +
		costComponent(cost.output) +
		costComponent(cost.cacheRead) +
		costComponent(cost.cacheWrite)
	);
}

export function parsePiAgentRecord(
	value: unknown,
	project: string,
	sessionId: string,
	withHistory: boolean,
): PiUsageEntry | null {
	if (!isRecord(value)) {
		return null;
	}
	const rawMessage = value.message;
	if (rawMessage != null && !isRecord(rawMessage)) {
		return null;
	}
	const type = nonEmptyString(value.type);
	const role = rawMessage != null ? nonEmptyString(rawMessage.role) : undefined;
	const carrier = usageCarrier(type, role);
	if (carrier == null) {
		return null;
	}

	const source = carrier === 'assistant' || carrier === 'toolResult' ? rawMessage : value;
	if (source == null) return null;
	const fill = withHistory && carrier === 'assistant';
	const rawUsage = fill && !('usage' in source) ? {} : source.usage;
	if (!isRecord(rawUsage)) return null;

	const timestamp = nonEmptyString(value.timestamp);
	if (timestamp == null) return null;
	const timestampMs = parseTsTimestamp(timestamp);
	if (timestampMs == null) {
		return null;
	}

	const inputTokens = tokenCount(rawUsage.input);
	const outputTokens = tokenCount(rawUsage.output);
	const cacheCreationTokens = tokenCount(rawUsage.cacheWrite);
	const cacheReadTokens = tokenCount(rawUsage.cacheRead);
	const totalTokens = tokenCount(rawUsage.totalTokens);
	const summedTokens = inputTokens + outputTokens + cacheCreationTokens + cacheReadTokens;
	const parsed: PiUsageEntry = {
		project,
		sessionId,
		timestamp,
		timestampMs,
		model: nonEmptyString(source.model),
		inputTokens,
		outputTokens,
		cacheCreationTokens,
		cacheReadTokens,
		cost: costTotal(rawUsage.cost),
		tokenTotal: Math.max(summedTokens, totalTokens),
		carrier,
		entryId: nonEmptyString(value.id),
	};
	if (fill && parsed.cost == null) {
		// NOTE(2026-12-21): omp normalises missing usage and cost totals when copying a turn. Only replay matching should see the filled total.
		parsed.filledCost = filledAssistantCost(rawUsage.cost);
	}
	return parsed;
}

export function extractPiAgentSessionId(filePath: string): string {
	const filename = path.basename(filePath, '.jsonl');
	const index = filename.indexOf('_');
	return index === -1 ? filename : filename.slice(index + 1);
}

export function extractPiAgentProject(filePath: string, storeRoot: string): string {
	const relative = path.relative(storeRoot, path.dirname(filePath));
	if (
		relative === '' ||
		relative === '.' ||
		relative === '..' ||
		relative.startsWith(`..${path.sep}`) ||
		path.isAbsolute(relative)
	) {
		return 'unknown';
	}
	const separatorIndex = relative.indexOf(path.sep);
	return separatorIndex === -1 ? relative : relative.slice(0, separatorIndex);
}
