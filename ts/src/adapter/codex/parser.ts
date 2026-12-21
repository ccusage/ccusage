import type { CodexServiceTier, ParsedTokenCountLine, RawUsage, TokenUsageEvent } from './types.ts';
import { statSync } from 'node:fs';
import path from 'node:path';
import { parseTsTimestamp } from '@ccusage/internal/timestamp';
import { visitRolloutValues } from './reader.ts';

export { parseTsTimestamp } from '@ccusage/internal/timestamp';

const LEGACY_FALLBACK_MODEL = 'gpt-5';

type TimestampValue =
	| { kind: 'string'; value: string }
	| { kind: 'number'; value: number }
	| { kind: 'invalid' };

type UsageCandidate =
	| { kind: 'missing' }
	| { kind: 'malformed' }
	| { kind: 'decoded'; usage: RawUsage };

export type SessionMetadata = {
	sessionId?: string;
	parentId?: string;
	lineageParentId?: string;
	timestampMs?: number;
	spawned: boolean;
};

export type ParseSessionFileResult = {
	events: TokenUsageEvent[];
	metadata?: SessionMetadata;
	boundary?: { end: number; copiedStart?: number };
	compactions?: Map<string, number>;
};

function asObject(value: unknown): Record<string, unknown> | undefined {
	return value != null && typeof value === 'object' && !Array.isArray(value)
		? (value as Record<string, unknown>)
		: undefined;
}

function lossyString(value: unknown): string | undefined {
	return typeof value === 'string' ? value : undefined;
}

function nonEmptyTrimmed(value: string | undefined): string | undefined {
	if (value == null) {
		return undefined;
	}
	const trimmed = value.trim();
	return trimmed === '' ? undefined : trimmed;
}

function modelFromParts(parts: Record<string, unknown> | undefined): string | undefined {
	if (parts == null) {
		return undefined;
	}
	const metadata = asObject(parts.metadata);
	return (
		nonEmptyTrimmed(lossyString(parts.model)) ??
		nonEmptyTrimmed(lossyString(parts.model_name)) ??
		nonEmptyTrimmed(lossyString(metadata?.model))
	);
}

function modelFromPayload(payload: Record<string, unknown> | undefined): string | undefined {
	return modelFromParts(payload);
}

function modelFromInfo(info: Record<string, unknown> | undefined): string | undefined {
	return modelFromParts(info);
}

function modelFromResultFields(fields: Record<string, unknown> | undefined): string | undefined {
	return modelFromParts(fields);
}

function modelFromEntry(entry: Record<string, unknown>): string | undefined {
	return modelFromParts(entry);
}

function parseUsageFields(object: Record<string, unknown>): { usage: RawUsage; invalid: boolean } {
	let invalid = false;

	const readNumber = (value: unknown): number | undefined => {
		if (value == null) {
			return undefined;
		}
		if (typeof value === 'number') {
			return Number.isInteger(value) && value >= 0 ? value : undefined;
		}
		if (typeof value === 'string') {
			const trimmed = value.trim();
			if (!/^\d+$/.test(trimmed)) {
				return undefined;
			}
			const parsed = Number(trimmed);
			return Number.isFinite(parsed) ? parsed : undefined;
		}
		if (typeof value === 'object') {
			invalid = true;
		}
		return undefined;
	};

	const inputTokens = readNumber(object.input_tokens);
	const promptTokens = readNumber(object.prompt_tokens);
	const input = readNumber(object.input);
	const cachedInputTokens = readNumber(object.cached_input_tokens);
	const cacheReadInputTokens = readNumber(object.cache_read_input_tokens);
	const cacheCreationInputTokens = readNumber(object.cache_creation_input_tokens);
	const cacheWriteInputTokens = readNumber(object.cache_write_input_tokens);
	const cachedTokens = readNumber(object.cached_tokens);
	const outputTokens = readNumber(object.output_tokens);
	const completionTokens = readNumber(object.completion_tokens);
	const output = readNumber(object.output);
	const reasoningOutputTokens = readNumber(object.reasoning_output_tokens);
	const reasoningTokens = readNumber(object.reasoning_tokens);
	const totalTokens = readNumber(object.total_tokens);

	const inputValue = inputTokens ?? promptTokens ?? input ?? 0;
	const outputValue = outputTokens ?? completionTokens ?? output ?? 0;
	const reasoningValue = reasoningOutputTokens ?? reasoningTokens ?? 0;
	const cachedInput = Math.min(
		cachedInputTokens ?? cacheReadInputTokens ?? cachedTokens ?? 0,
		inputValue,
	);
	const cacheCreation = Math.min(
		cacheWriteInputTokens ?? cacheCreationInputTokens ?? 0,
		Math.max(inputValue - cachedInput, 0),
	);
	const totalValue =
		totalTokens != null && totalTokens > 0 ? totalTokens : inputValue + outputValue;
	return {
		invalid,
		usage: {
			input_tokens: inputValue,
			cached_input_tokens: cachedInput,
			cache_creation_tokens: cacheCreation,
			output_tokens: outputValue,
			reasoning_output_tokens: reasoningValue,
			total_tokens: totalValue,
		},
	};
}

