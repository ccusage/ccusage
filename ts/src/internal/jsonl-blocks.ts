import { Buffer } from 'node:buffer';
import { closeSync, createReadStream, openSync, readSync } from 'node:fs';
import { isMainThread } from 'node:worker_threads';
import { readBufferedBytesFile } from './fs.ts';

const BLOCK_BYTES = 256 * 1024;
let spare: Buffer | undefined;

// Workers consume each block before advancing. A second reader must never overwrite a live view.
export function* readJSONLBlocksSync(filePath: string): Generator<Buffer, void> {
	const fd = openSync(filePath, 'r');
	const scratch = spare ?? Buffer.allocUnsafe(BLOCK_BYTES);
	spare = undefined;
	let buffer = scratch;
	let used = 0;
	try {
		while (true) {
			const count = readSync(fd, buffer, used, buffer.length - used, null);
			if (count === 0) {
				if (used > 0) {
					yield buffer.subarray(0, used);
				}
				return;
			}
			used += count;
			if (used < buffer.length) {
				continue;
			}
			const end = buffer.lastIndexOf(10) + 1;
			if (end === 0) {
				const larger = Buffer.allocUnsafe(buffer.length * 2);
				buffer.copy(larger);
				buffer = larger;
				continue;
			}
			yield buffer.subarray(0, end);
			used -= end;
			const next = used < scratch.length ? scratch : buffer;
			buffer.copy(next, 0, end);
			buffer = next;
		}
	} finally {
		spare = scratch;
		closeSync(fd);
	}
}

export async function* completeJSONLBlocks(chunks: AsyncIterable<Buffer>): AsyncGenerator<Buffer> {
	const pending: Buffer[] = [];
	for await (const chunk of chunks) {
		let start = 0;
		if (pending.length > 0) {
			start = chunk.indexOf(10) + 1;
			if (start === 0) {
				pending.push(chunk);
				continue;
			}
			pending.push(chunk.subarray(0, start));
			yield Buffer.concat(pending);
			pending.length = 0;
		}
		const end = chunk.lastIndexOf(10) + 1;
		if (end > start) {
			yield chunk.subarray(start, end);
		}
		if (end < chunk.length) {
			pending.push(chunk.subarray(end));
		}
	}
	if (pending.length > 0) {
		yield Buffer.concat(pending);
	}
}

export function decodeJSONLRecord(bytes: Buffer, start: number, end: number): unknown {
	if (typeof Bun !== 'undefined') {
		const { values, done } = Bun.JSONL.parseChunk(bytes, start, end);
		return done && values.length === 1 ? values[0] : undefined;
	}
	try {
		return JSON.parse(bytes.toString('utf8', start, end)) as unknown;
	} catch {
		return undefined;
	}
}

type SelectRow = (line: string, block: Buffer, start: number, end: number) => boolean;

export function parseSelectedRows(
	block: Buffer,
	include: SelectRow,
	visit: (value: unknown) => void,
): void {
	// Latin-1 preserves byte offsets. Decode only selected records as UTF-8.
	const text = block.toString('latin1');
	let used = 0;
	let count = 0;
	let start = 0;
	while (start < text.length) {
		const newline = text.indexOf('\n', start);
		const end = newline === -1 ? text.length : newline + 1;
		const line = text.slice(start, end);
		if (include(line, block, start, end) || line.includes('\\u00')) {
			block.copyWithin(used, start, end);
			used += end - start;
			count++;
		}
		start = end;
	}
	if (count === 0) {
		return;
	}
	if (typeof Bun !== 'undefined') {
		const { values, done } = Bun.JSONL.parseChunk(block, 0, used);
		if (done && values.length === count) {
			for (const value of values) {
				visit(value);
			}
			return;
		}
	}

	// A torn or malformed row must not hide later records or consume a neighbouring line.
	for (const line of block.toString('utf8', 0, used).split('\n')) {
		let value: unknown;
		try {
			value = JSON.parse(line);
		} catch {
			continue;
		}
		visit(value);
	}
}

export async function processJSONLValues(
	filePath: string,
	marker: string | SelectRow,
	visit: (value: unknown) => void,
): Promise<void> {
	if (marker === '') {
		return;
	}
	const include = typeof marker === 'string' ? (line: string) => line.includes(marker) : marker;
	if (!isMainThread) {
		for (const block of readJSONLBlocksSync(filePath)) {
			parseSelectedRows(block, include, visit);
		}
		return;
	}
	const bytes = await readBufferedBytesFile(filePath, { maxBufferedBytes: 2 * 1024 * 1024 });
	if (bytes != null) {
		parseSelectedRows(
			Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength),
			include,
			visit,
		);
		return;
	}
	const source = createReadStream(filePath, { highWaterMark: BLOCK_BYTES });
	for await (const block of completeJSONLBlocks(source)) {
		parseSelectedRows(block, include, visit);
	}
}
