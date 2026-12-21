import { Buffer } from 'node:buffer';
import { closeSync, fstatSync, openSync, readSync } from 'node:fs';
import { isRecord } from '@ccusage/internal/json-values';
import { decodeJSONLRecord, readJSONLBlocksSync } from '@ccusage/internal/jsonl-blocks';
import { parseTsTimestamp } from '@ccusage/internal/timestamp';
import { usageEnvelope } from './envelope.ts';

const HEAD_BYTES = 4096;
const READ_LIMIT = 1024 * 1024;
const TAIL_BYTES = 16 * 1024;

function firstSession(block: Buffer): string | undefined {
	let start = 0;
	while (start < block.length) {
		const newline = block.indexOf(10, start);
		const end = newline === -1 ? block.length : newline;
		const record = decodeJSONLRecord(block, start, end);
		start = end + 1;
		if (
			record != null &&
			typeof record === 'object' &&
			'sessionId' in record &&
			typeof record.sessionId === 'string'
		) {
			return record.sessionId;
		}
	}
	return undefined;
}

function recordedSession(
	file: string,
	fd: number,
	size: number,
	scratch: Buffer,
): string | undefined {
	const n = readSync(fd, scratch, 0, Math.min(size, HEAD_BYTES), 0);
	const head = scratch.subarray(0, n);
	const first = firstSession(n === size ? head : head.subarray(0, head.lastIndexOf(10) + 1));
	if (first != null || n === size) {
		return first;
	}
	for (const block of readJSONLBlocksSync(file)) {
		const id = firstSession(block);
		if (id != null) {
			return id;
		}
	}
	return undefined;
}

function judgeTimestamps(tail: Buffer, start: number, threshold: number): boolean | undefined {
	const text = tail.toString('latin1', start);
	if (!text.includes('"timestamp"') && !text.includes('\\u00')) return undefined;
	let dated = false;
	while (start < tail.length) {
		const newline = tail.indexOf(10, start);
		const end = newline === -1 ? tail.length : newline;
		const row = decodeJSONLRecord(tail, start, end);
		start = end + 1;
		if (!isRecord(row)) continue;
		const timestamp = usageEnvelope(row)?.timestamp ?? row.timestamp;
		if (typeof timestamp !== 'string') continue;
		const time = parseTsTimestamp(timestamp);
		if (time == null) continue;
		if (time >= threshold) return true;
		dated = true;
	}
	return dated ? false : undefined;
}

function recentTail(fd: number, size: number, scratch: Buffer, threshold: number): boolean {
	let end = size;
	// Include the preceding newline when a record begins exactly at the window boundary.
	let window = TAIL_BYTES + 1;
	let partial = 0;
	while (end > 0) {
		const offset = Math.max(0, end - window);
		const n = end - offset;
		if (partial > 0) scratch.copyWithin(n, 0, partial);
		if (readSync(fd, scratch, 0, n, offset) !== n) return true;
		const tail = scratch.subarray(0, n + partial);
		const newline = offset === 0 ? -1 : tail.indexOf(10);
		partial = offset === 0 ? 0 : newline === -1 ? tail.length : newline;
		const result = judgeTimestamps(
			tail,
			offset === 0 ? 0 : Math.min(partial + 1, tail.length),
			threshold,
		);
		if (result != null) return result;
		if (partial > READ_LIMIT) return true;
		end = offset;
		window = Math.min(window * 2, READ_LIMIT);
	}
	return false;
}

export type SessionProbe = { recorded?: string; live: boolean };

export function probeSessionFiles(files: string[], threshold: number): SessionProbe[] {
	const scratch = Buffer.allocUnsafe(2 * READ_LIMIT);
	return files.map((file) => {
		let fd: number | undefined;
		try {
			fd = openSync(file, 'r');
			const { size, mtimeMs } = fstatSync(fd);
			if (size <= TAIL_BYTES + 1) {
				if (readSync(fd, scratch, 0, size, 0) !== size) return { live: true };
				const content = scratch.subarray(0, size);
				return {
					recorded: firstSession(content),
					live: mtimeMs >= threshold || judgeTimestamps(content, 0, threshold) === true,
				};
			}
			return {
				recorded: recordedSession(file, fd, size, scratch),
				live: mtimeMs >= threshold || recentTail(fd, size, scratch, threshold),
			};
		} catch {
			return { live: true };
		} finally {
			if (fd != null) closeSync(fd);
		}
	});
}

export function selectSessionFiles<T>(
	items: T[],
	getPath: (item: T) => string,
	pathSession: (file: string) => string,
	probes: SessionProbe[],
): T[] {
	const parents = new Map<string, string>();
	function root(id: string): string {
		const initial = id;
		let parent = parents.get(id);
		while (parent != null) {
			id = parent;
			parent = parents.get(id);
		}
		if (initial !== id) parents.set(initial, id);
		return id;
	}

	// A copied transcript joins the session recorded in its contents to the one in its path.
	const live = new Set<string>();
	const sessions = items.map((item, index) => {
		const file = getPath(item);
		const id = pathSession(file);
		const session = id === 'unknown' ? file : id;
		const probe = probes[index]!;
		if (probe.recorded != null && probe.recorded !== session) {
			const left = root(session);
			const right = root(probe.recorded);
			if (left !== right) {
				parents.set(left, right);
			}
		}
		if (probe.live) {
			live.add(session);
		}
		return session;
	});
	const groups = new Set(Array.from(live, root));
	return items.filter((_, index) => groups.has(root(sessions[index]!)));
}
