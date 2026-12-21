import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import path from 'node:path';
import { test } from 'node:test';
import { createFixture } from 'fs-fixture';
import {
	chunkIndexedItemsByFileSize,
	collectIndexedFileWorkerResults,
	collectIndexedWorkerBatches,
	collectIndexedWorkerResults,
	type IndexedWorkerItem,
} from '../../src/internal/workers.ts';

for (const structured of [false, true]) {
	void test(`File workers balance ${structured ? 'tasks' : 'paths'} by size and restore input order`, async () => {
		await using fixture = await createFixture({ a: 'aa', b: 'b', c: 'ccc', d: 'dddd' });
		const files = ['a', 'b', 'c', 'd'].map((name) => fixture.getPath(name));
		const items = files.map((filePath) => (structured ? { filePath } : filePath));
		const chunks: string[][] = [];
		const result = await collectIndexedFileWorkerResults({
			items,
			workerCount: 2,
			errorMessage: 'worker failed',
			createWorkerData: (items) => items,
			createWorker: (group: Array<IndexedWorkerItem<(typeof items)[number]>>) => {
				const worker = new EventEmitter();
				const results = group.map(({ item, index }) => ({
					index,
					result: path.basename(typeof item === 'string' ? item : item.filePath),
				}));
				chunks.push(results.map(({ result }) => result));
				queueMicrotask(() => worker.emit('message', { results }));
				return worker;
			},
		});
		assert.deepEqual(chunks, [
			['d', 'b'],
			['c', 'a'],
		]);
		assert.deepEqual(result, ['a', 'b', 'c', 'd']);
	});
}

void test('Missing file sizes still distribute work across available workers', async () => {
	await using fixture = await createFixture({});
	const items = Array.from({ length: 4 }, (_, index) => ({
		index,
		item: fixture.getPath(String(index)),
	}));
	const chunks = await chunkIndexedItemsByFileSize(items, 2, (file) => file);
	assert.deepEqual(
		chunks.map((chunk) => chunk.length),
		[2, 2],
	);
});

void test('Small jobs avoid worker startup when the byte budget is enabled', async () => {
	await using fixture = await createFixture({ a: 'a', b: 'b', c: 'c', d: 'd' });
	const result = await collectIndexedFileWorkerResults({
		items: ['a', 'b', 'c', 'd'].map((name) => fixture.getPath(name)),
		workerCount: 4,
		minBytesPerWorker: 8,
		errorMessage: 'worker failed',
		createWorkerData: (items) => items,
		createWorker: () => assert.fail('unexpected worker'),
	});
	assert.equal(result, null);
});

void test('One large file limits useful parallelism without overriding a fixed thread count', async () => {
	await using fixture = await createFixture({ a: 'aaaa', b: 'bb', c: 'c', d: 'd' });
	const items = ['a', 'b', 'c', 'd'].map((name, index) => ({ index, item: fixture.getPath(name) }));
	const chunks = await chunkIndexedItemsByFileSize(items, 4, (file) => file, 2);
	assert.deepEqual(
		chunks.map((chunk) => chunk.map(({ index }) => index)),
		[[0], [1, 2, 3]],
	);
	assert.equal((await chunkIndexedItemsByFileSize(items, 4, (file) => file)).length, 4);
});

void test('Workers can send results in parts without losing order or accepting a partial file set', async () => {
	const jobs = [0, 1, 2].map((item, index) => ({ item, index }));
	const collect = (finish: boolean) =>
		collectIndexedWorkerResults<number, number>(
			[jobs],
			() => {
				const reader = new EventEmitter();
				queueMicrotask(() => {
					reader.emit('message', { results: [{ index: 2, result: 30 }] });
					setImmediate(() => {
						if (finish) {
							reader.emit('message', {
								results: [
									{ index: 0, result: 10 },
									{ index: 1, result: 20 },
								],
							});
						}
						reader.emit('exit', 0);
					});
				});
				return reader;
			},
			'worker failed',
		);
	assert.deepEqual(await collect(true), [10, 20, 30]);
	await assert.rejects(collect(false), /exited before sending results/);
});

void test('Worker batches reuse idle readers, preserve source order and close every reader', async () => {
	const jobs = Array.from({ length: 7 }, (_, index) => ({ index, item: index }));
	const assignments: number[][] = [];
	const closed: number[] = [];
	const result = await collectIndexedWorkerBatches<number, number>(
		jobs,
		2,
		2,
		(first) => {
			const id = assignments.length;
			const seen: number[] = [];
			assignments.push(seen);
			const events = new EventEmitter();
			const run = (batch: IndexedWorkerItem<number>[]) => {
				for (const { index } of batch) seen.push(index);
				const complete = () =>
					events.emit('message', {
						results: batch.map(({ index, item }) => ({ index, result: item * 2 })),
					});
				if (id === 0) setImmediate(complete);
				else queueMicrotask(complete);
			};
			run(first);
			return Object.assign(events, {
				postMessage: run,
				terminate: async () => closed.push(id),
			});
		},
		'worker failed',
	);
	assert.deepEqual(assignments, [
		[0, 1],
		[2, 3, 4, 5, 6],
	]);
	assert.deepEqual(result, [0, 2, 4, 6, 8, 10, 12]);
	assert.deepEqual(
		closed.sort((a, b) => a - b),
		[0, 1],
	);
});

void test('A worker that exits between batches fails the job and stops the other readers', async () => {
	let stopped = 0;
	const work = [0, 1, 2].map((item, index) => ({ item, index }));
	await assert.rejects(
		collectIndexedWorkerBatches<number, number>(
			work,
			2,
			1,
			(first) => {
				const events = new EventEmitter();
				if (first[0]?.index === 0)
					queueMicrotask(() => events.emit('message', { results: [{ index: 0, result: 1 }] }));
				return Object.assign(events, {
					postMessage: () => queueMicrotask(() => events.emit('exit', 9)),
					terminate: async () => ++stopped,
				});
			},
			'worker failed {code}',
		),
		/worker failed 9/,
	);
	assert.equal(stopped, 2);
});
