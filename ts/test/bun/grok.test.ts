import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createFixture } from 'fs-fixture';
import { loadGrokRows } from '../../src/adapter/grok/index.ts';

void test('Grok keeps recorded ticks and uses the CLI fallback rates when ticks are missing', async () => {
	const update = (model: string, day: number, ticks?: number) =>
		JSON.stringify({
			timestamp: 1781800000 + day * 86400,
			params: {
				sessionId: 'abc',
				update: {
					sessionUpdate: 'turn_completed',
					usage: {
						modelUsage: {
							[model]: { inputTokens: 50_000, cachedReadTokens: 50_000, costUsdTicks: ticks },
						},
					},
				},
			},
		});
	const lines = [
		update('grok-4.3-build', 1),
		update('grok-4.5-build', 0),
		update('grok-4.7-fast', 2),
		update('grok-4.3-build', 3, 200_000_000),
	];
	await using fixture = await createFixture({
		sessions: { project: { abc: { 'updates.jsonl': lines.join('\n') } } },
	});
	const previous = process.env.GROK_HOME;
	process.env.GROK_HOME = fixture.path;
	try {
		const sessions = await loadGrokRows(
			'session',
			{ mode: 'auto', offline: true, timezone: 'UTC' },
			{},
		);
		assert.deepEqual(sessions[0]?.modelsUsed, [
			'grok-4.5-build',
			'grok-4.3-build',
			'grok-4.7-fast',
		]);
		const costs = async (mode: 'display' | 'auto' | 'calculate') => {
			const rows = await loadGrokRows('daily', { mode, offline: true, timezone: 'UTC' }, {});
			return rows.map((row) => Number(row.totalCost.toFixed(10)));
		};
		assert.deepEqual(await costs('display'), [0, 0, 0, 0.02]);
		assert.deepEqual(await costs('auto'), [0.015, 0.00625, 0.05, 0.02]);
		assert.deepEqual(await costs('calculate'), [0.015, 0.00625, 0.05, 0.00625]);
	} finally {
		if (previous == null) delete process.env.GROK_HOME;
		else process.env.GROK_HOME = previous;
	}
});
