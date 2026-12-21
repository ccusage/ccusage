export type JsonObject = Record<string, unknown>;

export function isRecord(value: unknown): value is JsonObject {
	return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function nonEmptyString(value: unknown): string | undefined {
	if (typeof value !== 'string') return;
	const trimmed = value.trim();
	return trimmed === '' ? undefined : trimmed;
}
