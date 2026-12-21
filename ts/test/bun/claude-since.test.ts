import assert from 'node:assert/strict';
import { utimes } from 'node:fs/promises';
import path from 'node:path';
import { test } from 'node:test';
import { createFixture } from 'fs-fixture';
import { probeSessionFiles, selectSessionFiles } from '../../src/adapter/claude/since.ts';

const cutoff = Date.parse('2026-06-10T00:00:00Z');
const older = new Date('2026-06-01T00:00:00Z');
const recent = new Date('2026-06-11T00:00:00Z');
const entry = (sessionId: string, timestamp: Date) => JSON.stringify({ sessionId, timestamp });
const session = (file: string) => path.basename(file, '.jsonl');

void test('Claude keeps stale copies connected to an active session by path or recorded ID', async () => {
	const files = {
		'original.jsonl': entry('original', older),
		'link.jsonl': entry('original', older),
		'other.jsonl': entry('other', older),
		'active.jsonl': entry('link', recent),
	};
	await using fixture = await createFixture(files);
	const paths = Object.keys(files).map((name) => fixture.getPath(name));
	for (const file of paths.slice(0, -1)) {
		await utimes(file, older, older);
	}
	assert.deepEqual(
		selectSessionFiles(paths, (file) => file, session, probeSessionFiles(paths, cutoff)),
		[
			fixture.getPath('original.jsonl'),
			fixture.getPath('link.jsonl'),
			fixture.getPath('active.jsonl'),
		],
	);
});

void test('Claude checks records in restored transcripts, including long records with a torn tail', async () => {
	const files = {
		'old.jsonl': entry('old', older),
		'restored.jsonl': [entry('restored', older), entry('restored', recent), '{"timestamp":'].join(
			'\n',
		),
		'large.jsonl': JSON.stringify({ timestamp: recent, data: 'あ'.repeat(20_000) }),
		'empty.jsonl': '',
	};
	await using fixture = await createFixture(files);
	const paths = Object.keys(files).map((name) => fixture.getPath(name));
	for (const file of paths) {
		await utimes(file, older, older);
	}
	assert.deepEqual(
		selectSessionFiles(paths, (file) => file, session, probeSessionFiles(paths, cutoff)),
		[fixture.getPath('restored.jsonl'), fixture.getPath('large.jsonl')],
	);
});

void test('Claude tests the first complete record in the tail window', async () => {
	const current = entry('a', recent) + '\n';
	const old = entry('a', older) + '\n';
	const padded = (size: number) => current + old.padStart(size - current.length);
	const files = {
		'boundary.jsonl': old + padded(16 * 1024),
		'whole.jsonl': padded(16 * 1024),
		'plus-one.jsonl': padded(16 * 1024 + 1),
		'clipped.jsonl': padded(16 * 1024 + 2),
	};
	await using fixture = await createFixture(files);
	const paths = Object.keys(files).map((name) => fixture.getPath(name));
	for (const file of paths) await utimes(file, older, older);
	assert.deepEqual(
		probeSessionFiles(paths, cutoff).map((p) => p.live),
		[true, true, true, false],
	);
});

void test('Claude follows undated tails back to the last complete timestamp in bounded reads', async () => {
	const undated = ('{"value":"' + 'x'.repeat(170) + '"}\n').repeat(14000);
	const long = JSON.stringify({ sessionId: 'a', timestamp: recent, body: 'あ'.repeat(230_000) });
	const files = {
		'old.jsonl': entry('a', older) + '\n' + undated,
		'none.jsonl': '{"sessionId":"b"}\n' + undated,
		'current.jsonl': long + '\n' + undated,
		'escaped.jsonl': entry('d', recent).replace('timestamp', 'ti\\u006destamp') + '\n' + undated,
		'malformed.jsonl': entry('e', recent) + '\n' + undated + '{"timestamp":"2026-02-30T12:00:00Z"}',
	};
	await using fixture = await createFixture(files);
	const paths = Object.keys(files).map((name) => fixture.getPath(name));
	for (const file of paths) await utimes(file, older, older);
	assert.deepEqual(
		probeSessionFiles(paths, cutoff).map((p) => p.live),
		[false, false, true, true, true],
	);
});
