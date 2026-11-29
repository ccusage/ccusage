import type { NpmDownloads } from '../downloads.ts';
import { OTHER_KEY, SHARE_SERIES_LIMIT, type ShareView } from './share.ts';

export type DownloadDay = NpmDownloads['days'][number];

export function trailingTotal(days: readonly DownloadDay[], count: number): number {
	return days.slice(-count).reduce((sum, day) => sum + day.downloads, 0);
}

// NOTE(2026-11-29): Platform binaries are separate npm packages counted over npm's last month, which does not match the launcher's downloads, so their shares are of the binaries' own total.
export function binaryShareView(npm: NpmDownloads | null): ShareView {
	if (!npm) return { keys: [], latest: null, rows: [], dates: [] };
	const date = npm.binaries.end;
	const groups = npm.binaries.packages
		.map(({ platform, downloads }) => ({ label: platform, users: downloads }))
		.toSorted((left, right) => right.users - left.users);
	const total = groups.reduce((sum, group) => sum + group.users, 0);
	const named = groups.slice(0, SHARE_SERIES_LIMIT);
	const other = groups.slice(SHARE_SERIES_LIMIT).reduce((sum, group) => sum + group.users, 0);
	const keys = [...named.map(({ label }) => label), OTHER_KEY];
	const rows = [...named.map(({ users }) => users), other].map((users, index) => ({
		date,
		key: keys[index] ?? OTHER_KEY,
		users,
		share: total === 0 ? 0 : users / total,
	}));
	return { keys, latest: { date, total, groups }, rows, dates: [date] };
}

if (import.meta.vitest) {
	describe('trailingTotal', () => {
		it('sums the most recent days', () => {
			const days = [
				{ date: '2026-11-26', downloads: 1 },
				{ date: '2026-11-27', downloads: 2 },
				{ date: '2026-11-28', downloads: 4 },
			];

			expect(trailingTotal(days, 2)).toBe(6);
			expect(trailingTotal(days, 30)).toBe(7);
		});
	});

	describe('binaryShareView', () => {
		it('ranks platform binaries and folds the smallest into Other', () => {
			const view = binaryShareView({
				fetchedAt: '2026-11-29T00:15:00Z',
				package: 'ccusage',
				start: '2026-11-28',
				end: '2026-11-28',
				days: [],
				binaries: {
					start: '2026-10-30',
					end: '2026-11-28',
					packages: [1, 6, 3, 4, 5, 2].map((downloads) => ({
						package: `p${downloads}`,
						platform: `platform ${downloads}`,
						downloads,
					})),
				},
			});

			expect(view.keys).toEqual([
				'platform 6',
				'platform 5',
				'platform 4',
				'platform 3',
				'platform 2',
				OTHER_KEY,
			]);
			expect(view.latest?.total).toBe(21);
			expect(view.rows.map(({ key, users }) => [key, users]).at(-1)).toEqual([OTHER_KEY, 1]);
		});

		it('is empty without npm counts', () => {
			expect(binaryShareView(null).latest).toBeNull();
		});
	});
}
