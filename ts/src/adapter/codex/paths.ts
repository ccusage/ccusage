import os from 'node:os';
import path from 'node:path';
import process from 'node:process';
import { isDirectorySyncSafe, collectFilesRecursive, hasFileRecursive } from '@ccusage/internal/fs';
import { compareStrings } from '@ccusage/internal/sort';
import { createFixture } from 'fs-fixture';
import { normalizePathList } from '../path-list.ts';

export const CODEX_HOME_ENV = 'CODEX_HOME';
const DEFAULT_CODEX_DIR = path.join(os.homedir(), '.codex');
const SESSION_SUBDIR = 'sessions';
const ARCHIVED_SESSION_SUBDIR = 'archived_sessions';

export type CodexUsageSource = {
	dir: string;
	dedupeScope: string;
};

export type CodexUsageFileGroup = {
	source: CodexUsageSource;
	files: string[];
};

export function getCodexHomePaths(): string[] {
	return normalizePathList(process.env[CODEX_HOME_ENV], [DEFAULT_CODEX_DIR]);
}

export function getCodexUsageSources(): CodexUsageSource[] {
	const sources: CodexUsageSource[] = [];
	const seen = new Set<string>();
	for (const home of getCodexHomePaths()) {
		const sessions = path.join(home, SESSION_SUBDIR);
		const archived = path.join(home, ARCHIVED_SESSION_SUBDIR);
		let found = false;
		for (const dir of [sessions, archived]) {
			if (isDirectorySyncSafe(dir)) {
				if (!seen.has(dir)) {
					seen.add(dir);
					sources.push({ dir, dedupeScope: home });
				}
				found = true;
			}
		}
		if (!found && !seen.has(home)) {
			seen.add(home);
			sources.push({ dir: home, dedupeScope: home });
		}
	}
	return sources;
}

export function getCodexSessionsPaths(): string[] {
	return getCodexUsageSources().map((source) => source.dir);
}

export function getCodexSessionsPath(): string {
	return getCodexSessionsPaths()[0] ?? path.join(getCodexHomePaths()[0] ?? DEFAULT_CODEX_DIR, SESSION_SUBDIR);
}

export function isCodexRolloutFile(filePath: string): boolean {
	return /.jsonl$/i.test(filePath) || /.jsonl\.zst$/i.test(filePath);
}

function uncompressedRelativePath(relativePath: string): string {
	return relativePath.endsWith('.zst') ? relativePath.slice(0, -4) : relativePath;
}

export async function collectCodexUsageFileGroups(): Promise<CodexUsageFileGroup[]> {
	const sources = getCodexUsageSources();
	const groups: CodexUsageFileGroup[] = sources.map((source) => ({ source, files: [] }));
	const seenFiles = new Set<string>();
	for (let groupIndex = 0; groupIndex < sources.length; groupIndex++) {
		const source = sources[groupIndex]!;
		const [plainFiles, compressedFiles] = await Promise.all([
			collectFilesRecursive(source.dir, { extension: '.jsonl' }),
			collectFilesRecursive(source.dir, { extension: '.jsonl.zst' }),
		]);
		const files = [...plainFiles, ...compressedFiles]
			.filter(isCodexRolloutFile)
			.sort(compareStrings);
		for (const file of files) {
			const relative = path.relative(source.dir, file).split(path.sep).join('/');
			const key = `${source.dedupeScope}\0${uncompressedRelativePath(relative)}`;
			if (seenFiles.has(key)) {
				continue;
			}
			seenFiles.add(key);
			groups[groupIndex]!.files.push(file);
		}
	}
	return groups;
}

export async function detectCodex(): Promise<boolean> {
	const sources = getCodexUsageSources();
	const results = await Promise.all(
		sources.flatMap((source) => [
			hasFileRecursive(source.dir, { extension: '.jsonl' }),
			hasFileRecursive(source.dir, { extension: '.jsonl.zst' }),
		]),
	);
	return results.some(Boolean);
}

if (import.meta.vitest != null) {
	describe('Codex path discovery', () => {
		afterEach(() => {
			vi.unstubAllEnvs();
		});

		it('uses CODEX_HOME sessions when CODEX_HOME points to an existing Codex directory', async () => {
			await using fixture = await createFixture({
				sessions: {
					nested: {
						'session.jsonl': '{}',
					},
				},
			});
			vi.stubEnv(CODEX_HOME_ENV, fixture.path);

			expect(getCodexSessionsPath()).toBe(fixture.getPath('sessions'));
			await expect(detectCodex()).resolves.toBe(true);
		});

		it('discovers archived sessions and compressed rollouts', async () => {
			await using fixture = await createFixture({
				sessions: {
					nested: {
						'session.jsonl': '{}',
					},
				},
				archived_sessions: {
					'archived.jsonl.zst': 'z',
				},
			});
			vi.stubEnv(CODEX_HOME_ENV, fixture.path);

			expect(getCodexSessionsPaths()).toEqual([
				fixture.getPath('sessions'),
				fixture.getPath('archived_sessions'),
			]);
			const groups = await collectCodexUsageFileGroups();
			expect(groups.flatMap((group) => group.files)).toEqual([
				fixture.getPath('sessions/nested/session.jsonl'),
				fixture.getPath('archived_sessions/archived.jsonl.zst'),
			]);
		});

		it('stops Codex detection with false for missing sessions directories', async () => {
			await using fixture = await createFixture({});
			vi.stubEnv(CODEX_HOME_ENV, fixture.path);

			await expect(detectCodex()).resolves.toBe(false);
		});

		it('returns session directories for comma-separated CODEX_HOME entries', async () => {
			await using fixture1 = await createFixture({
				sessions: {},
			});
			await using fixture2 = await createFixture({
				sessions: {},
			});
			vi.stubEnv(CODEX_HOME_ENV, `${fixture1.path}, ,${fixture2.path},`);

			expect(getCodexSessionsPaths()).toEqual([
				fixture1.getPath('sessions'),
				fixture2.getPath('sessions'),
			]);
		});
	});
}
