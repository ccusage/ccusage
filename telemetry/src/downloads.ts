import { type } from 'arktype';

import { calendarDate, count, timestamp } from './schema.ts';

export const PUBLIC_DOWNLOADS_KEY = 'public-downloads.json';

const NPM_PACKAGE = 'ccusage';
const NPM_BINARY_PACKAGES = [
	{ name: '@ccusage/ccusage-darwin-arm64', platform: 'macOS / arm64' },
	{ name: '@ccusage/ccusage-darwin-x64', platform: 'macOS / x64' },
	{ name: '@ccusage/ccusage-linux-arm64', platform: 'Linux / arm64' },
	{ name: '@ccusage/ccusage-linux-x64', platform: 'Linux / x64' },
	{ name: '@ccusage/ccusage-win32-arm64', platform: 'Windows / arm64' },
	{ name: '@ccusage/ccusage-win32-x64', platform: 'Windows / x64' },
] as const;
const HOMEBREW_FORMULA = 'ccusage';
const CONDA_FORGE_PACKAGE = 'ccusage';
const USER_AGENT = 'ccusage-telemetry (+https://github.com/ccusage/ccusage)';
const FETCH_TIMEOUT_MS = 10_000;

const npmSchema = type({
	fetchedAt: timestamp,
	package: 'string',
	start: calendarDate,
	end: calendarDate,
	days: type({ date: calendarDate, downloads: count }).array().atMostLength(366),
	binaries: type({
		start: calendarDate,
		end: calendarDate,
		packages: type({ package: 'string', platform: 'string', downloads: count }).array(),
	}),
});
const homebrewSchema = type({
	fetchedAt: timestamp,
	formula: 'string',
	installs30d: count,
	installs90d: count,
	installs365d: count,
});
const condaForgeSchema = type({
	fetchedAt: timestamp,
	package: 'string',
	totalDownloads: count,
});
const publicDownloadsSchema = type({
	generatedAt: timestamp,
	npm: npmSchema.or('null'),
	homebrew: homebrewSchema.or('null'),
	condaForge: condaForgeSchema.or('null'),
}).onDeepUndeclaredKey('delete');

export type NpmDownloads = typeof npmSchema.infer;
export type HomebrewDownloads = typeof homebrewSchema.infer;
export type CondaForgeDownloads = typeof condaForgeSchema.infer;
export type PublicDownloads = typeof publicDownloadsSchema.infer;

type Fetcher = (input: string, init?: RequestInit) => Promise<Response>;
type DownloadsStore = {
	get(key: string): Promise<string | null>;
	put(key: string, value: string): Promise<unknown>;
};
type Source = Exclude<keyof PublicDownloads, 'generatedAt'>;

const npmRangeSchema = type({
	start: calendarDate,
	end: calendarDate,
	package: 'string',
	downloads: type({ day: calendarDate, downloads: count }).array(),
}).onDeepUndeclaredKey('delete');
const npmPointSchema = type({
	start: calendarDate,
	end: calendarDate,
	package: 'string',
	downloads: count,
}).onDeepUndeclaredKey('delete');
const homebrewWindowSchema = type({ '[string]': count });
const homebrewFormulaSchema = type({
	analytics: type({
		install: type({
			'30d': homebrewWindowSchema,
			'90d': homebrewWindowSchema,
			'365d': homebrewWindowSchema,
		}),
	}),
}).onDeepUndeclaredKey('delete');
const condaForgePackageSchema = type({ ndownloads: count });

export function parsePublicDownloads(stored: string): PublicDownloads {
	return publicDownloadsSchema.assert(JSON.parse(stored));
}

export async function readPublicDownloads(store: Pick<DownloadsStore, 'get'>) {
	const stored = await store.get(PUBLIC_DOWNLOADS_KEY);
	return stored === null ? null : parsePublicDownloads(stored);
}

function parsePreviousDownloads(stored: string | null): PublicDownloads | null {
	if (stored === null) return null;
	try {
		return parsePublicDownloads(stored);
	} catch {
		return null;
	}
}

