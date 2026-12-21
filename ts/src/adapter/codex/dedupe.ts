import type { CodexServiceTier, RawUsage, TokenUsageEvent } from './types.ts';
import type { SessionMetadata } from './parser.ts';
import { rawUsageFromEvent } from './parser.ts';

export type DedupedCodexUsage = {
	timestampMs: number;
	model: string;
	usage: RawUsage;
	sessionId: string;
	lastActivity: string;
	isFallback: boolean;
	serviceTier?: CodexServiceTier;
};

function tierBit(tier: CodexServiceTier | undefined): number {
	if (tier === undefined) {
		return 0;
	}
	switch (tier) {
		case 'standard':
			return 1 << 0;
		case 'fast':
			return 1 << 1;
		case 'flex':
			return 1 << 2;
		case 'ultrafast':
			return 1 << 3;
	}
}

function singleTier(bits: number): CodexServiceTier | undefined {
	if (bits !== 0 && (bits & (bits - 1)) === 0) {
		switch (bits) {
			case 1:
				return 'standard';
			case 2:
				return 'fast';
			case 4:
				return 'flex';
			case 8:
				return 'ultrafast';
			default:
				return undefined;
		}
	}
	return undefined;
}

function isMixedTiers(bits: number): boolean {
	return bits !== 0 && (bits & (bits - 1)) !== 0;
}

function mergeServiceTiers(
	current: CodexServiceTier | undefined,
	incoming: CodexServiceTier | undefined,
): CodexServiceTier | undefined {
	if (current === 'standard' || incoming === 'standard') {
		return 'standard';
	}
	if (current === 'ultrafast' || incoming === 'ultrafast') {
		return 'ultrafast';
	}
	if (current === 'fast' || incoming === 'fast') {
		return 'fast';
	}
	if (current === 'flex' || incoming === 'flex') {
		return 'flex';
	}
	return undefined;
}

class Attribution {
	fileIndex: number;
	rolloutCount = 0;
	session: string;
	lastActivity: string;
	isFallback: boolean;
	serviceTier: CodexServiceTier | undefined;
	reportedTier: CodexServiceTier | undefined;
	configuredTierBits: number;

	constructor(
		event: TokenUsageEvent,
		fileIndex: number,
		configuredTierBits: number,
		session: string,
	) {
		this.fileIndex = fileIndex;
		this.session = session;
		this.lastActivity = event.lastActivity;
		this.isFallback = event.isFallbackModel === true;
		this.serviceTier = event.serviceTier;
		this.reportedTier = event.serviceTier;
		this.configuredTierBits = configuredTierBits;
	}

	recordedTier(): CodexServiceTier | undefined {
		return this.reportedTier;
	}

	reportTierOf(copy: Attribution): void {
		this.reportedTier = mergeServiceTiers(this.reportedTier, copy.reportedTier);
	}

	merge(incoming: Attribution): boolean {
		this.serviceTier = mergeServiceTiers(this.serviceTier, incoming.serviceTier);
		this.reportedTier = mergeServiceTiers(this.reportedTier, incoming.reportedTier);
		this.configuredTierBits |= incoming.configuredTierBits;
		this.rolloutCount = Math.max(this.rolloutCount, incoming.rolloutCount);
		if (incoming.fileIndex >= this.fileIndex) {
			return false;
		}
		incoming.serviceTier = this.serviceTier;
		incoming.reportedTier = this.reportedTier;
		incoming.configuredTierBits = this.configuredTierBits;
		incoming.rolloutCount = this.rolloutCount;
		this.fileIndex = incoming.fileIndex;
		this.rolloutCount = incoming.rolloutCount;
		this.session = incoming.session;
		this.lastActivity = incoming.lastActivity;
		this.isFallback = incoming.isFallback;
		this.serviceTier = incoming.serviceTier;
		this.reportedTier = incoming.reportedTier;
		this.configuredTierBits = incoming.configuredTierBits;
		return true;
	}
}

