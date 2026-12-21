import type { RawUsage } from './types.ts';
import type { CodexUsageSource } from './paths.ts';
import type { ForkReplayInput, SessionMetadata } from './parser.ts';
import {
	parseCodexSessionFile,
	parseSessionMetadataLine,
	rawUsageFromEvent,
	rawUsageFromFields,
} from './parser.ts';
import { readFirstNonEmptyRolloutLine } from './reader.ts';

export type CodexFile = {
	source: CodexUsageSource;
	path: string;
	index: number;
};

type ParentReplay = {
	path?: string;
	parentId: string;
	childId?: string;
	forkedAt?: number;
	spawned: boolean;
};

type ParentUsage = {
	timestamps: number[];
	usage: RawUsage[];
	compactions: Map<string, number>;
};

export type ReplayPlan = {
	forkReplay: (childPath: string) => ForkReplayInput | undefined;
	isReplayedCompaction: (childPath: string, responseId: string | undefined) => boolean;
	lineageEdges: Array<[string, string]>;
	hasForks: boolean;
};

export const EMPTY_METADATA: SessionMetadata = {
	isSessionMeta: false,
	spawned: false,
};

export async function probeFileMetadata(files: CodexFile[]): Promise<Map<string, SessionMetadata>> {
	const entries = await Promise.all(
		files.map(async (file): Promise<[string, SessionMetadata]> => {
			try {
				const line = await readFirstNonEmptyRolloutLine(file.path);
				if (line == null) {
					return [file.path, { ...EMPTY_METADATA }];
				}
				return [file.path, parseSessionMetadataLine(line, file.path)];
			} catch {
				return [file.path, { ...EMPTY_METADATA }];
			}
		}),
	);
	return new Map(entries);
}

export async function buildReplayPlan(
	files: CodexFile[],
	metadataByPath: Map<string, SessionMetadata>,
): Promise<ReplayPlan> {
	const children = files.filter((file) => metadataByPath.get(file.path)?.parentId != null);
	const lineageEdges: Array<[string, string]> = [];
	for (const file of files) {
		const metadata = metadataByPath.get(file.path);
		if (metadata?.sessionId != null && metadata.lineageParentId != null) {
			lineageEdges.push([metadata.sessionId, metadata.lineageParentId]);
		}
	}
	if (children.length === 0) {
		return {
			forkReplay: () => undefined,
			isReplayedCompaction: () => false,
			lineageEdges,
			hasForks: false,
		};
	}

	const filesBySessionId = new Map<string, string[]>();
	for (const file of files) {
		const sessionId = metadataByPath.get(file.path)?.sessionId;
		if (sessionId == null) {
			continue;
		}
		const paths = filesBySessionId.get(sessionId) ?? [];
		paths.push(file.path);
		filesBySessionId.set(sessionId, paths);
	}
	const fileByPath = new Map(files.map((file) => [file.path, file]));
	const parentByChild = new Map<string, ParentReplay>();
	for (const child of children) {
		const metadata = metadataByPath.get(child.path)!;
		const parentId = metadata.parentId!;
		const parentPath = filesBySessionId
			.get(parentId)
			?.find((candidate) => candidate !== child.path);
		const childId =
			metadata.sessionId != null && metadata.sessionId.trim() !== ''
				? metadata.sessionId
				: undefined;
		parentByChild.set(child.path, {
			path: parentPath,
			parentId,
			childId,
			forkedAt: metadata.timestampMs,
			spawned: metadata.spawned,
		});
	}

	const parentPaths = new Set<string>();
	for (const parent of parentByChild.values()) {
		if (parent.path != null) {
			parentPaths.add(parent.path);
		}
	}
	const usageByParent = new Map<string, ParentUsage>();
	await Promise.all(
		[...parentPaths].map(async (parentPath) => {
			const file = fileByPath.get(parentPath);
			if (file == null) {
				return;
			}
			try {
				const result = await parseCodexSessionFile({
					sessionsDir: file.source.dir,
					filePath: parentPath,
					collectCompactionHistory: true,
				});
				const stream: ParentUsage = {
					timestamps: [],
					usage: [],
					compactions: result.compactions ?? new Map(),
				};
				for (const event of result.events) {
					if (event.responseId != null) {
						continue;
					}
					stream.timestamps.push(event.timestampMs);
					stream.usage.push(rawUsageFromFields(rawUsageFromEvent(event)));
				}
				usageByParent.set(parentPath, stream);
			} catch {
				usageByParent.set(parentPath, {
					timestamps: [],
					usage: [],
					compactions: new Map(),
				});
			}
		}),
	);

	const replayPrefix = (parent: ParentReplay): RawUsage[] => {
		const stream = parent.path != null ? usageByParent.get(parent.path) : undefined;
		if (stream == null) {
			return [];
		}
		if (parent.forkedAt == null) {
			return stream.usage;
		}
		const end = stream.timestamps.findIndex((timestamp) => timestamp > parent.forkedAt!);
		return end === -1 ? stream.usage : stream.usage.slice(0, end);
	};

	return {
		hasForks: true,
		lineageEdges,
		forkReplay: (childPath) => {
			const parent = parentByChild.get(childPath);
			if (parent == null) {
				return undefined;
			}
			return {
				parentUsage: replayPrefix(parent),
				...(parent.childId != null ? { childId: parent.childId } : {}),
				endsAtUsageRecord: parent.spawned,
			};
		},
		isReplayedCompaction: (childPath, responseId) => {
			if (responseId == null) {
				return false;
			}
			const parent = parentByChild.get(childPath);
			if (parent == null || parent.path == null) {
				return false;
			}
			const timestamp = usageByParent.get(parent.path)?.compactions.get(responseId);
			if (timestamp === undefined) {
				return false;
			}
			return parent.forkedAt == null || timestamp <= parent.forkedAt;
		},
	};
}
