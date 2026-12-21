import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createFixture } from 'fs-fixture';
import { processJSONLValues, readJSONLBlocksSync } from '../../src/internal/jsonl-blocks.ts';

void test('Worker reads preserve long UTF-8 records, CRLF, blank lines and a final unterminated row', async () => {
	const records = ['first\r\n', '\n', 'あ'.repeat(450_000) + '\r\n', 'tail'];
	await using fixture = await createFixture({ 'file.jsonl': records.join(''), empty: '' });
	const blocks = Array.from(readJSONLBlocksSync(fixture.getPath('file.jsonl')), (bytes) =>
		bytes.toString('utf8'),
	);
	assert.ok(blocks.length >= 2);
	for (const block of blocks.slice(0, -1)) {
		assert.ok(block.endsWith('\n'));
	}
	assert.equal(blocks.join(''), records.join(''));
	assert.deepEqual([...readJSONLBlocksSync(fixture.getPath('empty'))], []);
});

void test('Interleaved worker reads keep their own buffers until the next block', async () => {
	const first = 'aaa\n'.repeat(200_000);
	const second = 'bbb\n'.repeat(200_000);
	await using fixture = await createFixture({ first, second, third: 'last' });
	const reader = readJSONLBlocksSync(fixture.getPath('first'));
	const block = reader.next();
	assert.equal(block.done, false);
	const read = (name: string) =>
		Array.from(readJSONLBlocksSync(fixture.getPath(name)), (bytes) => bytes.toString()).join('');
	assert.equal(read('second'), second);
	assert.equal(block.value.toString(), first.slice(0, block.value.length));
	reader.return(undefined);
	assert.equal(read('third'), 'last');
});

void test('Native JSONL batches recover valid records after corrupted rows and keep UTF-8 intact', async () => {
	const lines = [
		'{"ignore":"skip"}',
		'{"usage":1,"id":"あ"}',
		'{"usage":2,}',
		'{"usage":3} extra',
		'{"ignore":"skip"}',
		'{"usage":4}',
		'{"usage":5',
		'{"id":"é","usage" : 6}',
	];
	await using fixture = await createFixture({ 'input.jsonl': lines.join('\r\n') });
	const values: unknown[] = [];
	await processJSONLValues(fixture.getPath('input.jsonl'), '"usage"', (value) => {
		values.push(value);
	});
	assert.deepEqual(values, [{ usage: 1, id: 'あ' }, { usage: 4 }, { usage: 6, id: 'é' }]);
});
