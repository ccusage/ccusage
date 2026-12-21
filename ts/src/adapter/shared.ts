import type {
	AdapterContext,
	AdapterOptions,
	AgentId,
	AgentModelBreakdown,
	AgentUsageRow,
	ReportKind,
} from './types.ts';
import { LiteLLMPricingFetcher } from '@ccusage/internal/pricing';
import { compareStrings } from '@ccusage/internal/sort';
import { Result } from '@praha/byethrow';
import { regex } from 'arkregex';
import { createCachedDateFormatter, createWeekFormatter } from '../date-utils.ts';
import { agentIds } from './types.ts';

const safeTimeZoneCache = new Map<string, string>();
const dateFormatterCache = new Map<string, Intl.DateTimeFormat>();
const dateTimeFormatterCache = new Map<string, Intl.DateTimeFormat>();
let defaultTimeZoneCache: string | undefined;
const dateKeyPattern = regex('^\\d{4}-\\d{2}-\\d{2}$', 'u');
const compactDatePattern = regex('^\\d{8}$', 'u');

export function normalizeDateFilter(value: string | undefined): string | undefined {
	if (value == null || value === '') {
		return undefined;
	}
	const normalized = compactDatePattern.test(value)
		? `${value.slice(0, 4)}-${value.slice(4, 6)}-${value.slice(6, 8)}`
		: dateKeyPattern.test(value)
			? value
			: undefined;
	if (normalized != null && isValidCalendarDate(normalized)) {
		return normalized;
	}
	throw new Error(`Invalid date: ${value}. Use YYYY-MM-DD or YYYYMMDD.`);
}

function isValidCalendarDate(value: string): boolean {
	const [year, month, day] = value.split('-').map(Number);
	if (year == null || month == null || day == null) {
		return false;
	}
	const date = new Date(Date.UTC(year, month - 1, day));
	return (
		date.getUTCFullYear() === year && date.getUTCMonth() === month - 1 && date.getUTCDate() === day
	);
}

export function toCompactDate(value: string | undefined): string | undefined {
	return value?.replaceAll('-', '');
}

export function isWithinRange(
	date: string,
	since: string | undefined,
	until: string | undefined,
): boolean {
	if (since != null && date < since) {
		return false;
	}
	if (until != null && date > until) {
		return false;
	}
	return true;
}

function defaultTimeZone(): string {
	defaultTimeZoneCache ??= Intl.DateTimeFormat().resolvedOptions().timeZone ?? 'UTC';
	return defaultTimeZoneCache;
}

export function safeTimeZone(timezone?: string): string {
	if (timezone == null || timezone.trim() === '') {
		return defaultTimeZone();
	}

	const cacheKey = timezone.trim();
	const cached = safeTimeZoneCache.get(cacheKey);
	if (cached != null) {
		return cached;
	}

	const resolved = Result.pipe(
		Result.try({
			try: () => Intl.DateTimeFormat('en-US', { timeZone: cacheKey }),
			catch: (error) => error,
		}),
		Result.map(() => cacheKey),
		Result.unwrap('UTC'),
	);
	safeTimeZoneCache.set(cacheKey, resolved);
	return resolved;
}

function getDateFormatter(timezone: string): Intl.DateTimeFormat {
	const cached = dateFormatterCache.get(timezone);
	if (cached != null) {
		return cached;
	}

	const formatter = new Intl.DateTimeFormat('en-CA', {
		year: 'numeric',
		month: '2-digit',
		day: '2-digit',
		timeZone: timezone,
	});
	dateFormatterCache.set(timezone, formatter);
	return formatter;
}

function getDateTimeFormatter(timezone: string): Intl.DateTimeFormat {
	const cached = dateTimeFormatterCache.get(timezone);
	if (cached != null) {
		return cached;
	}

	const formatter = new Intl.DateTimeFormat('en-US', {
		dateStyle: 'short',
		timeStyle: 'short',
		timeZone: timezone,
	});
	dateTimeFormatterCache.set(timezone, formatter);
	return formatter;
}