function parseUsageCandidateTop(value: unknown): UsageCandidate {
	if (value == null) {
		return { kind: 'missing' };
	}
	const object = asObject(value);
	if (object == null) {
		return { kind: 'malformed' };
	}
	const parsed = parseUsageFields(object);
	return parsed.invalid ? { kind: 'malformed' } : { kind: 'decoded', usage: parsed.usage };
}

function parseUsageCandidateLossyRaw(value: unknown): UsageCandidate {
	if (value == null) {
		return { kind: 'missing' };
	}
	const object = asObject(value);
	if (object == null) {
		return { kind: 'missing' };
	}
	const parsed = parseUsageFields(object);
	return parsed.invalid ? { kind: 'malformed' } : { kind: 'decoded', usage: parsed.usage };
}

function normalizeRawUsage(usage: RawUsage): RawUsage {
	const cached = Math.min(usage.cached_input_tokens, usage.input_tokens);
	const cacheCreation = Math.min(
		usage.cache_creation_tokens,
		Math.max(usage.input_tokens - cached, 0),
	);
	return {
		...usage,
		cached_input_tokens: cached,
		cache_creation_tokens: cacheCreation,
	};
}

function subtractRawUsage(current: RawUsage, previous: RawUsage | null): RawUsage {
	return normalizeRawUsage({
		input_tokens: Math.max(current.input_tokens - (previous?.input_tokens ?? 0), 0),
		cached_input_tokens: Math.max(
			current.cached_input_tokens - (previous?.cached_input_tokens ?? 0),
			0,
		),
		cache_creation_tokens: Math.max(
			current.cache_creation_tokens - (previous?.cache_creation_tokens ?? 0),
			0,
		),
		output_tokens: Math.max(current.output_tokens - (previous?.output_tokens ?? 0), 0),
		reasoning_output_tokens: Math.max(
			current.reasoning_output_tokens - (previous?.reasoning_output_tokens ?? 0),
			0,
		),
		total_tokens: Math.max(current.total_tokens - (previous?.total_tokens ?? 0), 0),
	});
}

export function rawUsageEqual(
	left: RawUsage | null | undefined,
	right: RawUsage | null | undefined,
): boolean {
	if (left == null || right == null) {
		return false;
	}
	return (
		left.input_tokens === right.input_tokens &&
		left.cached_input_tokens === right.cached_input_tokens &&
		left.cache_creation_tokens === right.cache_creation_tokens &&
		left.output_tokens === right.output_tokens &&
		left.reasoning_output_tokens === right.reasoning_output_tokens &&
		left.total_tokens === right.total_tokens
	);
}

export function rawUsageIsEmpty(usage: RawUsage): boolean {
	return (
		usage.input_tokens === 0 &&
		usage.cached_input_tokens === 0 &&
		usage.cache_creation_tokens === 0 &&
		usage.output_tokens === 0 &&
		usage.reasoning_output_tokens === 0
	);
}

