import { defineScheduled } from 'void';

import { writePublicDownloads } from '../src/downloads.ts';
import { previousUtcDay, ROLLUP_CRON, writeRecentRollups } from '../src/rollup.ts';
import { purgePublicStatsCache } from '../src/stats.ts';

export const cron = '15 0 * * *';

export default defineScheduled(async (controller, env, ctx) => {
	const now = new Date();
	const results = await Promise.allSettled([
		writeRecentRollups(env, previousUtcDay(controller.scheduledTime), now),
		writePublicDownloads(env.ROLLUPS, fetch, now),
	]);
	const failures: unknown[] = results.flatMap((result) =>
		result.status === 'rejected' ? [result.reason] : [],
	);
	try {
		await purgePublicStatsCache(ctx.cache);
	} catch (error) {
		failures.push(error);
	}
	if (failures.length > 0) {
		throw new AggregateError(
			failures,
			`The scheduled rollup failed: ${failures.map(String).join('; ')}`,
		);
	}
});

if (import.meta.vitest) {
	describe('rollup cron', () => {
		it('runs at the time the edge cache lifetime expects', () => {
			expect(cron).toBe(ROLLUP_CRON);
		});
	});
}
