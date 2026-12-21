type JsonObject = Record<string, unknown>;
type UsageEnvelope = JsonObject & { message: JsonObject & { usage: JsonObject } };

export function isRecord(value: unknown): value is JsonObject {
	return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function hasUsage(record: JsonObject): record is UsageEnvelope {
	return isRecord(record.message) && isRecord(record.message.usage);
}

export function usageEnvelope(record: JsonObject): UsageEnvelope | undefined {
	if (hasUsage(record)) return record;
	const envelope = isRecord(record.data) ? record.data.message : undefined;
	return isRecord(envelope) && hasUsage(envelope) ? envelope : undefined;
}
