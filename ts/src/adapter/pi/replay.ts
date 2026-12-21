import type { CostMode } from '../../types.ts';
import type { PiUsageEntry } from './schema.ts';
import path from 'node:path';
import { isRecord, nonEmptyString } from '@ccusage/internal/json-values';
import { parseTsTimestamp } from '@ccusage/internal/timestamp';
import { getTotalTokens } from '../../token-utils.ts';

export type CostForIdentity = (
	entry: PiUsageEntry,
) => number | undefined | Promise<number | undefined>;

export type PiJournal = {
	entries: PiUsageEntry[];
	history?: {
		id?: string;
		parent?: string | null;
		timestamp?: number;
		roots: Set<string> | null;
		inherited: number;
		replacements?: Map<string, string>;
	};
};

function validChains<Key extends string | number>(parents: Map<Key, Key | undefined>) {
	const valid = new Set<Key>();
	const visited = new Set<Key>();
	const chain: Key[] = [];
	for (const start of parents.keys()) {
		if (visited.has(start)) continue;
		chain.length = 0;
		let node: Key | undefined = start;
		while (node != null && parents.has(node) && !visited.has(node)) {
			visited.add(node);
			chain.push(node);
			node = parents.get(node);
		}
		if (node == null || valid.has(node)) {
			for (const key of chain) valid.add(key);
		}
	}
	return valid;
}

export class PiHistory {
	private readonly header: Record<string, unknown>;
	private readonly marker: string | undefined;
	private readonly parents = new Map<string, string | undefined>();
	private anonymous = false;
	private invalid = false;
	private inherited?: number;
	private discarded?: { id: string; parent?: string };
	private replacements?: Map<string, string>;

	constructor(header: Record<string, unknown>) {
		this.header = header;
		this.marker = nonEmptyString(header.inheritedThroughEntryId);
	}

	record(value: unknown, count: number): void {
		if (!isRecord(value)) return;
		const type = nonEmptyString(value.type);
		if (type === 'title' || type === 'session') return;
		const id = nonEmptyString(value.id);
		const parent = nonEmptyString(value.parentId);
		if (id == null) {
			this.anonymous = true;
			if (parent != null) this.invalid = true;
		} else if (this.parents.has(id)) {
			this.invalid = true;
		} else {
			this.parents.set(id, parent);
		}
		if (this.marker != null) {
			if (id === this.marker) this.inherited ??= count;
		} else if (type === 'custom' && nonEmptyString(value.customType) === 'tan-fork-boundary') {
			this.inherited = count;
		}
		if (
			this.discarded != null &&
			this.discarded.parent === parent &&
			type === 'branch_summary' &&
			isRecord(value.details) &&
			nonEmptyString(value.details.kind) === 'discarded-entry-branch'
		) {
			const original = nonEmptyString(value.details.discardedEntryId);
			if (original != null) {
				this.replacements ??= new Map();
				this.replacements.set(original, this.discarded.id);
			}
		}
		this.discarded =
			type === 'model_usage' && id != null && nonEmptyString(value.purpose) === 'discarded-turn'
				? { id, parent }
				: undefined;
	}

	private roots(): Set<string> | null {
		if (this.invalid || (this.anonymous && this.parents.size > 0)) return null;
		if (validChains(this.parents).size !== this.parents.size) return null;
		const roots = new Set<string>();
		for (const [id, parent] of this.parents) {
			if (parent == null) roots.add(id);
		}
		return roots;
	}

	finish(): PiJournal['history'] {
		const header = this.header;
		const stamp = nonEmptyString(header.timestamp);
		return {
			id: nonEmptyString(header.id),
			parent:
				'parentSession' in header ? (nonEmptyString(header.parentSession) ?? null) : undefined,
			timestamp: stamp == null ? undefined : parseTsTimestamp(stamp),
			roots: this.roots(),
			inherited: this.inherited ?? 0,
			replacements: this.replacements,
		};
	}
}