// NOTE(2026-11-29): A source that fails keeps its previous value with its own fetchedAt, so one registry outage does not erase the others or blank the dashboard. The run still rejects afterwards so the failure shows in the Cron Trigger's past events. A failed KV read rejects before writing, because the retained values are unknown.
export async function writePublicDownloads(
	store: DownloadsStore,
	fetcher: Fetcher,
	now: Date,
): Promise<PublicDownloads> {
	const fetchedAt = now.toISOString();
	const [previous, results] = await Promise.all([
		store.get(PUBLIC_DOWNLOADS_KEY),
		Promise.allSettled([
			fetchNpm(fetcher, fetchedAt),
			fetchHomebrew(fetcher, fetchedAt),
			fetchCondaForge(fetcher, fetchedAt),
		]),
	]);
	const stored = parsePreviousDownloads(previous);
	const sources = ['npm', 'homebrew', 'condaForge'] as const satisfies readonly Source[];
	const [npm, homebrew, condaForge] = sources.map((source, index) => {
		const result = results[index];
		return result?.status === 'fulfilled' ? result.value : (stored?.[source] ?? null);
	});
	const snapshot = publicDownloadsSchema.assert({
		generatedAt: fetchedAt,
		npm,
		homebrew,
		condaForge,
	});
	await store.put(PUBLIC_DOWNLOADS_KEY, JSON.stringify(snapshot));

	const failures = results.flatMap((result, index) =>
		result.status === 'rejected' ? [`${sources[index]}: ${String(result.reason)}`] : [],
	);
	if (failures.length > 0) {
		throw new Error(`Fetching download counts failed: ${failures.join('; ')}`);
	}
	return snapshot;
}

async function fetchJson<T>(
	fetcher: Fetcher,
	url: string,
	schema: { assert(value: unknown): T },
): Promise<T> {
	const response = await fetcher(url, {
		headers: { accept: 'application/json', 'user-agent': USER_AGENT },
		signal: AbortSignal.timeout(FETCH_TIMEOUT_MS),
	});
	if (!response.ok) throw new Error(`${url} responded with ${response.status}`);
	return schema.assert(await response.json());
}

// NOTE(2026-11-29): The named periods end at npm's latest complete day. An explicit range ending yesterday reports days npm has not counted yet as zero downloads.
async function fetchNpm(fetcher: Fetcher, fetchedAt: string): Promise<NpmDownloads> {
	const [range, ...points] = await Promise.all([
		fetchJson(
			fetcher,
			`https://api.npmjs.org/downloads/range/last-year/${NPM_PACKAGE}`,
			npmRangeSchema,
		),
		...NPM_BINARY_PACKAGES.map(({ name }) =>
			fetchJson(
				fetcher,
				`https://api.npmjs.org/downloads/point/last-month/${name}`,
				npmPointSchema,
			),
		),
	]);
	const first = points[0];
	if (!first) throw new Error('npm returned no binary package counts');
	if (points.some(({ start, end }) => start !== first.start || end !== first.end)) {
		throw new Error('npm binary package counts cover different windows');
	}
	return {
		fetchedAt,
		package: range.package,
		start: range.start,
		end: range.end,
		days: range.downloads.map(({ day, downloads }) => ({ date: day, downloads })),
		binaries: {
			start: first.start,
			end: first.end,
			packages: NPM_BINARY_PACKAGES.map(({ name, platform }, index) => ({
				package: name,
				platform,
				downloads: points[index]?.downloads ?? 0,
			})),
		},
	};
}

async function fetchHomebrew(fetcher: Fetcher, fetchedAt: string): Promise<HomebrewDownloads> {
	const formula = await fetchJson(
		fetcher,
		`https://formulae.brew.sh/api/formula/${HOMEBREW_FORMULA}.json`,
		homebrewFormulaSchema,
	);
	const installs = formula.analytics.install;
	return {
		fetchedAt,
		formula: HOMEBREW_FORMULA,
		installs30d: installs['30d'][HOMEBREW_FORMULA] ?? 0,
		installs90d: installs['90d'][HOMEBREW_FORMULA] ?? 0,
		installs365d: installs['365d'][HOMEBREW_FORMULA] ?? 0,
	};
}

async function fetchCondaForge(fetcher: Fetcher, fetchedAt: string): Promise<CondaForgeDownloads> {
	const condaPackage = await fetchJson(
		fetcher,
		`https://api.anaconda.org/package/conda-forge/${CONDA_FORGE_PACKAGE}`,
		condaForgePackageSchema,
	);
	return { fetchedAt, package: CONDA_FORGE_PACKAGE, totalDownloads: condaPackage.ndownloads };
}