export function createCalendarPeriodFormatter(
	kind: ReportKind,
	startOfWeek: AdapterOptions['startOfWeek'],
): (date: string) => string {
	if (kind === 'weekly') return createWeekFormatter(startOfWeek);
	if (kind === 'monthly') return (date) => date.slice(0, 7);
	return (date) => date;
}

export function createReportDateFormatter(timezone?: string): (timestamp: string) => string {
	if (timezone == null || timezone.trim() === '') return createCachedDateFormatter();
	const tz = safeTimeZone(timezone);
	if (tz === 'UTC') return createCachedDateFormatter(tz);
	const formatter = getDateFormatter(tz);
	return (timestamp) => formatDateKeyWithFormatter(formatter, new Date(timestamp));
}

export function formatDateKey(timestamp: string, timezone?: string): string {
	return createReportDateFormatter(timezone)(timestamp);
}

export function formatMonthKey(timestamp: string, timezone?: string): string {
	return formatDateKey(timestamp, timezone).slice(0, 7);
}

function formatDateKeyWithFormatter(formatter: Intl.DateTimeFormat, date: Date): string {
	const formatted = formatter.format(date);
	if (dateKeyPattern.test(formatted)) {
		return formatted;
	}
	const { year, month, day } = getDateParts(formatter, date);
	return `${year}-${month}-${day}`;
}

function getDateParts(
	formatter: Intl.DateTimeFormat,
	date: Date,
): {
	year: string;
	month: string;
	day?: string;
} {
	let year: string | undefined;
	let month: string | undefined;
	let day: string | undefined;
	for (const part of formatter.formatToParts(date)) {
		if (part.type === 'year') {
			year = part.value;
		} else if (part.type === 'month') {
			month = part.value;
		} else if (part.type === 'day') {
			day = part.value;
		}
	}
	if (year == null || month == null) {
		throw new Error('Date year/month parts not found');
	}
	return { year, month, day };
}

export function formatDateTime(timestamp: string, timezone?: string): string {
	return getDateTimeFormatter(safeTimeZone(timezone)).format(new Date(timestamp));
}

export function createEmptyRow(period: string, agent: AgentId | 'all'): AgentUsageRow {
	return {
		period,
		agent,
		modelsUsed: [],
		inputTokens: 0,
		outputTokens: 0,
		cacheCreationTokens: 0,
		cacheReadTokens: 0,
		totalTokens: 0,
		totalCost: 0,
	};
}

export function getRowAgents(row: AgentUsageRow): AgentId[] {
	const agents = row.metadata?.agents;
	if (Array.isArray(agents)) {
		return agents.filter((agent): agent is AgentId => agentIds.includes(agent as AgentId));
	}
	return row.agent === 'all' ? [] : [row.agent];
}

export function sortRows(rows: AgentUsageRow[], kind: ReportKind): AgentUsageRow[] {
	return rows.sort(
		(a, b) =>
			(kind === 'session' ? b.totalCost - a.totalCost : 0) ||
			compareStrings(a.period, b.period) ||
			compareStrings(a.agent, b.agent) ||
			compareStrings(String(a.metadata?.projectPath ?? ''), String(b.metadata?.projectPath ?? '')),
	);
}

export function sortModelBreakdownsByCostDesc(
	breakdowns: AgentModelBreakdown[],
): AgentModelBreakdown[] {
	return breakdowns.sort((a, b) => b.cost - a.cost);
}

