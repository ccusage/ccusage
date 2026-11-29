import * as z from 'zod';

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

const count = z.number().int().nonnegative().max(Number.MAX_SAFE_INTEGER);
const timestamp = z.iso.datetime({ offset: true });

const npmSchema = z.object({
	fetchedAt: timestamp,
	package: z.string(),
	start: z.iso.date(),
	end: z.iso.date(),
	days: z.array(z.object({ date: z.iso.date(), downloads: count })).max(366),
	binaries: z.object({
		start: z.iso.date(),
		end: z.iso.date(),
		packages: z.array(z.object({ package: z.string(), platform: z.string(), downloads: count })),
	}),
});
const homebrewSchema = z.object({
	fetchedAt: timestamp,
	formula: z.string(),
	installs30d: count,
	installs90d: count,
	installs365d: count,
});
const condaForgeSchema = z.object({
	fetchedAt: timestamp,
	package: z.string(),
	totalDownloads: count,
});
const publicDownloadsSchema = z.object({
	generatedAt: timestamp,
	npm: npmSchema.nullable(),
	homebrew: homebrewSchema.nullable(),
	condaForge: condaForgeSchema.nullable(),
});

export type NpmDownloads = z.infer<typeof npmSchema>;
export type HomebrewDownloads = z.infer<typeof homebrewSchema>;
export type CondaForgeDownloads = z.infer<typeof condaForgeSchema>;
export type PublicDownloads = z.infer<typeof publicDownloadsSchema>;

type Fetcher = (input: string, init?: RequestInit) => Promise<Response>;
type DownloadsStore = {
	get(key: string): Promise<string | null>;
	put(key: string, value: string): Promise<unknown>;
};
type Source = Exclude<keyof PublicDownloads, 'generatedAt'>;

const npmRangeSchema = z.object({
	start: z.iso.date(),
	end: z.iso.date(),
	package: z.string(),
	downloads: z.array(z.object({ day: z.iso.date(), downloads: count })),
});
const npmPointSchema = z.object({
	start: z.iso.date(),
	end: z.iso.date(),
	package: z.string(),
	downloads: count,
});
const homebrewWindowSchema = z.record(z.string(), count);
const homebrewFormulaSchema = z.object({
	analytics: z.object({
		install: z.object({
			'30d': homebrewWindowSchema,
			'90d': homebrewWindowSchema,
			'365d': homebrewWindowSchema,
		}),
	}),
});
const condaForgePackageSchema = z.object({ ndownloads: count });

export function parsePublicDownloads(stored: string): PublicDownloads {
	return publicDownloadsSchema.parse(JSON.parse(stored));
}

export async function readPublicDownloads(store: Pick<DownloadsStore, 'get'>) {
	const stored = await store.get(PUBLIC_DOWNLOADS_KEY);
	return stored === null ? null : parsePublicDownloads(stored);
}

// NOTE(2026-11-29): A source that fails keeps its previous value with its own fetchedAt, so one registry outage does not erase the others or blank the dashboard. The run still rejects afterwards so the failure shows in the Cron Trigger's past events.
export async function writePublicDownloads(
	store: DownloadsStore,
	fetcher: Fetcher,
	now: Date,
): Promise<PublicDownloads> {
	const fetchedAt = now.toISOString();
	const [previous, ...results] = await Promise.allSettled([
		readPublicDownloads(store),
		fetchNpm(fetcher, fetchedAt),
		fetchHomebrew(fetcher, fetchedAt),
		fetchCondaForge(fetcher, fetchedAt),
	]);
	const stored = previous.status === 'fulfilled' ? previous.value : null;
	const sources = ['npm', 'homebrew', 'condaForge'] as const satisfies readonly Source[];
	const [npm, homebrew, condaForge] = sources.map((source, index) => {
		const result = results[index];
		return result?.status === 'fulfilled' ? result.value : (stored?.[source] ?? null);
	});
	const snapshot = publicDownloadsSchema.parse({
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

async function fetchJson<T>(fetcher: Fetcher, url: string, schema: z.ZodType<T>): Promise<T> {
	const response = await fetcher(url, {
		headers: { accept: 'application/json', 'user-agent': USER_AGENT },
		signal: AbortSignal.timeout(FETCH_TIMEOUT_MS),
	});
	if (!response.ok) throw new Error(`${url} responded with ${response.status}`);
	return schema.parse(await response.json());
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
			},
		],
		...NPM_BINARY_PACKAGES.map(
			({ name }, index) =>
				[
					`https://api.npmjs.org/downloads/point/last-month/${name}`,
					{ start: '2026-10-30', end: '2026-11-28', package: name, downloads: index + 1 },
				] as const,
		),
		[
			'https://formulae.brew.sh/api/formula/ccusage.json',
			{
				name: 'ccusage',
				analytics: {
					install: {
						'30d': { ccusage: 2497, 'ccusage --HEAD': 4 },
						'90d': { ccusage: 5605 },
						'365d': { ccusage: 14086 },
					},
				},
			},
		],
		[
			'https://api.anaconda.org/package/conda-forge/ccusage',
			{ name: 'ccusage', ndownloads: 15123 },
		],
	]);
	const fetcher = vi.fn<Fetcher>(async (url) =>
		responses.has(url)
			? Response.json(responses.get(url))
			: new Response('not found', { status: 404 }),
	);
	const memoryStore = (initial?: string) => {
		const values = new Map<string, string>(
			initial === undefined ? [] : [[PUBLIC_DOWNLOADS_KEY, initial]],
		);
		return {
			values,
			store: {
				get: async (key: string) => values.get(key) ?? null,
				put: async (key: string, value: string) => {
					values.set(key, value);
				},
			} satisfies DownloadsStore,
		};
	};
	const now = new Date('2026-11-29T00:15:00Z');

	describe('writePublicDownloads', () => {
		it('stores npm, Homebrew and conda-forge counts with a generic user agent', async () => {
			const { store, values } = memoryStore();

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
						packages: NPM_BINARY_PACKAGES.map(({ name, platform }, index) => ({
							package: name,
							platform,
							downloads: index + 1,
						})),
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
			const previous = await writePublicDownloads(memoryStore().store, fetcher, now);
			const { store, values } = memoryStore(JSON.stringify(previous));
			const later = new Date('2026-11-30T00:15:00Z');
			const failingHomebrew = vi.fn(async (url: string, init?: RequestInit) =>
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

		it('publishes the sources that succeed when the stored snapshot is corrupt', async () => {
			const { store, values } = memoryStore('{');
			const failingConda = vi.fn(async (url: string, init?: RequestInit) =>
				url.startsWith('https://api.anaconda.org/') ? new Response('{}') : fetcher(url, init),
			);

			await expect(writePublicDownloads(store, failingConda, now)).rejects.toThrow('condaForge');

			const stored = parsePublicDownloads(values.get(PUBLIC_DOWNLOADS_KEY) ?? '');
			expect(stored.condaForge).toBeNull();
			expect(stored.homebrew?.installs30d).toBe(2497);
		});
	});
}
