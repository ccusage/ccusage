import { stat } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { createResultSlots } from './array.ts';

export type IndexedWorkerItem<T> = {
	index: number;
	item: T;
};

export type IndexedWorkerData<TKind extends string, TItem> = {
	kind: TKind;
	items: Array<IndexedWorkerItem<TItem>>;
};

export type IndexedWorkerResult<TResult> = {
	index: number;
	result: TResult;
};

export type IndexedWorkerResultsMessage<TResult> = {
	results: Array<IndexedWorkerResult<TResult>>;
};

export type FileWorkerLike<TResult> = {
	once: ((
		event: 'message',
		listener: (message: IndexedWorkerResultsMessage<TResult>) => void,
	) => FileWorkerLike<TResult>) &
		((event: 'error', listener: (error: Error) => void) => FileWorkerLike<TResult>) &
		((event: 'exit', listener: (code: number) => void) => FileWorkerLike<TResult>);
};

export function getDefaultWorkerThreadCount(
	itemCount: number,
	options: {
		maxWorkers?: number;
		preferMoreWorkers?: boolean;
		reserveParallelism?: number;
	} = {},
): number {
	const available = Math.max(1, os.availableParallelism() - (options.reserveParallelism ?? 1));
	const workerCount = Math.min(
		options.preferMoreWorkers === true ? Math.ceil(available * 0.75) : Math.ceil(available / 2),
		options.maxWorkers ?? 12,
	);
	return Math.min(itemCount, Math.max(1, workerCount));
}

export function getFileWorkerThreadCount(options: {
	itemCount: number;
	isMainThread: boolean;
	minItems?: number;
	envValue?: string;
	isTest?: boolean;
	maxWorkers?: number;
	preferMoreWorkers?: boolean;
	reserveParallelism?: number;
}): number {
	if (
		options.itemCount < (options.minItems ?? 64) ||
		!options.isMainThread ||
		options.isTest === true
	) {
		return 0;
	}

	const configured = Number.parseInt(options.envValue ?? '', 10);
	if (Number.isFinite(configured)) {
		if (configured <= 0) {
			return 0;
		}
		return Math.min(options.itemCount, configured);
	}

	return getDefaultWorkerThreadCount(options.itemCount, {
		maxWorkers: options.maxWorkers,
		preferMoreWorkers: options.preferMoreWorkers,
		reserveParallelism: options.reserveParallelism,
	});
}

export async function chunkIndexedItemsByFileSize<T>(
	items: Array<IndexedWorkerItem<T>>,
	chunkCount: number,
	getFilePath: (item: T) => string,
	minBytesPerWorker?: number,
): Promise<Array<Array<IndexedWorkerItem<T>>>> {
	if (!Number.isInteger(chunkCount) || chunkCount <= 0 || items.length === 0) {
		return [];
	}

	const weightedItems = await Promise.all(
		items.map(async (item) => {
			try {
				return { item, weight: (await stat(getFilePath(item.item))).size };
			} catch {
				return { item, weight: 0 };
			}
		}),
	);

	weightedItems.sort((a, b) => b.weight - a.weight || a.item.index - b.item.index);

	let count = chunkCount;
	if (minBytesPerWorker != null) {
		// A worker cannot finish sooner than it takes to read the largest unsplittable file.
		const target = Math.max(minBytesPerWorker, weightedItems[0]!.weight);
		const total = weightedItems.reduce((sum, { weight }) => sum + weight, 0);
		if (total > 0) {
			count = Math.min(chunkCount, Math.ceil(total / target));
		}
	}
	const chunks: Array<Array<IndexedWorkerItem<T>>> = Array.from({ length: count }, () => []);
	const chunkWeights = Array.from<number>({ length: count }).fill(0);
	for (const { item, weight } of weightedItems) {
		let targetIndex = 0;
		for (let index = 1; index < chunkWeights.length; index++) {
			if (
				chunkWeights[index]! < chunkWeights[targetIndex]! ||
				(chunkWeights[index] === chunkWeights[targetIndex] &&
					chunks[index]!.length < chunks[targetIndex]!.length)
			) {
				targetIndex = index;
			}
		}
		chunks[targetIndex]!.push(item);
		chunkWeights[targetIndex]! += weight;
	}

	return chunks.filter((chunk) => chunk.length > 0);
}

/**
 * Maps items with bounded concurrency while preserving input order.
 *
 * @param items - Items to map.
 * @param concurrency - Maximum number of mapper calls running at once.
 * @param mapper - Async mapper called with the item and its original index.
 * @returns Mapped results in the same order as the input items.
 */
export async function mapWithConcurrency<TItem, TResult>(
	items: readonly TItem[],
	concurrency: number,
	mapper: (item: TItem, index: number) => Promise<TResult>,
): Promise<TResult[]> {
	if (items.length === 0) {
		return [];
	}

	const requestedConcurrency = Math.floor(concurrency);
	const workerCount = Number.isFinite(requestedConcurrency)
		? Math.max(1, Math.min(items.length, requestedConcurrency))
		: 1;
	const entries = items.map((item, index) => ({ item, index }));
	const results = createResultSlots<TResult>(items.length);
	let nextIndex = 0;

	await Promise.all(
		Array.from({ length: workerCount }, async () => {
			while (true) {
				const entry = entries[nextIndex++];
				if (entry == null) {
					return;
				}
				results[entry.index] = await mapper(entry.item, entry.index);
			}
		}),
	);

	return results;
}