function rawUsageKey(usage: RawUsage): string {
	return `${usage.input_tokens},${usage.cached_input_tokens},${usage.cache_creation_tokens},${usage.output_tokens},${usage.reasoning_output_tokens},${usage.total_tokens}`;
}

export function parseCodexTimestampValue(value: unknown): TimestampValue | undefined {
	if (value === undefined || value === null) {
		return undefined;
	}
	if (typeof value === 'string') {
		return { kind: 'string', value };
	}
	if (typeof value === 'number') {
		return Number.isInteger(value) && value >= 0 ? { kind: 'number', value } : { kind: 'invalid' };
	}
	return { kind: 'invalid' };
}

export function formatRfc3339Millis(timestampMs: number): string {
	return new Date(timestampMs).toISOString();
}

export function codexTimestampInstant(value: TimestampValue | undefined): number | undefined {
	if (value == null || value.kind === 'invalid') {
		return undefined;
	}
	if (value.kind === 'string') {
		return parseTsTimestamp(value.value.trim());
	}
	const millis = value.value > 10_000_000_000 ? value.value : value.value * 1000;
	if (!Number.isSafeInteger(millis)) {
		return undefined;
	}
	const date = new Date(millis);
	return Number.isFinite(date.getTime()) ? millis : undefined;
}

function codexSessionTimestamp(value: TimestampValue | undefined): string | undefined {
	if (value == null) {
		return undefined;
	}
	if (value.kind === 'string') {
		const trimmed = value.value.trim();
		return trimmed === '' ? undefined : trimmed;
	}
	if (value.kind === 'number') {
		const instant = codexTimestampInstant(value);
		return instant == null ? undefined : formatRfc3339Millis(instant);
	}
	return undefined;
}

function codexUsageTimestamp(
	value: TimestampValue | undefined,
): { instant: number; raw: string } | undefined {
	const instant = codexTimestampInstant(value);
	if (instant == null || value == null || value.kind === 'invalid') {
		return undefined;
	}
	const raw = value.kind === 'string' ? value.value.trim() : formatRfc3339Millis(instant);
	return { instant, raw };
}

function timestampFromResultFields(
	fields: Record<string, unknown> | undefined,
): number | undefined {
	if (fields == null) {
		return undefined;
	}
	return (
		codexTimestampInstant(parseCodexTimestampValue(fields.timestamp)) ??
		codexTimestampInstant(parseCodexTimestampValue(fields.created_at)) ??
		codexTimestampInstant(parseCodexTimestampValue(fields.createdAt))
	);
}

function codexTimestampFromResult(entry: Record<string, unknown>): number | undefined {
	return (
		codexTimestampInstant(parseCodexTimestampValue(entry.timestamp)) ??
		codexTimestampInstant(parseCodexTimestampValue(entry.created_at)) ??
		codexTimestampInstant(parseCodexTimestampValue(entry.createdAt)) ??
		timestampFromResultFields(asObject(entry.data)) ??
		timestampFromResultFields(asObject(entry.result)) ??
		timestampFromResultFields(asObject(entry.response))
	);
}

export function parseCodexServiceTier(name: string): CodexServiceTier | undefined {
	switch (name) {
		case 'default':
		case 'standard':
			return 'standard';
		case 'fast':
		case 'priority':
			return 'fast';
		case 'flex':
			return 'flex';
		case 'ultrafast':
			return 'ultrafast';
		default:
			return undefined;
	}
}

const AUTO_REVIEW_FALLBACKS: Array<{ year: number; month: number; day: number; model: string }> = [
	{ year: 2026, month: 7, day: 30, model: 'gpt-5.6-luna' },
	{ year: 2026, month: 3, day: 5, model: 'gpt-5.4' },
	{ year: 2026, month: 2, day: 5, model: 'gpt-5.3-codex' },
	{ year: 2025, month: 12, day: 11, model: 'gpt-5.2-codex' },
	{ year: 2025, month: 11, day: 13, model: 'gpt-5.1-codex' },
	{ year: 2025, month: 9, day: 15, model: 'gpt-5-codex' },
	{ year: 2025, month: 8, day: 7, model: 'gpt-5' },
];