export function addModelBreakdownUsage(
	target: Map<string, AgentModelBreakdown>,
	modelName: string,
	usage: {
		inputTokens: number;
		outputTokens: number;
		cacheCreationTokens: number;
		cacheReadTokens: number;
		cost: number;
		cacheCreation1hTokens?: number;
		storedCost?: number;
		missingPricing?: boolean;
		estimatedPricing?: boolean;
	},
): void {
	let breakdown = target.get(modelName);
	if (breakdown == null) {
		breakdown = {
			modelName,
			inputTokens: 0,
			outputTokens: 0,
			cacheCreationTokens: 0,
			cacheReadTokens: 0,
			cost: 0,
		};
		target.set(modelName, breakdown);
	}
	breakdown.inputTokens += usage.inputTokens;
	breakdown.outputTokens += usage.outputTokens;
	breakdown.cacheCreationTokens += usage.cacheCreationTokens;
	breakdown.cacheReadTokens += usage.cacheReadTokens;
	breakdown.cost += usage.cost;
	if (usage.cacheCreation1hTokens != null) {
		breakdown.cacheCreation1hTokens =
			(breakdown.cacheCreation1hTokens ?? 0) + usage.cacheCreation1hTokens;
	}
	if (usage.storedCost != null) {
		breakdown.storedCost = (breakdown.storedCost ?? 0) + usage.storedCost;
	}
	if (usage.missingPricing === true) {
		breakdown.missingPricing = true;
	}
	if (usage.estimatedPricing === true) {
		breakdown.estimatedPricing = true;
	}
}

export function mergeModelBreakdownLists(
	items: Iterable<AgentModelBreakdown | undefined>,
): AgentModelBreakdown[] {
	const merged = new Map<string, AgentModelBreakdown>();
	for (const item of items) {
		if (item == null) {
			continue;
		}
		addModelBreakdownUsage(merged, item.modelName, item);
	}
	return sortModelBreakdownsByCostDesc(Array.from(merged.values()));
}

export type AgentLogUsage = {
	inputTokens: number;
	outputTokens: number;
	cacheCreationTokens: number;
	cacheReadTokens: number;
	totalTokens?: number;
	totalCost: number;
	storedCost?: number;
	missingPricing?: boolean;
};

export function withUsageCost(
	price: number | undefined | Promise<number | undefined>,
	makeUsage: (cost: number | undefined) => AgentLogUsage,
): AgentLogUsage | Promise<AgentLogUsage> {
	return price == null || typeof price === 'number' ? makeUsage(price) : price.then(makeUsage);
}

export type AgentPricingContext = {
	fetcher: LiteLLMPricingFetcher;
	dispose: () => void;
};

export function createAgentPricingContext(
	context: AdapterContext,
	createFetcher: () => LiteLLMPricingFetcher,
): AgentPricingContext {
	if (context.pricingFetcher != null) {
		return { fetcher: context.pricingFetcher, dispose: () => {} };
	}
	const fetcher = createFetcher();
	return { fetcher, dispose: () => fetcher[Symbol.dispose]() };
}

export type AgentLogLoaderConfig<Entry, Prepared = undefined> = {
	agent: AgentId;
	loadEntries: (
		options: AdapterOptions,
		context: AdapterContext,
		prepared: Prepared,
	) => Promise<Entry[]>;
	prepare?: (options: AdapterOptions, context: AdapterContext) => Promise<Prepared> | Prepared;
	disposePrepared?: (prepared: Prepared) => void;
	getTimestamp: (entry: Entry) => string;
	getSessionId: (entry: Entry) => string;
	getSessionKey?: (entry: Entry) => string;
	getModels: (entry: Entry) => Iterable<string>;
	getUsage: (
		entry: Entry,
		prepared: Prepared,
		options: AdapterOptions,
		context: AdapterContext,
	) => AgentLogUsage | Promise<AgentLogUsage>;
	getMetadata?: (entries: Entry[], kind: ReportKind) => Record<string, unknown> | undefined;
};

export type AgentAdapterDefinition<TSource, TParsed, TRow = AgentUsageRow> = {
	agent: AgentId;
	detect: (options: AdapterOptions) => Promise<boolean>;
	discover: (options: AdapterOptions) => Promise<TSource[]>;
	parse: (
		source: TSource,
		options: AdapterOptions,
		context: AdapterContext,
	) => Promise<TParsed[]> | TParsed[];
	aggregate: (
		parsed: TParsed[],
		kind: ReportKind,
		options: AdapterOptions,
		context: AdapterContext,
	) => Promise<TRow[]> | TRow[];
};

