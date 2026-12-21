import { createReadStream } from 'node:fs';
import { readFile } from 'node:fs/promises';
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

export function isCompressedRollout(filePath: string): boolean {
	return /\.jsonl\.zst$/i.test(filePath);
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

export async function* iterateRolloutLines(filePath: string): AsyncGenerator<string> {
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

export async function readFirstNonEmptyRolloutLine(filePath: string): Promise<string | undefined> {
	for await (const line of iterateRolloutLines(filePath)) {
		if (line.trim() !== '') {
			return line;
		}
	}
	return undefined;
}