function rawUsageKey(usage: RawUsage): string {
	return `${usage.input_tokens},${usage.cached_input_tokens},${usage.cache_creation_tokens},${usage.output_tokens},${usage.reasoning_output_tokens},${usage.total_tokens}`;
}

type UsageKey = {
	timestampMs: number;
	model: string;
	usage: RawUsage;
	signature: string;
	occurrence: number;
};

function usageSignature(timestampMs: number, model: string, usage: RawUsage): string {
	return `${timestampMs}\0${model}\0${rawUsageKey(usage)}`;
}

function fullKey(signature: string, occurrence: number): string {
	return `${signature}\0${occurrence}`;
}

type RecordedUsage = {
	id: string;
	attribution: Attribution;
};

type RecordedEntry = {
	key: UsageKey;
	requests: RecordedUsage[];
};

export class CodexLineage {
	threads = new Map<string, string>();
	parents = new Map<string, string>();

	addParent(thread: string, parent: string): void {
		if (!this.parents.has(thread)) {
			this.parents.set(thread, parent);
		}
	}

	ancestors(session: string): string[] {
		const ancestors: string[] = [];
		let thread = this.threads.get(session);
		while (thread != null) {
			const parent = this.parents.get(thread);
			if (parent == null || ancestors.includes(parent)) {
				break;
			}
			ancestors.push(parent);
			thread = parent;
		}
		return ancestors;
	}

	forkDepths(sessions: string[], related: string[]): number[] {
		const threads: string[] = [];
		for (const session of [...sessions, ...related]) {
			const thread = this.threads.get(session);
			if (thread != null) {
				threads.push(thread);
			}
		}
		return sessions.map(
			(session) =>
				this.ancestors(session).filter((ancestor) => threads.includes(ancestor)).length,
		);
	}

	collapseCopies(attributions: Attribution[], related: string[]): Attribution[] {
		const sessions = attributions.map((attribution) => attribution.session);
		const depths = this.forkDepths(sessions, related);
		const requests: Array<{ depth: number; attribution: Attribution }> = [];
		for (let index = 0; index < attributions.length; index++) {
			const depth = depths[index]!;
			const attribution = attributions[index]!;
			const existing = requests.find((request) => request.depth === depth);
			if (existing != null) {
				existing.attribution.merge(attribution);
			} else {
				requests.push({ depth, attribution });
			}
		}
		return requests.map((request) => request.attribution);
	}
}

type Provenance = {
	fileIndex: number;
	configuredTierBits: number;
	occurrences: Map<string, { total: number; recordless: number }>;
	session?: string;
};

type LegacyEntry = {
	key: UsageKey;
	attribution: Attribution;
};

type ResponseEntry = {
	key: UsageKey;
	attribution: Attribution;
};

type OtherSessionEntry = {
	key: UsageKey;
	attributions: Attribution[];
};

export class CodexDedupe {
	lineage = new CodexLineage();
	private usage = new Map<string, LegacyEntry>();
	private responses = new Map<string, ResponseEntry>();
	private recorded = new Map<string, RecordedEntry>();
	private otherSessions = new Map<string, OtherSessionEntry>();

	record(event: TokenUsageEvent, provenance: Provenance): void {
		if (provenance.session == null) {
			provenance.session = event.sessionId;
		}
		const session = provenance.session;
		const usage = rawUsageFromEvent(event);
		const signature = usageSignature(event.timestampMs, event.model, usage);
		const key: UsageKey = {
			timestampMs: event.timestampMs,
			model: event.model,
			usage,
			signature,
			occurrence: 0,
		};
		const attribution = new Attribution(
			event,
			provenance.fileIndex,
			provenance.configuredTierBits,
			session,
		);
		if (event.responseId != null) {
			const existing = this.responses.get(event.responseId);
			if (existing != null) {
				if (existing.attribution.merge(attribution)) {
					existing.key = key;
				}
			} else {
				this.responses.set(event.responseId, { key, attribution });
			}
			return;
		}
		const recorded = event.recordResponseId != null;
		const occurrenceEntry = provenance.occurrences.get(signature) ?? {
			total: 0,
			recordless: 0,
		};
		const occurrence = occurrenceEntry.recordless;
		occurrenceEntry.total += 1;
		if (!recorded) {
			occurrenceEntry.recordless += 1;
		}
		provenance.occurrences.set(signature, occurrenceEntry);
		attribution.rolloutCount = occurrenceEntry.total;
		if (!recorded) {
			key.occurrence = occurrence;
		}
		const keyString = fullKey(signature, key.occurrence);
		if (event.recordResponseId != null) {
			const entry = this.recorded.get(keyString) ?? { key, requests: [] };
			const existing = entry.requests.find(
				(request) => request.id === event.recordResponseId,
			);
			if (existing != null) {
				existing.attribution.merge(attribution);
			} else {
				entry.requests.push({ id: event.recordResponseId, attribution });
			}
			this.recorded.set(keyString, entry);
		} else {
			this.recordLegacy(key, keyString, attribution);
		}
	}