export function defineAgentAdapter<TSource, TParsed, TRow = AgentUsageRow>(
	definition: AgentAdapterDefinition<TSource, TParsed, TRow>,
): AgentAdapterDefinition<TSource, TParsed, TRow> {
	return definition;
}

export function defineAgentLogLoader<Entry, Prepared = undefined>(
	config: AgentLogLoaderConfig<Entry, Prepared>,
): (
	kind: ReportKind,
	options: AdapterOptions,
	context: AdapterContext,
) => Promise<AgentUsageRow[]> {
	return async (kind, options, context) => {
		const since = normalizeDateFilter(options.since);
		const until = normalizeDateFilter(options.until);
		const formatDate = createReportDateFormatter(options.timezone);
		const formatPeriod = createCalendarPeriodFormatter(kind, options.startOfWeek);
		const prepared = (await config.prepare?.(options, context)) as Prepared;
		const groups = new Map<
			string,
			{
				row: AgentUsageRow;
				modelBreakdowns: Map<string, AgentModelBreakdown>;
				entries: Entry[];
			}
		>();

		try {
			const entries = await config.loadEntries(options, context, prepared);
			for (const entry of entries) {
				const date = formatDate(config.getTimestamp(entry));
				if (!isWithinRange(date, since, until)) {
					continue;
				}

				const period = kind === 'session' ? config.getSessionId(entry) : formatPeriod(date);
				const key = kind === 'session' ? (config.getSessionKey?.(entry) ?? period) : period;
				let group = groups.get(key);
				if (group == null) {
					group = {
						row: createEmptyRow(period, config.agent),
						modelBreakdowns: new Map(),
						entries: [],
					};
					groups.set(key, group);
				}

				const pending = config.getUsage(entry, prepared, options, context);
				const usage = 'then' in pending ? await pending : pending;
				group.row.inputTokens += usage.inputTokens;
				group.row.outputTokens += usage.outputTokens;
				group.row.cacheCreationTokens += usage.cacheCreationTokens;
				group.row.cacheReadTokens += usage.cacheReadTokens;
				group.row.totalTokens +=
					usage.totalTokens ??
					usage.inputTokens +
						usage.outputTokens +
						usage.cacheCreationTokens +
						usage.cacheReadTokens;
				group.row.totalCost += usage.totalCost;
				for (const model of config.getModels(entry)) {
					addModelBreakdownUsage(group.modelBreakdowns, model, {
						inputTokens: usage.inputTokens,
						outputTokens: usage.outputTokens,
						cacheCreationTokens: usage.cacheCreationTokens,
						cacheReadTokens: usage.cacheReadTokens,
						cost: usage.totalCost,
						storedCost: usage.storedCost,
						missingPricing: usage.missingPricing,
					});
				}
				group.entries.push(entry);
			}

			const rows = Array.from(groups.values(), ({ row, modelBreakdowns, entries }) => ({
				...row,
				modelsUsed: Array.from(modelBreakdowns.keys()),
				modelBreakdowns: sortModelBreakdownsByCostDesc(Array.from(modelBreakdowns.values())),
				metadata: config.getMetadata?.(entries, kind),
			}));
			return sortRows(rows, kind);
		} finally {
			if (prepared !== undefined) {
				config.disposePrepared?.(prepared);
			}
		}
	};
}

