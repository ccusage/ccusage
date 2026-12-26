import { barY, defineChart, lineY, mountChart, stack } from '@tanstack/charts';
import { scaleBand } from '@tanstack/charts/scales/band';
import { scaleLinear } from '@tanstack/charts/scales/linear';
import { scaleUtc } from '@tanstack/charts/scales/time';
import { tooltip } from '@tanstack/charts/tooltip';

import type { visibleDays } from './activity.ts';
import type { DownloadDay } from './downloads.ts';
import { DAY_MS, dateFormat, numberFormat, utcDay } from './format.ts';
import { seriesColorVariable, type ShareView } from './share.ts';

type ActivityPoint = { date: Date; value: number; label: string };
type ChartColors = {
	daily: string;
	weekly: string;
	monthly: string;
	border: string;
	muted: string;
	background: string;
};

const series = [
	{ key: 'dailyActiveUsers', label: 'Daily', color: 'daily' },
	{ key: 'weeklyActiveUsers', label: 'Weekly', color: 'weekly' },
	{ key: 'monthlyActiveUsers', label: 'Monthly', color: 'monthly' },
] as const;

function readChartColors(root: HTMLElement): ChartColors {
	const styles = getComputedStyle(root);
	const color = (name: string) => styles.getPropertyValue(name).trim();
	return {
		daily: color('--daily'),
		weekly: color('--weekly'),
		monthly: color('--monthly'),
		border: color('--border'),
		muted: color('--muted'),
		background: color('--bg'),
	};
}

function createChartDefinition(visible: ReturnType<typeof visibleDays>, colors: ChartColors) {
	const { start, end, rows } = visible;
	const maximum = Math.max(1, ...rows.flatMap((row) => series.map(({ key }) => row[key])));
	const marks = series.flatMap(({ key, label, color }) => {
		const runs: ActivityPoint[][] = [];
		let run: ActivityPoint[] = [];
		let previous = -DAY_MS;
		for (const row of rows) {
			const timestamp = utcDay(row.date);
			if (timestamp !== previous + DAY_MS && run.length > 0) {
				runs.push(run);
				run = [];
			}
			run.push({ date: new Date(timestamp), value: row[key], label });
			previous = timestamp;
		}
		if (run.length > 0) runs.push(run);
		return (rows.length > 0 ? runs : [[]]).map((points, index) =>
			lineY(points, {
				x: 'date',
				y: 'value',
				id: `${label.toLowerCase()}-${index}`,
				stroke: colors[color],
				strokeWidth: 2.5,
				points: true,
			}),
		);
	});

	return defineChart({
		marks,
		theme: {
			foreground: colors.muted,
			muted: colors.muted,
			grid: colors.border,
			background: colors.background,
			palette: [colors.daily, colors.weekly, colors.monthly],
		},
		scales: {
			x: {
				scale: scaleUtc().domain([start, end]),
				grid: { stroke: colors.border, strokeOpacity: 0.65 },
				axis: {
					ticks: { count: 5, format: (value) => dateFormat.format(value) },
					tickLabels: { fontSize: 12, thin: { priority: 'ends' } },
				},
			},
			y: {
				scale: scaleLinear().domain([0, maximum]),
				grid: { stroke: colors.border, strokeOpacity: 0.65 },
				axis: {
					ticks: { format: (value) => numberFormat.format(value) },
					tickLabels: { fontSize: 12 },
				},
			},
		},
		tooltip: {
			use: tooltip,
			format: (point) =>
				`${dateFormat.format(point.xValue)} · ${point.datum.label}: ${numberFormat.format(point.yValue)}`,
		},
	});
}

function readSeriesColors(root: HTMLElement, keys: readonly string[]): Map<string, string> {
	const styles = getComputedStyle(root);
	return new Map(
		keys.map((key) => [key, styles.getPropertyValue(seriesColorVariable(keys, key)).trim()]),
	);
}