function journalParents(
	files: { filePath: string }[],
	byPath: Map<string, number>,
	journals: PiJournal[],
) {
	const byId = new Map<string, number | undefined>();
	for (const [i, journal] of journals.entries()) {
		const id = journal.history?.id;
		if (id != null) byId.set(id, byId.has(id) ? undefined : i);
	}

	const parents = new Map<number, number | undefined>();
	for (const [i, journal] of journals.entries()) {
		const header = journal.history;
		if (header?.timestamp == null || header.parent === null) continue;
		const name = header.parent;
		if (name == null) {
			parents.set(i, undefined);
			continue;
		}
		const parent =
			byPath.get(path.resolve(name)) ??
			byPath.get(path.resolve(path.dirname(files[i]!.filePath), name)) ??
			(path.basename(name) === name ? byId.get(name) : undefined);
		if (parent != null) parents.set(i, parent);
	}
	return parents;
}

export function replayOutput(entry: PiUsageEntry): number {
	return entry.outputTokens || entry.tokenTotal - getTotalTokens(entry);
}

function sameUsage(a: PiUsageEntry, b: PiUsageEntry, replaced: boolean): boolean {
	return (
		(a.carrier === b.carrier ||
			(replaced && a.carrier === 'assistant' && b.carrier === 'model_usage')) &&
		a.timestampMs === b.timestampMs &&
		a.model === b.model &&
		a.inputTokens === b.inputTokens &&
		replayOutput(a) === replayOutput(b) &&
		a.cacheCreationTokens === b.cacheCreationTokens &&
		a.cacheReadTokens === b.cacheReadTokens &&
		a.tokenTotal === b.tokenTotal
	);
}

function billedCost(entry: PiUsageEntry, costOf: CostForIdentity, mode: CostMode) {
	if (entry.filledCost != null && (mode === 'display' || entry.filledCost >= 0))
		return entry.filledCost;
	return costOf(entry);
}

export async function copiedPrefixes(
	files: { filePath: string }[],
	byPath: Map<string, number>,
	journals: PiJournal[],
	costOf: CostForIdentity,
	mode: CostMode,
): Promise<Map<number, number>> {
	const skips = new Map<number, number>();
	if (!journals.some((j) => j.history?.parent != null)) return skips;
	const parents = journalParents(files, byPath, journals);
	const indexes = new Map<number, Map<string, PiUsageEntry>>();
	for (const index of validChains(parents)) {
		const source = parents.get(index);
		if (source == null) continue;
		const child = journals[index]!;
		const parent = journals[source]!;
		const history = child.history!;
		const original = parent.history!;
		if (history.roots == null || original.roots == null) continue;
		// NOTE(2026-12-21): Migrating a legacy journal can assign different IDs to the same calls. Only a shared root makes branch IDs comparable.
		let byId: Map<string, PiUsageEntry> | undefined;
		if (!history.roots.isDisjointFrom(original.roots)) {
			byId = indexes.get(source);
			if (byId == null) {
				byId = new Map();
				for (const entry of parent.entries) {
					if (entry.entryId != null) byId.set(entry.entryId, entry);
				}
				indexes.set(source, byId);
			}
		}
		let copied = 0;
		for (const entry of child.entries) {
			let prev = parent.entries[copied];
			let replaced = false;
			if (byId != null) {
				if (entry.entryId == null) break;
				prev = byId.get(entry.entryId);
				if (prev == null) {
					const replacement = original.replacements?.get(entry.entryId);
					if (replacement == null) break;
					prev = byId.get(replacement);
					replaced = true;
				}
			}
			if (
				prev == null ||
				prev.timestampMs > history.timestamp! ||
				!sameUsage(entry, prev, replaced)
			)
				break;
			if (copied >= history.inherited && mode !== 'calculate') {
				const a = billedCost(entry, costOf, mode);
				const b = billedCost(prev, costOf, mode);
				if (a !== b) {
					const [left, right] = await Promise.all([a, b]);
					if ((left ?? 0) !== (right ?? 0)) break;
				}
			}
			copied++;
		}
		if (copied > 0) skips.set(index, copied);
	}
	return skips;
}