	private recordLegacy(key: UsageKey, keyString: string, attribution: Attribution): void {
		const existing = this.usage.get(keyString);
		if (existing == null) {
			this.usage.set(keyString, { key, attribution });
			return;
		}
		if (existing.attribution.session === attribution.session) {
			existing.attribution.merge(attribution);
			return;
		}
		const existingOther = this.otherSessions.get(keyString);
		if (existingOther == null) {
			this.otherSessions.set(keyString, { key, attributions: [attribution] });
			return;
		}
		const sameSession = existingOther.attributions.find(
			(session) => session.session === attribution.session,
		);
		if (sameSession != null) {
			sameSession.merge(attribution);
		} else {
			existingOther.attributions.push(attribution);
		}
	}

	recordLineage(provenance: Provenance, metadata: SessionMetadata): void {
		if (metadata.sessionId == null) {
			return;
		}
		if (provenance.session != null) {
			this.lineage.threads.set(provenance.session, metadata.sessionId);
		}
		if (metadata.lineageParentId != null) {
			this.lineage.addParent(metadata.sessionId, metadata.lineageParentId);
		}
	}

	recordLineageEdges(edges: Array<[string, string]>): void {
		for (const [thread, parent] of edges) {
			this.lineage.addParent(thread, parent);
		}
	}