function autoReviewFallback(model: string, timestampMs: number): string | undefined {
	if (model !== 'codex-auto-review') {
		return undefined;
	}
	const date = new Date(timestampMs);
	const year = date.getUTCFullYear();
	const month = date.getUTCMonth() + 1;
	const day = date.getUTCDate();
	for (const fallback of AUTO_REVIEW_FALLBACKS) {
		if (
			year > fallback.year ||
			(year === fallback.year &&
				(month > fallback.month || (month === fallback.month && day >= fallback.day)))
		) {
			return fallback.model;
		}
	}
	return LEGACY_FALLBACK_MODEL;
}

type ModelState = {
	model?: string;
	isFallback: boolean;
};

function resolveUsageModel(
	parsedModel: string | undefined,
	timestampMs: number,
	state: ModelState,
): { model: string; isFallback: boolean } {
	if (parsedModel != null) {
		state.model = parsedModel;
		state.isFallback = false;
	}
	if (state.model == null) {
		state.model = LEGACY_FALLBACK_MODEL;
		state.isFallback = true;
	}
	const fallback = autoReviewFallback(state.model, timestampMs);
	if (fallback != null) {
		return { model: fallback, isFallback: true };
	}
	return { model: state.model, isFallback: state.isFallback };
}

function codexTokenCountUsage(
	lastCandidate: UsageCandidate,
	totalCandidate: UsageCandidate,
	previousTotals: RawUsage | null,
): {
	totalUsage: RawUsage | null;
	cumulativeAdvanced: boolean;
	delta: RawUsage | null;
	nextPreviousTotals: RawUsage | null;
} {
	const totalUsage = totalCandidate.kind === 'decoded' ? totalCandidate.usage : null;
	const cumulativeAdvanced = totalUsage == null || !rawUsageEqual(previousTotals, totalUsage);
	const lastUsage = lastCandidate.kind === 'decoded' ? lastCandidate.usage : null;
	const rawUsage =
		cumulativeAdvanced && lastUsage != null
			? lastUsage
			: totalUsage != null
				? subtractRawUsage(totalUsage, previousTotals)
				: null;
	return {
		totalUsage,
		cumulativeAdvanced,
		delta: rawUsage,
		nextPreviousTotals: totalUsage ?? previousTotals,
	};
}

export function rawUsageFromEvent(event: TokenUsageEvent): RawUsage {
	return {
		input_tokens: event.inputTokens,
		cached_input_tokens: event.cachedInputTokens,
		cache_creation_tokens: event.cacheCreationTokens ?? 0,
		output_tokens: event.outputTokens,
		reasoning_output_tokens: event.reasoningOutputTokens,
		total_tokens: event.totalTokens,
	};
}

export function normalizeSessionId(value: string): string {
	let normalized = value.startsWith('codex://threads/')
		? value.slice('codex://threads/'.length)
		: value;
	if (normalized.endsWith('.zst')) {
		normalized = normalized.slice(0, -4);
	}
	if (normalized.endsWith('.jsonl')) {
		normalized = normalized.slice(0, -6);
	}
	return normalized;
}

export function isCodexUuid(value: string): boolean {
	return (
		value.length === 36 &&
		/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(value)
	);
}

