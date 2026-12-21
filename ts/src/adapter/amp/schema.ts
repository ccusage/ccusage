import type { JsonObject } from '@ccusage/internal/json-values';
import { isRecord, nonEmptyString } from '@ccusage/internal/json-values';
import { parseTsTimestamp } from '@ccusage/internal/timestamp';

export type AmpUsageEvent = {
	timestamp: string;
	threadId: string;
	model: string;
	credits?: number;
	inputTokens: number;
	outputTokens: number;
	cacheCreationInputTokens: number;
	cacheReadInputTokens: number;
	totalTokens: number;
};

function timestamp(value: unknown): string | undefined {
	const text = nonEmptyString(value);
	return text != null && parseTsTimestamp(text) != null ? text : undefined;
}

function tokens(value: unknown): number {
	return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : 0;
}

function cacheByMessage(messages: readonly unknown[]): Map<number, JsonObject | undefined> {
	const cache = new Map<number, JsonObject | undefined>();
	for (const message of messages) {
		if (!isRecord(message) || message.role !== 'assistant') continue;
		const id = message.messageId;
		if (typeof id === 'number' && Number.isSafeInteger(id)) {
			// Ledger IDs are numeric. A later message with no usage also replaces an earlier copy.
			cache.set(id, isRecord(message.usage) ? message.usage : undefined);
		}
	}
	return cache;
}

export function parseAmpThread(value: unknown): AmpUsageEvent[] {
	if (!isRecord(value)) return [];
	const threadId = nonEmptyString(value.id);
	if (threadId == null) return [];
	const messages: unknown[] = Array.isArray(value.messages) ? value.messages : [];
	const ledger = isRecord(value.usageLedger) ? value.usageLedger.events : undefined;
	// An empty ledger is authoritative. Only threads without events use message-level usage.
	const events: unknown[] | undefined = Array.isArray(ledger) ? ledger : undefined;
	const cache = events == null ? undefined : cacheByMessage(messages);
	const result: AmpUsageEvent[] = [];
	for (const row of events ?? messages) {
		if (!isRecord(row)) continue;
		let record: JsonObject;
		let cacheUsage: JsonObject | undefined;
		let inputTokens: number;
		let outputTokens: number;
		let total: number;
		if (cache != null) {
			if (!isRecord(row.tokens)) continue;
			record = row;
			cacheUsage = typeof row.toMessageId === 'number' ? cache.get(row.toMessageId) : undefined;
			inputTokens = tokens(row.tokens.input);
			outputTokens = tokens(row.tokens.output);
			total = tokens(row.tokens.total);
		} else {
			if (row.role !== 'assistant' || !isRecord(row.usage)) continue;
			record = row.usage;
			cacheUsage = record;
			inputTokens = tokens(record.inputTokens);
			outputTokens = tokens(record.outputTokens);
			total = tokens(record.totalTokens);
		}
		const cacheCreationInputTokens = tokens(cacheUsage?.cacheCreationInputTokens);
		const cacheReadInputTokens = tokens(cacheUsage?.cacheReadInputTokens);
		const totalTokens = Math.max(
			total,
			inputTokens + outputTokens + cacheCreationInputTokens + cacheReadInputTokens,
		);
		if (totalTokens === 0) continue;
		const model = nonEmptyString(record.model) ?? nonEmptyString(row.model);
		const time = timestamp(record.timestamp) ?? timestamp(row.timestamp);
		if (model == null || time == null) continue;
		const credits = record.credits;
		result.push({
			threadId,
			model,
			timestamp: time,
			...(typeof credits === 'number' && Number.isFinite(credits) ? { credits } : {}),
			inputTokens,
			outputTokens,
			cacheCreationInputTokens,
			cacheReadInputTokens,
			totalTokens,
		});
	}
	return result;
}
