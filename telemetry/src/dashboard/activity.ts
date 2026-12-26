import { DAY_MS, utcDay } from './format.ts';

export type ActivityDay = {
	date: string;
	dailyActiveUsers: number;
	weeklyActiveUsers: number;
	monthlyActiveUsers: number;
};

export function visibleDays(
	days: readonly ActivityDay[],
	windowDays: number,
	now: number,
): { start: Date; end: Date; rows: ActivityDay[] } {
	const latest = days.at(-1);
	const end = new Date(latest ? utcDay(latest.date) : Math.floor(now / DAY_MS) * DAY_MS - DAY_MS);
	const start = new Date(end.getTime() - (windowDays - 1) * DAY_MS);
	const rows = days.filter((row) => {
		const day = utcDay(row.date);
		return day >= start.getTime() && day <= end.getTime();
	});
	return { start, end, rows };
}