export function rolloutIdentity(value: string): [string, string] | undefined {
	const normalized = normalizeSessionId(value);
	const slashIndex = normalized.lastIndexOf('/');
	const name = slashIndex >= 0 ? normalized.slice(slashIndex + 1) : normalized;
	if (!name.startsWith('rollout-')) {
		return undefined;
	}
	const rest = name.slice('rollout-'.length);
	if (rest.length < 20) {
		return undefined;
	}
	const timestamp = rest.slice(0, 20);
	for (let index = 0; index < timestamp.length; index++) {
		const character = timestamp[index]!;
		if (index === 4 || index === 7 || index === 13 || index === 16 || index === 19) {
			if (character !== '-') {
				return undefined;
			}
		} else if (index === 10) {
			if (character !== 'T') {
				return undefined;
			}
		} else if (character < '0' || character > '9') {
			return undefined;
		}
	}
	const ids = rest.slice(20);
	const underscoreIndex = ids.indexOf('_');
	const threadId = underscoreIndex >= 0 ? ids.slice(0, underscoreIndex) : ids;
	const rolloutId = underscoreIndex >= 0 ? ids.slice(underscoreIndex + 1) : ids;
	return isCodexUuid(threadId) && isCodexUuid(rolloutId) ? [threadId, rolloutId] : undefined;
}

function sessionMetadata(entry: Record<string, unknown>, filePath: string): SessionMetadata {
	const payload = asObject(entry.payload);
	const source = asObject(payload?.source);
	const subagent = asObject(source?.subagent);
	const threadSpawn = asObject(subagent?.thread_spawn);
	const spawnParentId = nonEmptyTrimmed(lossyString(threadSpawn?.parent_thread_id));
	const sessionId = lossyString(payload?.id);
	const forkedFromId = nonEmptyTrimmed(lossyString(payload?.forked_from_id));
	const lineageParentId = forkedFromId ?? spawnParentId;
	let parentId = lineageParentId;
	const historyBase = payload?.history_base;
	if (
		parentId != null &&
		historyBase != null &&
		typeof historyBase === 'object' &&
		!Array.isArray(historyBase)
	) {
		parentId = undefined;
	}
	if (parentId != null && payload != null) {
		const fileName = path.basename(filePath);
		const identity = rolloutIdentity(fileName);
		if (identity != null && identity[0] !== identity[1] && sessionId === identity[0]) {
			parentId = undefined;
		}
	}
	return {
		sessionId,
		parentId,
		lineageParentId,
		timestampMs: codexTimestampInstant(parseCodexTimestampValue(entry.timestamp)),
		spawned: spawnParentId != null,
	};
}

export function codexSessionId(sessionsDir: string, filePath: string): string {
	let relative = path.relative(sessionsDir, filePath).split(path.sep).join('/');
	if (relative.endsWith('.zst')) {
		relative = relative.slice(0, -4);
	}
	if (relative.endsWith('.jsonl')) {
		relative = relative.slice(0, -6);
	}
	const components = relative.split('/').filter((component) => component !== '');
	const id = components.join('/');
	return id === '' ? 'unknown' : id;
}

function firstDecodedUsage(candidates: UsageCandidate[]): UsageCandidate {
	let malformed = false;
	for (const candidate of candidates) {
		if (candidate.kind === 'decoded') {
			return candidate;
		}
		if (candidate.kind === 'malformed') {
			malformed = true;
		}
	}
	return malformed ? { kind: 'malformed' } : { kind: 'missing' };
}

function fileModifiedTimestamp(filePath: string): number {
	try {
		return Math.trunc(statSync(filePath).mtimeMs);
	} catch {
		return 0;
	}
}

function resultModel(entry: Record<string, unknown>): string | undefined {
	return (
		modelFromEntry(entry) ??
		modelFromResultFields(asObject(entry.data)) ??
		modelFromResultFields(asObject(entry.result)) ??
		modelFromResultFields(asObject(entry.response))
	);
}