	intoUsage(): DedupedCodexUsage[] {
		const pairingSessions = new Map<string, string[]>();
		for (const entry of this.recorded.values()) {
			const signature = entry.key.signature;
			const requests = entry.requests;
			const recordless: Array<{
				occurrence: number;
				session: string;
				rolloutCount: number;
			}> = [];
			let standOccurrence = 0;
			while (true) {
				const standString = fullKey(signature, standOccurrence);
				const entry = this.usage.get(standString);
				if (entry == null) {
					break;
				}
				const sessions = this.otherSessions.get(standString)?.attributions ?? [];
				for (const attribution of [entry.attribution, ...sessions]) {
					recordless.push({
						occurrence: standOccurrence,
						session: attribution.session,
						rolloutCount: attribution.rolloutCount,
					});
				}
				standOccurrence += 1;
			}
			if (recordless.length === 0) {
				continue;
			}
			const sessions = [
				...requests.map((request) => request.attribution.session),
				...recordless.map((item) => item.session),
			];
			const depths = this.lineage.forkDepths(sessions, []);
			const namedDepths = depths.slice(0, requests.length);
			const recordlessDepths = depths.slice(requests.length);
			const depthOf = new Map<string, number>();
			for (let index = 0; index < recordless.length; index++) {
				depthOf.set(recordless[index]!.session, recordlessDepths[index]!);
			}
			const levels = [...new Set(recordlessDepths)].sort((left, right) => left - right);
			for (const depth of levels) {
				const named = namedDepths.filter((level) => level === depth).length;
				if (named === 0) {
					continue;
				}
				const atDepth = recordless.filter(
					(_item, index) => recordlessDepths[index] === depth,
				);
				const recordlessCount =
					atDepth.length === 0
						? 0
						: Math.max(...atDepth.map((item) => item.occurrence + 1));
				const maxInRollout = Math.max(
					0,
					...requests
						.map((request, index) => ({ request, level: namedDepths[index]! }))
						.filter(({ level }) => level === depth)
						.map(({ request }) => request.attribution.rolloutCount),
					...atDepth.map((item) => item.rolloutCount),
				);
				const unmatched = Math.max(maxInRollout - named, 0);
				const paired = Math.max(recordlessCount - unmatched, 0);
				const isCopy = (attribution: Attribution): boolean =>
					depthOf.get(attribution.session) === depth;
				let namedRequest: Attribution | undefined;
				if (named === 1) {
					const index = namedDepths.findIndex((level) => level === depth);
					if (index !== -1) {
						namedRequest = requests[index]!.attribution;
					}
				}
				const reportCopy = (attribution: Attribution): void => {
					if (namedRequest != null) {
						namedRequest.reportTierOf(attribution);
					}
				};
				for (let occurrence = 0; occurrence < paired; occurrence++) {
					const standString = fullKey(signature, occurrence);
					const existing = this.usage.get(standString);
					if (existing != null && isCopy(existing.attribution)) {
						reportCopy(existing.attribution);
						this.usage.delete(standString);
					}
					const other = this.otherSessions.get(standString);
					if (other != null) {
						const remaining: Attribution[] = [];
						for (const attribution of other.attributions) {
							if (isCopy(attribution)) {
								reportCopy(attribution);
							} else {
								remaining.push(attribution);
							}
						}
						if (remaining.length === 0) {
							this.otherSessions.delete(standString);
						} else {
							other.attributions = remaining;
						}
					}
				}
			}
			pairingSessions.set(signature, sessions);
		}

		const results: DedupedCodexUsage[] = [];
		const toDeduped = (key: UsageKey, attribution: Attribution): DedupedCodexUsage => ({
			timestampMs: key.timestampMs,
			model: key.model,
			usage: key.usage,
			sessionId: attribution.session,
			lastActivity: attribution.lastActivity,
			isFallback: attribution.isFallback,
			...(attribution.serviceTier != null ? { serviceTier: attribution.serviceTier } : {}),
		});

		for (const [keyString, other] of [...this.otherSessions]) {
			const matches: Attribution[] = [];
			const existing = this.usage.get(keyString);
			if (existing != null) {
				this.usage.delete(keyString);
				matches.push(existing.attribution);
			}
			matches.push(...other.attributions);
			const related = pairingSessions.get(other.key.signature) ?? [];
			for (const attribution of this.lineage.collapseCopies(matches, related)) {
				results.push(toDeduped(other.key, attribution));
			}
		}
		for (const entry of this.usage.values()) {
			results.push(toDeduped(entry.key, entry.attribution));
		}
		const recordedEntries: DedupedCodexUsage[] = [];
		for (const entry of this.recorded.values()) {
			for (const request of entry.requests) {
				recordedEntries.push(toDeduped(entry.key, request.attribution));
			}
		}
		results.push(...recordedEntries);
		for (const response of this.responses.values()) {
			results.push(toDeduped(response.key, response.attribution));
		}
		return results;
	}
}

export function createProvenance(
	fileIndex: number,
	configuredTierBits = 0,
): {
	fileIndex: number;
	configuredTierBits: number;
	occurrences: Map<string, { total: number; recordless: number }>;
	session?: string;
} {
	return {
		fileIndex,
		configuredTierBits,
		occurrences: new Map(),
	};
}

export type { Provenance };

export function configuredTierBits(tier: CodexServiceTier | undefined): number {
	return tierBit(tier);
}

export function pricingTierForAttribution(attribution: {
	serviceTier?: CodexServiceTier;
	configuredTierBits: number;
}): {
	tier: CodexServiceTier | undefined;
	candidates: number | undefined;
} {
	const single = singleTier(attribution.configuredTierBits);
	const tier = attribution.serviceTier ?? single;
	const candidates =
		tier === undefined && isMixedTiers(attribution.configuredTierBits)
			? attribution.configuredTierBits
			: undefined;
	return { tier, candidates };
}
