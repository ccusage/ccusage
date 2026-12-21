import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createFixture } from 'fs-fixture';
import { loadDailyUsageData } from '../../src/adapter/claude/data-loader.ts';
import { loadPiUsageEntries } from '../../src/adapter/pi/parser.ts';
import { processJSONLValues } from '../../src/internal/jsonl-blocks.ts';

void test('escaped marker keys are still counted and unrelated nested content is ignored', async () => {
	const timestamp = '2026-06-11T19:12:13.000Z';
	const claude = JSON.stringify({
		timestamp,
		message: { model: 'claude-opus-4-6', usage: { input_tokens: 10, output_tokens: 5 } },
	}).replace('"usage"', '"u\\u0073age"');
	const pi = JSON.stringify({
		timestamp,
		message: { role: 'assistant', model: 'gpt-5.4', usage: { input: 3, output: 1 } },
	}).replace('"usage"', '"\\u0075sage"');
	await using fixture = await createFixture({
		projects: { sample: { 'c.jsonl': ['{"text":"\\u0075sage"}', claude].join('\n') } },
		sessions: { sample: { 'p.jsonl': pi } },
		'updates.jsonl': '{"event":"turn_compl\\u0065ted","id":"あ"}\n',
	});
	const rows = await loadDailyUsageData({ claudePath: fixture.path, offline: true });
	assert.equal(rows[0]?.inputTokens, 10);
	const entries = await loadPiUsageEntries(fixture.getPath('sessions'));
	assert.equal(entries[0]?.inputTokens, 3);
	const events: unknown[] = [];
	await processJSONLValues(fixture.getPath('updates.jsonl'), '"turn_completed"', (value) => {
		events.push(value);
	});
	assert.deepEqual(events, [{ event: 'turn_completed', id: 'あ' }]);
});