export async function parseCodexSessionFile(params: {
	sessionsDir: string;
	filePath: string;
}): Promise<ParseSessionFileResult> {
	const { sessionsDir, filePath } = params;
	const sessionId = codexSessionId(sessionsDir, filePath);
	const events: TokenUsageEvent[] = [];
	let metadata: SessionMetadata | undefined;
	let boundary: ParseSessionFileResult['boundary'];
	let foreignStart: number | undefined;

	let previousTotals: RawUsage | null = null;
	const modelState: ModelState = { model: undefined, isFallback: false };
	let currentServiceTier: CodexServiceTier | undefined;
	const compactedResponseIds = new Set<string>();
	const pendingUsage = new Map<string, { event: TokenUsageEvent; threadTokenUsage?: RawUsage }>();
	const emittedResponseIds = new Set<string>();
	let latestUsageResponseId: string | undefined;
	let latestRecordAwaitsSnapshot = false;
	const recordedUsageTimestamps = new Map<string, number>();
	let fallbackTimestamp: number | undefined;

	await visitRolloutValues(filePath, (value, first) => {
		const entry = asObject(value);
		if (entry == null) {
			return;
		}
		const entryType = lossyString(entry.type);
		if (entryType === 'session_meta') {
			if (first) {
				metadata = sessionMetadata(entry, filePath);
			}
			return;
		}
		const payload = asObject(entry.payload);
		const payloadType = payload == null ? undefined : lossyString(payload.type);
		const sessionUsageType =
			entryType === 'turn_context' ||
			entryType === 'token_usage_record' ||
			entryType === 'compacted' ||
			(entryType === 'event_msg' &&
				(payloadType === 'token_count' || payloadType === 'thread_settings_applied'));

		if (!sessionUsageType) {
			const rawUsageCandidate = firstDecodedUsage([
				parseUsageCandidateTop(entry.usage),
				parseUsageCandidateTop(asObject(entry.data)?.usage),
				parseUsageCandidateTop(asObject(entry.result)?.usage),
				parseUsageCandidateTop(asObject(entry.response)?.usage),
			]);
			if (rawUsageCandidate.kind === 'malformed') {
				return;
			}
			if (rawUsageCandidate.kind === 'missing') {
				return;
			}
			const rawUsage = rawUsageCandidate.usage;
			if (rawUsageIsEmpty(rawUsage)) {
				return;
			}
			const parsedModel = resultModel(entry);
			const timestamp =
				codexTimestampFromResult(entry) ?? (fallbackTimestamp ??= fileModifiedTimestamp(filePath));
			const resolved = resolveUsageModel(parsedModel, timestamp, modelState);
			events.push({
				timestampMs: timestamp,
				lastActivity: formatRfc3339Millis(timestamp),
				sessionId,
				model: resolved.model,
				inputTokens: rawUsage.input_tokens,
				cachedInputTokens: rawUsage.cached_input_tokens,
				cacheCreationTokens: rawUsage.cache_creation_tokens,
				outputTokens: rawUsage.output_tokens,
				reasoningOutputTokens: rawUsage.reasoning_output_tokens,
				totalTokens: rawUsage.total_tokens,
				isFallbackModel: resolved.isFallback,
			});
			return;
		}

		const entryTimestamp = parseCodexTimestampValue(entry.timestamp);
		if (
			metadata?.parentId != null &&
			boundary == null &&
			(entryType === 'token_usage_record' ||
				(entryType === 'event_msg' && payloadType === 'thread_settings_applied'))
		) {
			const threadId = lossyString(payload?.thread_id);
			if (threadId == null || threadId.trim() === '') {
				if (metadata.spawned && entryType === 'token_usage_record') {
					boundary = { end: events.length };
				}
			} else if (threadId === metadata.sessionId) {
				boundary = { end: events.length, copiedStart: foreignStart };
			} else if (metadata.sessionId?.trim()) {
				foreignStart ??= events.length;
			}
		}

		if (entryType === 'compacted') {
			const responseId = nonEmptyTrimmed(lossyString(asObject(payload)?.compaction_response_id));
			if (responseId == null) {
				return;
			}
			compactedResponseIds.add(responseId);
			const pending = pendingUsage.get(responseId);
			if (pending != null) {
				pendingUsage.delete(responseId);
				if (!emittedResponseIds.has(responseId)) {
					emittedResponseIds.add(responseId);
					events.push(pending.event);
				}
			}
			return;
		}

		if (entryType === 'token_usage_record') {
			if (payload == null) {
				return;
			}
			const responseId = nonEmptyTrimmed(lossyString(payload.response_id));
			if (responseId == null || emittedResponseIds.has(responseId)) {
				return;
			}
			const usageCandidate = parseUsageCandidateTop(payload.usage);
			if (usageCandidate.kind === 'missing') {
				return;
			}
			if (usageCandidate.kind === 'malformed') {
				return;
			}
			const rawUsage = usageCandidate.usage;
			const threadCandidate = parseUsageCandidateLossyRaw(payload.thread_token_usage);
			if (threadCandidate.kind === 'malformed') {
				return;
			}
			const timestamp = codexUsageTimestamp(entryTimestamp);
			if (timestamp == null) {
				return;
			}
			if (rawUsageIsEmpty(rawUsage)) {
				return;
			}
			if (!recordedUsageTimestamps.has(responseId)) {
				recordedUsageTimestamps.set(responseId, timestamp.instant);
			}
			const parsedModel = modelFromPayload(payload);
			const modelWasInferred = parsedModel == null;
			const requestState: ModelState = {
				model: modelState.model,
				isFallback: modelState.isFallback,
			};
			const resolved = resolveUsageModel(parsedModel, timestamp.instant, requestState);
			const event: TokenUsageEvent = {
				timestampMs: timestamp.instant,
				lastActivity: timestamp.raw,
				sessionId,
				responseId,
				model: resolved.model,
				inputTokens: rawUsage.input_tokens,
				cachedInputTokens: rawUsage.cached_input_tokens,
				cacheCreationTokens: rawUsage.cache_creation_tokens,
				outputTokens: rawUsage.output_tokens,
				reasoningOutputTokens: rawUsage.reasoning_output_tokens,
				totalTokens: rawUsage.total_tokens,
				isFallbackModel: resolved.isFallback || modelWasInferred,
				serviceTier: currentServiceTier,
			};
			latestUsageResponseId = responseId;
			latestRecordAwaitsSnapshot = true;
			if (compactedResponseIds.has(responseId)) {
				if (!emittedResponseIds.has(responseId)) {
					emittedResponseIds.add(responseId);
					events.push(event);
				}
			} else if (!pendingUsage.has(responseId)) {
				pendingUsage.set(responseId, {
					event,
					threadTokenUsage: threadCandidate.kind === 'decoded' ? threadCandidate.usage : undefined,
				});
			}
			return;
		}

		if (entryType === 'turn_context') {
			const model = modelFromPayload(payload);
			if (model != null) {
				modelState.model = model;
				modelState.isFallback = false;
			}
			return;
		}

		if (entryType !== 'event_msg' || payload == null) {
			return;
		}
		if (payloadType === 'thread_settings_applied') {
			if (codexSessionTimestamp(entryTimestamp) == null) {
				return;
			}
			const settings = asObject(payload.thread_settings);
			if (settings != null) {
				const recorded = lossyString(settings.service_tier);
				if (recorded !== undefined) {
					currentServiceTier = parseCodexServiceTier(recorded);
				}
			}
			return;
		}
		if (payloadType !== 'token_count') {
			return;
		}
		const info = asObject(payload.info);
		const lastCandidate =
			info == null
				? ({ kind: 'missing' } as const)
				: parseUsageCandidateLossyRaw(info.last_token_usage);
		const totalCandidate =
			info == null
				? ({ kind: 'missing' } as const)
				: parseUsageCandidateLossyRaw(info.total_token_usage);
		if (lastCandidate.kind === 'malformed' || totalCandidate.kind === 'malformed') {
			const usage = codexTokenCountUsage(lastCandidate, totalCandidate, previousTotals);
			previousTotals = usage.nextPreviousTotals;
			return;
		}
		const parsedTimestamp = codexUsageTimestamp(entryTimestamp);
		const usage = codexTokenCountUsage(lastCandidate, totalCandidate, previousTotals);
		previousTotals = usage.nextPreviousTotals;
		let recordAwaitsSnapshot = false;
		if (usage.cumulativeAdvanced) {
			recordAwaitsSnapshot = latestRecordAwaitsSnapshot;
			latestRecordAwaitsSnapshot = false;
		}
		if (parsedTimestamp == null) {
			return;
		}
		const rawUsage = usage.delta;
		if (rawUsage == null) {
			return;
		}
		if (rawUsageIsEmpty(rawUsage)) {
			return;
		}
		let recordResponseId: string | undefined;
		if (
			usage.cumulativeAdvanced &&
			latestUsageResponseId != null &&
			pendingUsage.has(latestUsageResponseId)
		) {
			const pending = pendingUsage.get(latestUsageResponseId)!;
			const matchesUsage = rawUsageEqual(rawUsageFromEvent(pending.event), rawUsage);
			const matchesThread =
				pending.threadTokenUsage != null &&
				usage.totalUsage != null &&
				rawUsageEqual(pending.threadTokenUsage, usage.totalUsage);
			if (matchesUsage || matchesThread) {
				if (recordAwaitsSnapshot) {
					recordResponseId = latestUsageResponseId;
				}
				pendingUsage.delete(latestUsageResponseId);
				emittedResponseIds.add(latestUsageResponseId);
			}
		}
		const parsedModel = modelFromPayload(payload) ?? modelFromInfo(info);
		const resolved = resolveUsageModel(parsedModel, parsedTimestamp.instant, modelState);
		events.push({
			timestampMs: parsedTimestamp.instant,
			lastActivity: parsedTimestamp.raw,
			sessionId,
			...(recordResponseId != null ? { recordResponseId } : {}),
			model: resolved.model,
			inputTokens: rawUsage.input_tokens,
			cachedInputTokens: rawUsage.cached_input_tokens,
			cacheCreationTokens: rawUsage.cache_creation_tokens,
			outputTokens: rawUsage.output_tokens,
			reasoningOutputTokens: rawUsage.reasoning_output_tokens,
			totalTokens: rawUsage.total_tokens,
			isFallbackModel: resolved.isFallback,
			serviceTier: currentServiceTier,
		});
	});
	let compactions: Map<string, number> | undefined;
	for (const id of compactedResponseIds) {
		const timestamp = recordedUsageTimestamps.get(id);
		if (timestamp != null) {
			(compactions ??= new Map()).set(id, timestamp);
		}
	}
	return { events, metadata, boundary, compactions };
}

