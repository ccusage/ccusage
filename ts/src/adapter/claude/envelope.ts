import type { JsonObject } from '@ccusage/internal/json-values';
import { isRecord } from '@ccusage/internal/json-values';

type UsageEnvelope = JsonObject & { message: JsonObject & { usage: JsonObject } };

function hasUsage(record: JsonObject): record is UsageEnvelope {
	return isRecord(record.message) && isRecord(record.message.usage);
}

export function usageEnvelope(record: JsonObject): UsageEnvelope | undefined {
	if (hasUsage(record)) return record;
	const envelope = isRecord(record.data) ? record.data.message : undefined;
	return isRecord(envelope) && hasUsage(envelope) ? envelope : undefined;
}
