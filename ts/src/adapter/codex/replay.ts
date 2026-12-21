import type { ParseSessionFileResult } from './parser.ts';
import type { RawUsage, TokenUsageEvent } from './types.ts';
import { rawUsageEqual, rawUsageFromEvent } from './parser.ts';

type ParentHistory = {
	timestamps: number[];
	usage: RawUsage[];
};

function parentHistory(parent: ParseSessionFileResult): ParentHistory {
	const timestamps: number[] = [];
	const usage: RawUsage[] = [];
	for (const event of parent.events) {
		if (event.responseId == null) {
			timestamps.push(event.timestampMs);
			usage.push(rawUsageFromEvent(event));
		}
	}
	return { timestamps, usage };
}

export function createReplayFilter(sessions: ParseSessionFileResult[]) {
	const byId = new Map<string, ParseSessionFileResult[]>();
	const histories = new Map<ParseSessionFileResult, ParentHistory>();
	for (const session of sessions) {
		const id = session.metadata?.sessionId;
		if (id != null) {
			const group = byId.get(id);
			if (group == null) {
				byId.set(id, [session]);
			} else {
				group.push(session);
			}
		}
	}

	return (session: ParseSessionFileResult): TokenUsageEvent[] => {
		const { metadata, events, boundary } = session;
		if (metadata?.parentId == null) {
			return events;
		}
		const parent = byId.get(metadata.parentId)?.find((other) => other !== session);
		const forkedAt = metadata.timestampMs;
		const end = boundary?.end ?? events.length;
		let inherited = 0;
		if (parent != null && end > 0) {
			// Children can be parents themselves. Match against the unfiltered history.
			const history = histories.get(parent) ?? parentHistory(parent);
			histories.set(parent, history);
			const cut = forkedAt == null ? -1 : history.timestamps.findIndex((time) => time > forkedAt);
			const prefix = cut === -1 ? history.usage : history.usage.slice(0, cut);
			const leading: RawUsage[] = [];
			for (let i = 0; i < end && leading.length < prefix.length; i++) {
				const event = events[i]!;
				if (event.responseId == null) {
					leading.push(rawUsageFromEvent(event));
				}
			}
			inherited = replayedParentLen(prefix, leading);
		}

		return events.filter((event, index) => {
			if (event.responseId != null) {
				const time = parent?.compactions?.get(event.responseId);
				return time == null || (forkedAt != null && time > forkedAt);
			}
			if (index >= end) {
				return true;
			}
			if (inherited > 0) {
				inherited--;
				return false;
			}
			return boundary?.copiedStart == null || index < boundary.copiedStart;
		});
	};
}

function replayedParentLen(parent: RawUsage[], child: RawUsage[]): number {
	let prefix = 0;
	const shared = Math.min(parent.length, child.length);
	while (prefix < shared && rawUsageEqual(parent[prefix], child[prefix])) {
		prefix += 1;
	}
	return prefix === shared ? prefix : Math.max(prefix, longestParentSuffixPrefix(parent, child));
}

function longestParentSuffixPrefix(parent: RawUsage[], child: RawUsage[]): number {
	const length = Math.min(child.length, parent.length);
	if (length === 0) {
		return 0;
	}
	const failure = new Uint32Array(length);
	let matched = 0;
	for (let index = 1; index < length; index++) {
		while (matched > 0 && !rawUsageEqual(child[index], child[matched])) {
			matched = failure[matched - 1]!;
		}
		if (rawUsageEqual(child[index], child[matched])) {
			matched += 1;
		}
		failure[index] = matched;
	}
	matched = 0;
	for (let i = parent.length - length; i < parent.length; i++) {
		const usage = parent[i]!;
		while (matched > 0 && !rawUsageEqual(usage, child[matched])) {
			matched = failure[matched - 1]!;
		}
		if (rawUsageEqual(usage, child[matched])) {
			matched += 1;
			if (matched === length) {
				return matched;
			}
		}
	}
	return matched;
}