export function parseTokenCountLineFast(line: string): ParsedTokenCountLine | null {
	let value: unknown;
	try {
		value = JSON.parse(line) as unknown;
	} catch {
		return null;
	}
	const entry = asObject(value);
	if (entry == null || lossyString(entry.type) !== 'event_msg') {
		return null;
	}
	const payload = asObject(entry.payload);
	if (payload == null || lossyString(payload.type) !== 'token_count') {
		return null;
	}
	const timestampValue = parseCodexTimestampValue(entry.timestamp);
	const timestamp =
		typeof entry.timestamp === 'string'
			? entry.timestamp
			: codexTimestampInstant(timestampValue) != null
				? formatRfc3339Millis(codexTimestampInstant(timestampValue)!)
				: undefined;
	if (timestamp == null) {
		return null;
	}
	const info = asObject(payload.info);
	const last = parseUsageCandidateLossyRaw(info?.last_token_usage);
	const total = parseUsageCandidateLossyRaw(info?.total_token_usage);
	if (last.kind !== 'decoded' && total.kind !== 'decoded') {
		return null;
	}
	return {
		timestamp,
		lastUsage: last.kind === 'decoded' ? last.usage : null,
		totalUsage: total.kind === 'decoded' ? total.usage : null,
		model: modelFromPayload(payload) ?? modelFromInfo(info),
	};
}

export function createTokenUsageKey(timestampMs: number, model: string, usage: RawUsage): string {
	return `${timestampMs}\0${model}\0${rawUsageKey(usage)}`;
}
