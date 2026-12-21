import type { CodexUsageSource } from './paths.ts';
import type { DedupedCodexUsage } from './dedupe.ts';
import { collectCodexUsageFileGroups } from './paths.ts';
import { CodexDedupe, createProvenance } from './dedupe.ts';
import { parseCodexSessionFile } from './parser.ts';
import { buildReplayPlan, probeFileMetadata, type CodexFile } from './replay.ts';

export async function loadCodexDedupedUsage(): Promise<DedupedCodexUsage[]> {
	const groups = await collectCodexUsageFileGroups();
	const files: CodexFile[] = [];
	for (const group of groups) {
		const source: CodexUsageSource = group.source;
		for (const filePath of group.files) {
			files.push({ source, path: filePath, index: files.length });
		}
	}
	if (files.length === 0) {
		return [];
	}

	const metadataByPath = await probeFileMetadata(files);
	const plan = await buildReplayPlan(files, metadataByPath);
	const results = await Promise.all(
		files.map(async (file) => {
			try {
				const forkReplay = plan.forkReplay(file.path);
				const parsed = await parseCodexSessionFile({
					sessionsDir: file.source.dir,
					filePath: file.path,
					...(forkReplay != null ? { forkReplay } : {}),
				});
				return parsed.events;
			} catch {
				return [];
			}
		}),
	);

	const dedupe = new CodexDedupe();
	dedupe.recordLineageEdges(plan.lineageEdges);
	for (let index = 0; index < files.length; index++) {
		const file = files[index]!;
		const provenance = createProvenance(file.index, 0);
		const events = results[index]!;
		for (const event of events) {
			if (plan.isReplayedCompaction(file.path, event.responseId)) {
				continue;
			}
			dedupe.record(event, provenance);
		}
		const metadata = metadataByPath.get(file.path);
		if (metadata != null) {
			dedupe.recordLineage(provenance, metadata);
		}
	}
	return dedupe.intoUsage();
}
