import { readdir } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import process from 'node:process';
import { collectFilesRecursive } from '@ccusage/internal/fs';

export const GROK_HOME_ENV = 'GROK_HOME';

function getHomeDirectory(): string {
	return process.env.HOME?.trim() || process.env.USERPROFILE?.trim() || os.homedir();
}

export function getGrokHomePath(): string {
	const envPath = process.env[GROK_HOME_ENV]?.trim();
	if (envPath != null && envPath !== '') {
		return path.resolve(envPath);
	}
	return path.join(getHomeDirectory(), '.grok');
}

export function getGrokSessionsPath(): string {
	return path.join(getGrokHomePath(), 'sessions');
}

export async function discoverGrokSessionFiles(): Promise<string[]> {
	const files = await collectFilesRecursive(getGrokSessionsPath(), { extension: '.jsonl' });
	return files.filter((file) => path.basename(file) === 'updates.jsonl');
}

async function hasUpdatesJsonl(directory: string): Promise<boolean> {
	let entries;
	try {
		entries = await readdir(directory, { withFileTypes: true });
	} catch (error) {
		const code =
			typeof error === 'object' && error != null && 'code' in error
				? (error as { code?: string }).code
				: undefined;
		if (code === 'ENOENT' || code === 'ENOTDIR' || code === 'EACCES' || code === 'EPERM') {
			return false;
		}
		throw error;
	}

	for (const entry of entries) {
		if (entry.isFile() && entry.name === 'updates.jsonl') {
			return true;
		}
		if (entry.isDirectory() && (await hasUpdatesJsonl(path.join(directory, entry.name)))) {
			return true;
		}
	}
	return false;
}

export async function detectGrok(): Promise<boolean> {
	return hasUpdatesJsonl(getGrokSessionsPath());
}