function createShareDefinition(view: ShareView, colors: ChartColors, series: Map<string, string>) {
	const percent = new Intl.NumberFormat('en-GB', { style: 'percent', maximumFractionDigits: 1 });
	const tickEvery = Math.max(1, Math.ceil(view.dates.length / 5));
	return defineChart({
		marks: [
			barY(view.rows, {
				x: 'date',
				y: 'users',
				z: 'key',
				fill: (row) => series.get(row.key) ?? colors.muted,
				stroke: colors.background,
				strokeWidth: 1,
				layout: stack({ order: [...view.keys], offset: 'normalize' }),
				inset: 1,
			}),
		],
		theme: {
			foreground: colors.muted,
			muted: colors.muted,
			grid: colors.border,
			background: colors.background,
		},
		scales: {
			x: {
				scale: scaleBand<string>().domain(view.dates).padding(0.15),
				axis: {
					ticks: {
						values: view.dates.filter((_, index) => index % tickEvery === tickEvery - 1),
						format: (value) => dateFormat.format(utcDay(String(value))),
					},
					tickLabels: { fontSize: 12, thin: { priority: 'ends' } },
				},
			},
			y: {
				scale: scaleLinear().domain([0, 1]),
				grid: { stroke: colors.border, strokeOpacity: 0.65 },
				axis: {
					ticks: { count: 5, format: (value) => percent.format(value) },
					tickLabels: { fontSize: 12 },
				},
			},
		},
		tooltip: {
			use: tooltip,
			format: (point) =>
				`${dateFormat.format(utcDay(point.datum.date))} · ${point.datum.key}: ${numberFormat.format(point.datum.users)} (${percent.format(point.datum.share)})`,
		},
	});
}

type DownloadPoint = { date: Date; value: number };

function createDownloadsDefinition(days: readonly DownloadDay[], colors: ChartColors) {
	const points = days.map(({ date, downloads }) => ({
		date: new Date(utcDay(date)),
		value: downloads,
	}));
	const first = days.at(0);
	const last = days.at(-1);
	const end = new Date(last ? utcDay(last.date) : 0);
	const start = new Date(first ? utcDay(first.date) : 0);
	return defineChart({
		marks: [
			lineY(points, {
				x: 'date',
				y: 'value',
				id: 'npm',
				stroke: colors.daily,
				strokeWidth: 2,
				points: days.length <= 90,
			}),
		],
		theme: {
			foreground: colors.muted,
			muted: colors.muted,
			grid: colors.border,
			background: colors.background,
			palette: [colors.daily],
		},
		scales: {
			x: {
				scale: scaleUtc().domain([start, end]),
				grid: { stroke: colors.border, strokeOpacity: 0.65 },
				axis: {
					ticks: { count: 5, format: (value) => dateFormat.format(value) },
					tickLabels: { fontSize: 12, thin: { priority: 'ends' } },
				},
			},
			y: {
				scale: scaleLinear().domain([0, Math.max(1, ...points.map(({ value }) => value))]),
				grid: { stroke: colors.border, strokeOpacity: 0.65 },
				axis: {
					ticks: { format: (value) => numberFormat.format(value) },
					tickLabels: { fontSize: 12 },
				},
			},
		},
		tooltip: {
			use: tooltip,
			format: (point) =>
				`${dateFormat.format(point.xValue)} · ${numberFormat.format(point.yValue)} downloads`,
		},
	});
}

export type ChartProps = { label: string } & (
	| { activity: ReturnType<typeof visibleDays> }
	| { downloads: readonly DownloadDay[] }
	| { shares: ShareView }
);

export function mount(element: HTMLDivElement, props: ChartProps) {
	const root = document.documentElement;
	const colors = readChartColors(root);
	const options = {
		initialWidth: Math.max('shares' in props ? 280 : 320, element.clientWidth),
		ariaLabel: props.label,
	};
	if ('activity' in props) {
		return mountChart<ActivityPoint, Date, number>(element, {
			...options,
			definition: createChartDefinition(props.activity, colors),
			height: 300,
		});
	}
	if ('downloads' in props) {
		return mountChart<DownloadPoint, Date, number>(element, {
			...options,
			definition: createDownloadsDefinition(props.downloads, colors),
			height: 260,
		});
	}
	return mountChart(element, {
		...options,
		definition: createShareDefinition(
			props.shares,
			colors,
			readSeriesColors(root, props.shares.keys),
		),
		height: 200,
	});
}
