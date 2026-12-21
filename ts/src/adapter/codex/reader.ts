import { createReadStream } from 'node:fs';
import { readFile, stat } from 'node:fs/promises';
import { StringDecoder } from 'node:string_decoder';
import zlib from 'node:zlib';

type ZstdSync = {
	zstdDecompressSync?: (data: Uint8Array) => Uint8Array;
};

type ZstdStream = {
	createZstdDecompress?: () => NodeJS.ReadableStream & AsyncIterable<Uint8Array> & {
		destroy: (error?: Error) => void;
	};
};

const MAX_BUFFERED_COMPRESSED_BYTES = 32 * 1024 * 1024;
const MAX_BUFFERED_RAW_BYTES = 64 * 1024 * 1024;

const bunZstd = (globalThis as { Bun?: { zstdDecompressSync?: (data: Uint8Array) => Uint8Array } })
	.Bun;

export function isCompressedRollout(filePath: string): boolean {
	return /\.jsonl\.zst$/i.test(filePath);
}

function zstdDecompressSync(bytes: Uint8Array): Uint8Array | null {
	if (typeof bunZstd?.zstdDecompressSync === 'function') {
		return bunZstd.zstdDecompressSync(bytes);
	}
	const decompress = (zlib as ZstdSync).zstdDecompressSync;
	return typeof decompress === 'function' ? decompress(bytes) : null;
}

function* linesFromBuffer(buffer: Uint8Array): Generator<string> {
	let start = 0;
	const length = buffer.byteLength;
	while (start < length) {
		let end = Buffer.prototype.indexOf.call(buffer, 10, start) as number;
		if (end === -1 || end > length) {
			end = length;
		}
		if (end > start && buffer[end - 1] === 13) {
			end -= 1;
		}
		if (end > start) {
			yield Buffer.from(buffer.buffer, buffer.byteOffset + start, end - start).toString('utf8');
		} else if (start < length) {
			yield '';
		}
		start = end + 1;
	}
}

async function* compressedFileChunks(filePath: string): AsyncGenerator<Uint8Array> {
	const createStream = (zlib as ZstdStream).createZstdDecompress;
	if (typeof createStream === 'function') {
		const source = createReadStream(filePath);
		const decompressor = createStream();
		source.on('error', (error) => decompressor.destroy(error));
		source.pipe(decompressor as unknown as NodeJS.WritableStream);
		for await (const chunk of decompressor) {
			yield chunk;
		}
		return;
	}
	const decompressSync = (zlib as ZstdSync).zstdDecompressSync;
	if (typeof decompressSync !== 'function') {
		throw new Error('zstd decompression is not available');
	}
	yield decompressSync(await readFile(filePath));
}

async function* rawChunks(filePath: string): AsyncGenerator<Uint8Array> {
	if (!isCompressedRollout(filePath)) {
		for await (const chunk of createReadStream(filePath)) {
			yield chunk as Uint8Array;
		}
		return;
	}
	yield* compressedFileChunks(filePath);
}

async function* streamedRolloutLines(filePath: string): AsyncGenerator<string> {
	const decoder = new StringDecoder('utf8');
	let pending = '';
	for await (const chunk of rawChunks(filePath)) {
		pending += decoder.write(Buffer.from(chunk));
		let newlineIndex = pending.indexOf('\n');
		while (newlineIndex !== -1) {
			let line = pending.slice(0, newlineIndex);
			if (line.endsWith('\r')) {
				line = line.slice(0, -1);
			}
			yield line;
			pending = pending.slice(newlineIndex + 1);
			newlineIndex = pending.indexOf('\n');
		}
	}
	pending += decoder.end();
	if (pending.length > 0) {
		if (pending.endsWith('\r')) {
			pending = pending.slice(0, -1);
		}
		yield pending;
	}
}

export async function* iterateRolloutLines(filePath: string): AsyncGenerator<string> {
	const compressed = isCompressedRollout(filePath);
	let size: number;
	try {
		size = (await stat(filePath)).size;
	} catch {
		yield* streamedRolloutLines(filePath);
		return;
	}
	const limit = compressed ? MAX_BUFFERED_COMPRESSED_BYTES : MAX_BUFFERED_RAW_BYTES;
	if (size <= limit) {
		try {
			const bytes = await readFile(filePath);
			if (!compressed) {
				yield* linesFromBuffer(bytes);
				return;
			}
			const decompressed = zstdDecompressSync(bytes);
			if (decompressed != null) {
				yield* linesFromBuffer(decompressed);
				return;
			}
		} catch {
			// Fall through to the streaming reader for torn or concatenated frames.
		}
	}
	yield* streamedRolloutLines(filePath);
}

export async function readFirstNonEmptyRolloutLine(filePath: string): Promise<string | undefined> {
	const decoder = new StringDecoder('utf8');
	let pending = '';
	try {
		for await (const chunk of rawChunks(filePath)) {
			pending += decoder.write(Buffer.from(chunk));
			let newlineIndex = pending.indexOf('\n');
			while (newlineIndex !== -1) {
				let line = pending.slice(0, newlineIndex);
				if (line.endsWith('\r')) {
					line = line.slice(0, -1);
				}
				if (line.trim() !== '') {
					return line;
				}
				pending = pending.slice(newlineIndex + 1);
				newlineIndex = pending.indexOf('\n');
			}
		}
	} catch {
		// Keep any complete line decoded before a torn compressed frame.
	}
	pending += decoder.end();
	if (pending.trim() !== '') {
		return pending.endsWith('\r') ? pending.slice(0, -1) : pending;
	}
	return undefined;
}
