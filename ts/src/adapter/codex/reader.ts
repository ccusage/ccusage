import { createReadStream } from 'node:fs';
import { isMainThread } from 'node:worker_threads';
import zlib from 'node:zlib';
import { readBufferedBytesFile } from '@ccusage/internal/fs';
import {
	completeJSONLBlocks,
	decodeJSONLRecord,
	parseSelectedRows,
	readJSONLBlocksSync,
} from '@ccusage/internal/jsonl-blocks';

const MAX_BUFFERED_COMPRESSED_BYTES = 1024 * 1024;
const MAX_BUFFERED_RAW_BYTES = 8 * 1024 * 1024;

function isCompressedRollout(filePath: string): boolean {
	return filePath.endsWith('.jsonl.zst');
}

async function* rawChunks(filePath: string): AsyncGenerator<Buffer> {
	const source = createReadStream(filePath, { highWaterMark: 512 * 1024 });
	if (!isCompressedRollout(filePath)) {
		yield* source;
		return;
	}
	const decompressor = zlib.createZstdDecompress({ chunkSize: 256 * 1024 });
	source.on('error', (error) => decompressor.destroy(error));
	try {
		yield* source.pipe(decompressor);
	} catch (error) {
		// An active archive can end inside a frame. Keep completed records.
		if (!(error instanceof Error && 'code' in error && error.code === 'Z_BUF_ERROR')) {
			throw error;
		}
	} finally {
		source.destroy();
	}
}

async function readRolloutBuffer(filePath: string): Promise<Buffer | null> {
	const compressed = isCompressedRollout(filePath);
	const bytes = await readBufferedBytesFile(filePath, {
		maxBufferedBytes: compressed ? MAX_BUFFERED_COMPRESSED_BYTES : MAX_BUFFERED_RAW_BYTES,
	});
	if (bytes == null) {
		return null;
	}
	if (!compressed) {
		return Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength);
	}
	try {
		return zlib.zstdDecompressSync(bytes, { maxOutputLength: MAX_BUFFERED_RAW_BYTES });
	} catch {
		return null;
	}
}

function mayContainUsage(line: string): boolean {
	return (
		line.includes('"token_') ||
		line.includes('"usage"') ||
		line.includes('"turn_context"') ||
		line.includes('"compacted"') ||
		line.includes('"thread_settings_applied"')
	);
}

export async function visitRolloutValues(
	filePath: string,
	visit: (value: unknown, first: boolean) => void,
): Promise<void> {
	let first = true;
	const emit = (value: unknown) => visit(value, false);
	const consumeBlock = (buffer: Buffer): void => {
		let start = 0;
		while (first && start < buffer.length) {
			const newline = buffer.indexOf(10, start);
			const end = newline === -1 ? buffer.length : newline + 1;
			if (buffer.toString('utf8', start, end).trim() !== '') {
				first = false;
				visit(decodeJSONLRecord(buffer, start, end), true);
			}
			start = end;
		}
		if (start < buffer.length) {
			parseSelectedRows(start === 0 ? buffer : buffer.subarray(start), mayContainUsage, emit);
		}
	};
	try {
		await readRollout(filePath, consumeBlock);
	} catch (error) {
		// Codex can compress or restore a rollout between discovery and opening it.
		if (!first || !(error instanceof Error && 'code' in error && error.code === 'ENOENT')) {
			throw error;
		}
		const alternate = isCompressedRollout(filePath) ? filePath.slice(0, -4) : filePath + '.zst';
		await readRollout(alternate, consumeBlock);
	}
}

async function readRollout(filePath: string, consumeBlock: (block: Buffer) => void): Promise<void> {
	if (!isMainThread && !isCompressedRollout(filePath)) {
		for (const block of readJSONLBlocksSync(filePath)) {
			consumeBlock(block);
		}
		return;
	}
	const buffer = await readRolloutBuffer(filePath);
	if (buffer != null) {
		consumeBlock(buffer);
		return;
	}

	for await (const block of completeJSONLBlocks(rawChunks(filePath))) {
		consumeBlock(block);
	}
}
