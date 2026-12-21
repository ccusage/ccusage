import * as v from 'valibot';

export const openCodeModelNameSchema = v.pipe(v.string(), v.minLength(1), v.brand('ModelName'));
export const openCodeSessionIdSchema = v.pipe(v.string(), v.minLength(1), v.brand('SessionId'));

export const openCodeTokensSchema = v.object({
	input: v.optional(v.number()),
	output: v.optional(v.number()),
	reasoning: v.optional(v.number()),
	cache: v.optional(
		v.object({
			read: v.optional(v.number()),
			write: v.optional(v.number()),
		}),
	),
});

export const openCodeMessageSchema = v.object({
	id: v.string(),
	sessionID: v.optional(openCodeSessionIdSchema),
	providerID: v.optional(v.string()),
	modelID: v.optional(openCodeModelNameSchema),
	time: v.object({
		created: v.optional(v.number()),
		completed: v.optional(v.number()),
	}),
	tokens: v.optional(openCodeTokensSchema),
	cost: v.optional(v.number()),
});

export const openCodeDbMessageRowSchema = v.object({
	id: v.string(),
	session_id: v.string(),
	data: v.string(),
});

export type OpenCodeMessage = v.InferOutput<typeof openCodeMessageSchema>;
export type OpenCodeTokens = v.InferOutput<typeof openCodeTokensSchema>;

export type OpenCodeTokensNormalized = {
	input: number;
	output: number;
	reasoning: number;
	cacheRead: number;
	cacheWrite: number;
	total: number;
};

export type OpenCodeParsedMessage = {
	id: string | null;
	sessionID: string | null;
	providerID: string | null;
	model: string | null;
	created: number | null;
	tokens: OpenCodeTokensNormalized | null;
	cost: number | null;
	status: string | null;
};

export type OpenCodeUsageEntry = {
	timestamp: Date;
	sessionID: string;
	usage: {
		inputTokens: number;
		outputTokens: number;
		cacheCreationInputTokens: number;
		cacheReadInputTokens: number;
	};
	reasoningTokens: number;
	extraTotalTokens: number;
	model: string;
	providerID: string;
	costUSD: number | null;
	aggregate: boolean;
};

export type OpenCodeMessageResult = {
	id: string | null;
	entry: OpenCodeUsageEntry;
};

type JsonObject = Record<string, unknown>;

function isObject(value: unknown): value is JsonObject {
	return typeof value === 'object' && value != null && !Array.isArray(value);
}

export function parseJsonObject(value: string): JsonObject | null {
	let parsed: unknown;
	try {
		parsed = JSON.parse(value) as unknown;
	} catch {
		return null;
	}
	return isObject(parsed) ? parsed : null;
}

function nonEmptyString(value: unknown): string | null {
	if (typeof value !== 'string') {
		return null;
	}
	const trimmed = value.trim();
	return trimmed === '' ? null : trimmed;
}

function u64(value: unknown): number {
	if (typeof value !== 'number' || !Number.isFinite(value) || !Number.isInteger(value) || value < 0) {
		return 0;
	}
	return value;
}

function i64(value: unknown): number | null {
	if (typeof value !== 'number' || !Number.isFinite(value) || !Number.isInteger(value)) {
		return null;
	}
	return value;
}

function f64(value: unknown): number | null {
	if (typeof value !== 'number' || !Number.isFinite(value)) {
		return null;
	}
	return value;
}

export function readSqliteI64(value: unknown): number | null {
	if (typeof value === 'number' && Number.isFinite(value)) {
		return Math.trunc(value);
	}
	if (typeof value === 'string') {
		const parsed = Number(value);
		return Number.isFinite(parsed) ? Math.trunc(parsed) : null;
	}
	return null;
}

export function readSqliteU64(value: unknown): number {
	const parsed = readSqliteI64(value);
	return parsed != null && parsed >= 0 ? parsed : 0;
}

export function readSqliteF64(value: unknown): number | null {
	if (typeof value === 'number' && Number.isFinite(value)) {
		return value;
	}
	if (typeof value === 'string') {
		const parsed = Number(value);
		return Number.isFinite(parsed) ? parsed : null;
	}
	return null;
}

function parseTokens(value: unknown): OpenCodeTokensNormalized | null {
	if (!isObject(value)) {
		return null;
	}
	const cache = isObject(value.cache) ? value.cache : null;
	return {
		input: u64(value.input),
		output: u64(value.output),
		reasoning: u64(value.reasoning),
		cacheRead: u64(cache?.read),
		cacheWrite: u64(cache?.write),
		total: u64(value.total),
	};
}

function parseCreated(value: unknown): number | null {
	if (!isObject(value)) {
		return null;
	}
	return i64(value.created);
}

export function parseOpenCodeMessagePayload(
	data: JsonObject,
	v2 = false,
): OpenCodeParsedMessage {
	const model = v2 && isObject(data.model) ? data.model : null;
	const modelID =
		nonEmptyString(model?.id) ??
		nonEmptyString(model?.modelID) ??
		nonEmptyString(data.modelID);
	const providerID =
		nonEmptyString(model?.providerID) ?? nonEmptyString(data.providerID);
	return {
		id: nonEmptyString(data.id),
		sessionID: nonEmptyString(data.sessionID),
		providerID,
		model: modelID,
		created: parseCreated(data.time),
		tokens: parseTokens(data.tokens),
		cost: f64(data.cost),
		status: nonEmptyString(data.status),
	};
}