/**
 * Runs indexed items through file workers and restores results to input order.
 *
 * @param options - Worker collection options.
 * @param options.items - Items to process.
 * @param options.workerCount - Maximum number of workers to launch.
 * @param options.minBytesPerWorker - Target minimum file size per worker for automatic sizing.
 * @param options.errorMessage - Error message used when a worker exits unsuccessfully.
 * @param options.createWorkerData - Creates worker data for each item chunk.
 * @param options.createWorker - Creates a worker with a statically discoverable entry point.
 * @returns Ordered worker results, or null to use the in-process path.
 */
export async function collectIndexedFileWorkerResults<
	TItem extends string | { filePath: string },
	TResult,
	TWorkerData,
>(options: {
	items: TItem[];
	workerCount: number;
	minBytesPerWorker?: number;
	errorMessage: string;
	createWorkerData: (items: Array<IndexedWorkerItem<TItem>>) => TWorkerData;
	createWorker: (workerData: TWorkerData) => FileWorkerLike<TResult>;
}): Promise<TResult[] | null> {
	if (options.workerCount === 0) {
		return null;
	}

	const indexedItems = options.items.map<IndexedWorkerItem<TItem>>((item, index) => ({
		index,
		item,
	}));
	const chunks = await chunkIndexedItemsByFileSize(
		indexedItems,
		options.workerCount,
		(item) => (typeof item === 'string' ? item : item.filePath),
		options.minBytesPerWorker,
	);
	if (options.minBytesPerWorker != null && chunks.length < 2) {
		return null;
	}
	return collectIndexedWorkerResults(
		chunks,
		(chunk) => options.createWorker(options.createWorkerData(chunk)),
		options.errorMessage,
	);
}

function receiveResults<TResult>(
	worker: FileWorkerLike<TResult>,
	ordered: TResult[],
	errorMessage: string,
	remaining: number,
	sendNext?: () => number,
): Promise<void> {
	return new Promise((resolve, reject) => {
		function receive(message: IndexedWorkerResultsMessage<TResult>): void {
			for (const { index, result } of message.results) ordered[index] = result;
			try {
				remaining -= message.results.length;
				if (remaining < 0) throw new Error('Worker returned more results than assigned');
				if (remaining === 0) remaining = sendNext?.() ?? 0;
				if (remaining > 0) worker.once('message', receive);
				else resolve();
			} catch (error) {
				reject(error);
			}
		}
		worker.once('message', receive);
		worker.once('error', reject);
		worker.once('exit', (code) => {
			if (remaining === 0) return;
			reject(
				new Error(
					code === 0
						? 'Worker exited before sending results'
						: errorMessage.replace('{code}', String(code)),
				),
			);
		});
	});
}

export async function collectIndexedWorkerResults<TItem, TResult>(
	chunks: Array<Array<IndexedWorkerItem<TItem>>>,
	start: (chunk: Array<IndexedWorkerItem<TItem>>) => FileWorkerLike<TResult>,
	errorMessage: string,
): Promise<TResult[]> {
	const count = chunks.reduce((size, chunk) => size + chunk.length, 0);
	const ordered = createResultSlots<TResult>(count);
	await Promise.all(
		chunks.map(async (chunk) => receiveResults(start(chunk), ordered, errorMessage, chunk.length)),
	);
	return ordered;
}

type BatchWorker<TItem, TResult> = FileWorkerLike<TResult> & {
	postMessage: (items: IndexedWorkerItem<TItem>[]) => void;
	terminate: () => Promise<number>;
};

export async function collectIndexedWorkerBatches<TItem, TResult>(
	items: IndexedWorkerItem<TItem>[],
	workerCount: number,
	batchSize: number,
	start: (batch: IndexedWorkerItem<TItem>[]) => BatchWorker<TItem, TResult>,
	errorMessage: string,
): Promise<TResult[]> {
	if (
		!Number.isInteger(batchSize) ||
		batchSize < 1 ||
		!Number.isInteger(workerCount) ||
		workerCount < 1
	) {
		throw new RangeError('Worker count and batch size must be positive integers');
	}
	const ordered = createResultSlots<TResult>(items.length);
	const workers: BatchWorker<TItem, TResult>[] = [];
	let offset = 0;
	function take() {
		const batch = items.slice(offset, offset + batchSize);
		offset += batchSize;
		return batch;
	}

	try {
		const count = Math.min(workerCount, Math.ceil(items.length / batchSize));
		const pending = Array.from({ length: count }, async () => {
			const initial = take();
			const worker = start(initial);
			workers.push(worker);
			return receiveResults(worker, ordered, errorMessage, initial.length, () => {
				if (offset >= items.length) return 0;
				const next = take();
				worker.postMessage(next);
				return next.length;
			});
		});
		await Promise.all(pending);
		return ordered;
	} finally {
		await Promise.allSettled(workers.map((worker) => worker.terminate()));
	}
}