if (import.meta.vitest != null) {
	describe('adapter date formatting', () => {
		beforeEach(() => {
			safeTimeZoneCache.clear();
			dateFormatterCache.clear();
			dateTimeFormatterCache.clear();
			defaultTimeZoneCache = undefined;
		});

		afterEach(() => {
			vi.unstubAllGlobals();
			vi.unstubAllEnvs();
		});

		it('rejects impossible calendar date filters', () => {
			expect(() => normalizeDateFilter('2026-02-31')).toThrow(
				'Invalid date: 2026-02-31. Use YYYY-MM-DD or YYYYMMDD.',
			);
			expect(() => normalizeDateFilter('20261340')).toThrow(
				'Invalid date: 20261340. Use YYYY-MM-DD or YYYYMMDD.',
			);
		});

		it('formats cached date and month keys', () => {
			expect(formatDateKey('2026-05-16T12:34:56.000Z', 'UTC')).toBe('2026-05-16');
			expect(formatMonthKey('2026-05-16T12:34:56.000Z', 'UTC')).toBe('2026-05');
			expect(formatDateKey('2026-05-16T23:34:56.000Z', 'Asia/Tokyo')).toBe('2026-05-17');
		});

		it('uses ISO slices for UTC machine keys without date formatting', () => {
			safeTimeZone('UTC');
			class DateTimeFormatMock {
				constructor() {
					throw new Error('date formatter should not be created');
				}
			}
			vi.stubGlobal('Intl', {
				...Intl,
				DateTimeFormat: DateTimeFormatMock,
			});

			expect(formatDateKey('2026-05-16T12:34:56.000Z', 'UTC')).toBe('2026-05-16');
			expect(formatMonthKey('2026-05-16T12:34:56.000Z', 'UTC')).toBe('2026-05');
		});

		it('keeps day and month boundaries inside a UTC hour', () => {
			vi.stubEnv('TZ', 'Asia/Kolkata');
			const first = '2026-01-31T18:10:00.000Z';
			const second = '2026-01-31T18:40:00.000Z';
			expect(formatDateKey(first)).toBe('2026-01-31');
			expect(formatDateKey(second)).toBe('2026-02-01');
			expect(formatMonthKey(first)).toBe('2026-01');
			expect(formatMonthKey(second)).toBe('2026-02');
		});

		it('uses local Date getters when timezone is omitted', () => {
			vi.stubEnv('TZ', 'Asia/Tokyo');
			const DateTimeFormat = Intl.DateTimeFormat;
			function DateTimeFormatMock(
				locale?: string | string[],
				options?: Intl.DateTimeFormatOptions,
			): Intl.DateTimeFormat {
				if (options?.timeZone != null) {
					throw new Error('date formatter should not be created');
				}
				return new DateTimeFormat(locale, options);
			}
			vi.stubGlobal('Intl', {
				...Intl,
				DateTimeFormat: DateTimeFormatMock,
			});

			expect(formatDateKey('2026-05-16T15:34:56.000Z')).toBe('2026-05-17');
			expect(formatMonthKey('2026-05-16T15:34:56.000Z')).toBe('2026-05');
		});

		it('uses locale formatting directly when it already produces machine date keys', () => {
			const DateTimeFormat = Intl.DateTimeFormat;
			const formatToParts = vi.fn((formatter: Intl.DateTimeFormat, date: Date) =>
				formatter.formatToParts(date),
			);
			function DateTimeFormatMock(
				locale?: string | string[],
				options?: Intl.DateTimeFormatOptions,
			): Intl.DateTimeFormat {
				const formatter = new DateTimeFormat(locale, options);
				return {
					format: (date: Date) => formatter.format(date),
					formatToParts: (date: Date) => formatToParts(formatter, date),
					resolvedOptions: () => formatter.resolvedOptions(),
				} as Intl.DateTimeFormat;
			}
			vi.stubGlobal('Intl', {
				...Intl,
				DateTimeFormat: DateTimeFormatMock,
			});

			expect(formatDateKey('2026-05-16T12:34:56.000Z', 'Etc/GMT+11')).toBe('2026-05-16');
			expect(formatMonthKey('2026-05-16T12:34:56.000Z', 'Etc/GMT+11')).toBe('2026-05');
			expect(formatToParts).not.toHaveBeenCalled();
		});

		it('falls back to date parts when locale display text is not a machine date key', () => {
			const DateTimeFormat = Intl.DateTimeFormat;
			const formatToParts = vi.fn((formatter: Intl.DateTimeFormat, date: Date) =>
				formatter.formatToParts(date),
			);
			function DateTimeFormatMock(
				locale?: string | string[],
				options?: Intl.DateTimeFormatOptions,
			): Intl.DateTimeFormat {
				const formatter = new DateTimeFormat(locale, options);
				return {
					format: () => (options?.day == null ? '05/2026' : '05/16/2026'),
					formatToParts: (date: Date) => formatToParts(formatter, date),
					resolvedOptions: () => formatter.resolvedOptions(),
				} as Intl.DateTimeFormat;
			}
			vi.stubGlobal('Intl', {
				...Intl,
				DateTimeFormat: DateTimeFormatMock,
			});

			expect(formatDateKey('2026-05-16T12:34:56.000Z', 'Etc/GMT+11')).toBe('2026-05-16');
			expect(formatMonthKey('2026-05-16T12:34:56.000Z', 'Etc/GMT+11')).toBe('2026-05');
			expect(formatToParts).toHaveBeenCalledTimes(2);
		});

		it('does not reuse one UTC hour cache entry across non-hour timezone date boundaries', () => {
			expect(formatDateKey('2026-05-31T18:10:00.000Z', 'Asia/Kathmandu')).toBe('2026-05-31');
			expect(formatDateKey('2026-05-31T18:20:00.000Z', 'Asia/Kathmandu')).toBe('2026-06-01');
			expect(formatMonthKey('2026-05-31T18:10:00.000Z', 'Asia/Kathmandu')).toBe('2026-05');
			expect(formatMonthKey('2026-05-31T18:20:00.000Z', 'Asia/Kathmandu')).toBe('2026-06');
		});

		it('falls back to UTC for invalid timezones', () => {
			expect(formatDateKey('2026-05-16T12:34:56.000Z', 'Invalid/Zone')).toBe('2026-05-16');
		});

		it('reuses the resolved local timezone when timezone is omitted', () => {
			const first = safeTimeZone();
			const second = safeTimeZone();

			expect(second).toBe(first);
		});
	});

	describe('defineAgentLogLoader', () => {
		it('does not dispose pricing fetchers owned by shared context', () => {
			const fetcher = new LiteLLMPricingFetcher({ offline: true });
			const dispose = vi.spyOn(fetcher, Symbol.dispose);
			const pricingContext = createAgentPricingContext({ pricingFetcher: fetcher }, () => {
				throw new Error('should not create an owned fetcher');
			});

			expect(pricingContext.fetcher).toBe(fetcher);
			pricingContext.dispose();
			expect(dispose).not.toHaveBeenCalled();
		});

		it('groups log entries into dated usage rows', async () => {
			const loadRows = defineAgentLogLoader({
				agent: 'amp',
				loadEntries: async () => [
					{
						timestamp: '2026-05-16T01:00:00.000Z',
						sessionId: 'thread-a',
						model: 'haiku-4-5',
						inputTokens: 10,
						outputTokens: 3,
						credits: 1.5,
					},
					{
						timestamp: '2026-05-16T02:00:00.000Z',
						sessionId: 'thread-a',
						model: 'opus-4-7',
						inputTokens: 4,
						outputTokens: 2,
						credits: 2,
					},
				],
				getTimestamp: (entry) => entry.timestamp,
				getSessionId: (entry) => entry.sessionId,
				getModels: (entry) => [entry.model],
				getUsage: (entry) => ({
					inputTokens: entry.inputTokens,
					outputTokens: entry.outputTokens,
					cacheCreationTokens: 0,
					cacheReadTokens: 0,
					totalCost: 0,
				}),
				getMetadata: (entries) => ({
					credits: entries.reduce((total, entry) => total + entry.credits, 0),
				}),
			});

			await expect(loadRows('daily', { timezone: 'UTC' }, {})).resolves.toMatchObject([
				{
					period: '2026-05-16',
					agent: 'amp',
					modelsUsed: ['haiku-4-5', 'opus-4-7'],
					inputTokens: 14,
					outputTokens: 5,
					totalTokens: 19,
					metadata: { credits: 3.5 },
				},
			]);
		});

		it('filters local days before grouping a partial week', async () => {
			const loadRows = defineAgentLogLoader({
				agent: 'pi',
				loadEntries: async () => [
					'2026-05-16T23:00:00Z',
					'2026-05-17T01:00:00Z',
					'2026-05-18T01:00:00Z',
					'2026-05-19T01:00:00Z',
				],
				getTimestamp: (value) => value,
				getSessionId: () => 'session',
				getModels: () => ['[pi] gpt-5'],
				getUsage: () => ({
					inputTokens: 1,
					outputTokens: 0,
					cacheCreationTokens: 0,
					cacheReadTokens: 0,
					totalCost: 0,
				}),
			});
			const options = { since: '20260517', until: '20260518', timezone: 'Asia/Tokyo' };
			await expect(loadRows('weekly', options, {})).resolves.toMatchObject([
				{ period: '2026-05-11', inputTokens: 2 },
				{ period: '2026-05-18', inputTokens: 1 },
			]);
			await expect(
				loadRows('weekly', { ...options, startOfWeek: 'sunday' }, {}),
			).resolves.toMatchObject([{ period: '2026-05-17', inputTokens: 3 }]);
		});

		it('uses session identifiers for session reports', async () => {
			const loadRows = defineAgentLogLoader({
				agent: 'pi',
				loadEntries: async () => [
					{
						timestamp: '2026-05-16T01:00:00.000Z',
						sessionId: 'session-a',
						model: '[pi] gpt-5.4',
						totalTokens: 7,
					},
				],
				getTimestamp: (entry) => entry.timestamp,
				getSessionId: (entry) => entry.sessionId,
				getModels: (entry) => [entry.model],
				getUsage: (entry) => ({
					inputTokens: 1,
					outputTokens: 2,
					cacheCreationTokens: 0,
					cacheReadTokens: 3,
					totalTokens: entry.totalTokens,
					totalCost: 0.01,
				}),
			});

			await expect(loadRows('session', { timezone: 'UTC' }, {})).resolves.toMatchObject([
				{
					period: 'session-a',
					agent: 'pi',
					modelsUsed: ['[pi] gpt-5.4'],
					totalTokens: 7,
					totalCost: 0.01,
				},
			]);
		});

		it('prepares shared aggregation state once and uses it after date filtering', async () => {
			const getUsage = vi.fn(
				async (
					entry: {
						timestamp: string;
						sessionId: string;
						model: string;
						inputTokens: number;
					},
					prepared: { multiplier: number },
				) => ({
					inputTokens: entry.inputTokens * prepared.multiplier,
					outputTokens: 0,
					cacheCreationTokens: 0,
					cacheReadTokens: 0,
					totalCost: 0,
				}),
			);
			const disposePrepared = vi.fn();
			const loadRows = defineAgentLogLoader({
				agent: 'amp',
				loadEntries: async () => [
					{
						timestamp: '2026-05-15T01:00:00.000Z',
						sessionId: 'outside',
						model: 'haiku-4-5',
						inputTokens: 100,
					},
					{
						timestamp: '2026-05-16T01:00:00.000Z',
						sessionId: 'inside',
						model: 'haiku-4-5',
						inputTokens: 10,
					},
				],
				prepare: async () => ({ multiplier: 2 }),
				disposePrepared,
				getTimestamp: (entry) => entry.timestamp,
				getSessionId: (entry) => entry.sessionId,
				getModels: (entry) => [entry.model],
				getUsage,
			});

			await expect(
				loadRows('daily', { since: '20260516', until: '20260516', timezone: 'UTC' }, {}),
			).resolves.toMatchObject([
				{
					period: '2026-05-16',
					inputTokens: 20,
					totalTokens: 20,
				},
			]);
			expect(getUsage).toHaveBeenCalledTimes(1);
			expect(disposePrepared).toHaveBeenCalledWith({ multiplier: 2 });
		});
	});
}