if (import.meta.vitest) {
	const npmPoint = (name: string, downloads: number, end = '2026-11-28') =>
		({
			start: '2026-10-30',
			end,
			package: name,
			downloads,
		}) satisfies typeof npmPointSchema.inferIn;
	const responses = new Map<string, unknown>([
		[
			'https://api.npmjs.org/downloads/range/last-year/ccusage',
			{
				start: '2026-11-27',
				end: '2026-11-28',
				package: 'ccusage',
				downloads: [
					{ day: '2026-11-27', downloads: 21423 },
					{ day: '2026-11-28', downloads: 12875 },
				],
			} satisfies typeof npmRangeSchema.inferIn,
		],
		[
			'https://api.npmjs.org/downloads/point/last-month/@ccusage/ccusage-darwin-arm64',
			npmPoint('@ccusage/ccusage-darwin-arm64', 1),
		],
		[
			'https://api.npmjs.org/downloads/point/last-month/@ccusage/ccusage-darwin-x64',
			npmPoint('@ccusage/ccusage-darwin-x64', 2),
		],
		[
			'https://api.npmjs.org/downloads/point/last-month/@ccusage/ccusage-linux-arm64',
			npmPoint('@ccusage/ccusage-linux-arm64', 3),
		],
		[
			'https://api.npmjs.org/downloads/point/last-month/@ccusage/ccusage-linux-x64',
			npmPoint('@ccusage/ccusage-linux-x64', 4),
		],
		[
			'https://api.npmjs.org/downloads/point/last-month/@ccusage/ccusage-win32-arm64',
			npmPoint('@ccusage/ccusage-win32-arm64', 5),
		],
		[
			'https://api.npmjs.org/downloads/point/last-month/@ccusage/ccusage-win32-x64',
			npmPoint('@ccusage/ccusage-win32-x64', 6),
		],
		[
			'https://formulae.brew.sh/api/formula/ccusage.json',
			{
				analytics: {
					install: {
						'30d': { ccusage: 2497, 'ccusage --HEAD': 4 },
						'90d': { ccusage: 5605 },
						'365d': { ccusage: 14086 },
					},
				},
			} satisfies typeof homebrewFormulaSchema.inferIn,
		],
		[
			'https://api.anaconda.org/package/conda-forge/ccusage',
			{ ndownloads: 15123 } satisfies typeof condaForgePackageSchema.inferIn,
		],
	]);
	const fetcher = vi.fn<Fetcher>(async (url) =>
		responses.has(url)
			? Response.json(responses.get(url))
			: new Response('not found', { status: 404 }),
	);
	const now = new Date('2026-11-29T00:15:00Z');
	const later = new Date('2026-11-30T00:15:00Z');

	describe('writePublicDownloads', () => {
		it('stores npm, Homebrew and conda-forge counts with a generic user agent', async () => {
			const values = new Map<string, string>();
			const store = {
				get: async (key: string) => values.get(key) ?? null,
				put: async (key: string, value: string) => void values.set(key, value),
			} satisfies DownloadsStore;

			const snapshot = await writePublicDownloads(store, fetcher, now);

			expect(parsePublicDownloads(values.get(PUBLIC_DOWNLOADS_KEY) ?? '')).toEqual(snapshot);
			expect(snapshot).toEqual({
				generatedAt: '2026-11-29T00:15:00.000Z',
				npm: {
					fetchedAt: '2026-11-29T00:15:00.000Z',
					package: 'ccusage',
					start: '2026-11-27',
					end: '2026-11-28',
					days: [
						{ date: '2026-11-27', downloads: 21423 },
						{ date: '2026-11-28', downloads: 12875 },
					],
					binaries: {
						start: '2026-10-30',
						end: '2026-11-28',
						packages: [
							{ package: '@ccusage/ccusage-darwin-arm64', platform: 'macOS / arm64', downloads: 1 },
							{ package: '@ccusage/ccusage-darwin-x64', platform: 'macOS / x64', downloads: 2 },
							{ package: '@ccusage/ccusage-linux-arm64', platform: 'Linux / arm64', downloads: 3 },
							{ package: '@ccusage/ccusage-linux-x64', platform: 'Linux / x64', downloads: 4 },
							{
								package: '@ccusage/ccusage-win32-arm64',
								platform: 'Windows / arm64',
								downloads: 5,
							},
							{ package: '@ccusage/ccusage-win32-x64', platform: 'Windows / x64', downloads: 6 },
						],
					},
				},
				homebrew: {
					fetchedAt: '2026-11-29T00:15:00.000Z',
					formula: 'ccusage',
					installs30d: 2497,
					installs90d: 5605,
					installs365d: 14086,
				},
				condaForge: {
					fetchedAt: '2026-11-29T00:15:00.000Z',
					package: 'ccusage',
					totalDownloads: 15123,
				},
			});
			expect(fetcher.mock.calls[0]?.[1]).toEqual({
				headers: { accept: 'application/json', 'user-agent': USER_AGENT },
				signal: expect.any(AbortSignal),
			});
		});

		it('keeps the previous value of a failing source and still rejects', async () => {
			const previous = await writePublicDownloads(
				{ get: async () => null, put: async () => {} },
				fetcher,
				now,
			);
			const values = new Map([[PUBLIC_DOWNLOADS_KEY, JSON.stringify(previous)]]);
			const store = {
				get: async (key: string) => values.get(key) ?? null,
				put: async (key: string, value: string) => void values.set(key, value),
			} satisfies DownloadsStore;
			const failingHomebrew = vi.fn<Fetcher>(async (url, init) =>
				url.startsWith('https://formulae.brew.sh/')
					? new Response('unavailable', { status: 503 })
					: fetcher(url, init),
			);

			await expect(writePublicDownloads(store, failingHomebrew, later)).rejects.toThrow(
				'homebrew: Error: https://formulae.brew.sh/api/formula/ccusage.json responded with 503',
			);

			const stored = parsePublicDownloads(values.get(PUBLIC_DOWNLOADS_KEY) ?? '');
			expect(stored.generatedAt).toBe('2026-11-30T00:15:00.000Z');
			expect(stored.homebrew).toEqual(previous.homebrew);
			expect(stored.npm?.fetchedAt).toBe('2026-11-30T00:15:00.000Z');
		});

		it('keeps the previous npm counts when binary packages cover different windows', async () => {
			const previous = await writePublicDownloads(
				{ get: async () => null, put: async () => {} },
				fetcher,
				now,
			);
			const values = new Map([[PUBLIC_DOWNLOADS_KEY, JSON.stringify(previous)]]);
			const store = {
				get: async (key: string) => values.get(key) ?? null,
				put: async (key: string, value: string) => void values.set(key, value),
			} satisfies DownloadsStore;
			const straddling = vi.fn<Fetcher>(async (url, init) =>
				url.endsWith('/@ccusage/ccusage-win32-x64')
					? Response.json(npmPoint('@ccusage/ccusage-win32-x64', 7, '2026-11-29'))
					: fetcher(url, init),
			);

			await expect(writePublicDownloads(store, straddling, later)).rejects.toThrow(
				'npm binary package counts cover different windows',
			);

			const stored = parsePublicDownloads(values.get(PUBLIC_DOWNLOADS_KEY) ?? '');
			expect(stored.npm).toEqual(previous.npm);
			expect(stored.homebrew?.fetchedAt).toBe('2026-11-30T00:15:00.000Z');
		});

		it('publishes the sources that succeed when the stored snapshot is corrupt', async () => {
			const values = new Map([[PUBLIC_DOWNLOADS_KEY, '{']]);
			const store = {
				get: async (key: string) => values.get(key) ?? null,
				put: async (key: string, value: string) => void values.set(key, value),
			} satisfies DownloadsStore;
			const failingConda = vi.fn<Fetcher>(async (url, init) =>
				url.startsWith('https://api.anaconda.org/') ? new Response('{}') : fetcher(url, init),
			);

			await expect(writePublicDownloads(store, failingConda, now)).rejects.toThrow('condaForge');

			const stored = parsePublicDownloads(values.get(PUBLIC_DOWNLOADS_KEY) ?? '');
			expect(stored.condaForge).toBeNull();
			expect(stored.homebrew?.installs30d).toBe(2497);
		});

		it('writes nothing when the stored snapshot cannot be read', async () => {
			const put = vi.fn<DownloadsStore['put']>(async () => {});

			await expect(
				writePublicDownloads(
					{ get: vi.fn().mockRejectedValue(new Error('KV unavailable')), put },
					fetcher,
					now,
				),
			).rejects.toThrow('KV unavailable');

			expect(put).not.toHaveBeenCalled();
		});
	});
}