if (import.meta.vitest != null) {
	const { createFixture } = await import('fs-fixture');

	describe('getFileWorkerThreadCount', () => {
		it('allows workers from any main-thread entrypoint', () => {
			expect(
				getFileWorkerThreadCount({
					itemCount: 100,
					isMainThread: true,
					envValue: '3',
				}),
			).toBe(3);
		});

		it('prevents workers from starting nested workers', () => {
			expect(
				getFileWorkerThreadCount({
					itemCount: 100,
					isMainThread: false,
				}),
			).toBe(0);
		});

		it('honors explicit worker count', () => {
			expect(
				getFileWorkerThreadCount({
					itemCount: 100,
					isMainThread: true,
					envValue: '4',
				}),
			).toBe(4);
		});

		it('allows callers to keep all available cores eligible', () => {
			vi.spyOn(os, 'availableParallelism').mockReturnValue(11);

			expect(
				getDefaultWorkerThreadCount(100, {
					maxWorkers: 9,
					reserveParallelism: 0,
				}),
			).toBe(6);
			expect(
				getDefaultWorkerThreadCount(100, {
					maxWorkers: 9,
					preferMoreWorkers: true,
					reserveParallelism: 0,
				}),
			).toBe(9);
		});
	});

	describe('chunkIndexedItemsByFileSize', () => {
		it('returns no chunks for non-positive chunk counts', async () => {
			await expect(
				chunkIndexedItemsByFileSize([{ index: 0, item: '/missing.jsonl' }], 0, (item) => item),
			).resolves.toEqual([]);
		});
	});

	describe('mapWithConcurrency', () => {
		it('falls back to one active mapper for invalid concurrency', async () => {
			const visited: number[] = [];

			await expect(
				mapWithConcurrency([1, 2], Number.NaN, async (item) => {
					visited.push(item);
					return item;
				}),
			).resolves.toEqual([1, 2]);
			expect(visited).toEqual([1, 2]);
		});

		it('preserves input order while limiting active work', async () => {
			let active = 0;
			let maxActive = 0;
			const releaseWaiters: Array<() => void> = [];

			const resultsPromise = mapWithConcurrency([1, 2, 3, 4], 2, async (item) => {
				active++;
				maxActive = Math.max(maxActive, active);
				await new Promise<void>((resolve) => {
					releaseWaiters.push(resolve);
				});
				active--;
				return item * 10;
			});

			while (releaseWaiters.length < 2) {
				await new Promise<void>((resolve) => {
					queueMicrotask(resolve);
				});
			}
			expect(maxActive).toBe(2);

			for (const release of releaseWaiters.splice(0)) {
				release();
			}
			while (releaseWaiters.length < 2) {
				await new Promise<void>((resolve) => {
					queueMicrotask(resolve);
				});
			}
			for (const release of releaseWaiters.splice(0)) {
				release();
			}

			await expect(resultsPromise).resolves.toEqual([10, 20, 30, 40]);
			expect(maxActive).toBe(2);
		});
	});

	describe('collectIndexedFileWorkerResults', () => {
		it('orders worker results by original file index across balanced chunks', async () => {
			const workers: Array<{ data: { items: Array<IndexedWorkerItem<string>> } }> = [];
			await using fixture = await createFixture({
				'a.jsonl': 'a',
				'b.jsonl': 'bbbb',
				'c.jsonl': 'cc',
			});

			const results = await collectIndexedFileWorkerResults({
				items: [fixture.getPath('a.jsonl'), fixture.getPath('b.jsonl'), fixture.getPath('c.jsonl')],
				workerCount: 2,
				errorMessage: 'test worker failed',
				createWorkerData: (items) => ({ items }),
				createWorker: (workerData) => {
					const data = workerData as { items: Array<IndexedWorkerItem<string>> };
					workers.push({ data });
					return {
						once(event, listener) {
							if (event === 'message') {
								queueMicrotask(() => {
									const onMessage = listener as (message: {
										results: Array<IndexedWorkerResult<string>>;
									}) => void;
									onMessage({
										results: data.items.map(({ index, item }) => ({
											index,
											result: path.basename(item),
										})),
									});
								});
							}
							return this;
						},
					} satisfies FileWorkerLike<string>;
				},
			});

			expect(workers).toHaveLength(2);
			expect(results).toEqual(['a.jsonl', 'b.jsonl', 'c.jsonl']);
		});

		it('rejects when a worker exits before sending results', async () => {
			await expect(
				collectIndexedFileWorkerResults({
					items: ['a.jsonl'],
					workerCount: 1,
					errorMessage: 'test worker failed',
					createWorkerData: (items) => ({ items }),
					createWorker: () => {
						const worker: FileWorkerLike<string> = {
							once(event, listener) {
								if (event === 'exit') {
									queueMicrotask(() => {
										const onExit = listener as (code: number) => void;
										onExit(0);
									});
								}
								return worker;
							},
						};
						return worker;
					},
				}),
			).rejects.toThrow('Worker exited before sending results');
		}, 500);
	});
}
