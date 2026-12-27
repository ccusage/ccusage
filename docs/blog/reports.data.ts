import { readFileSync } from 'node:fs';
import { defineLoader } from 'vitepress';

type Measurements = { wall: number; cpu: number; memory: number };

type Report = {
	command: string;
	release: Measurements;
	current: Measurements;
	copy: Measurements;
};

declare const data: Report[];
export { data };

type Sample = Measurements & {
	round: number;
	build: string;
	digest: string;
};

function median(values: number[]) {
	values.sort((a, b) => a - b);
	const lower = values[5];
	const upper = values[6];
	if (values.length !== 12 || lower === undefined || upper === undefined) {
		throw new Error('Expected twelve measurements per build');
	}
	return (lower + upper) / 2;
}

function summarize(rows: Sample[], build: string) {
	const samples = rows.filter((s) => s.build === build);
	if (new Set(samples.map((s) => s.round)).size !== 12) {
		throw new Error(`Missing or repeated round for ${build}`);
	}
	return {
		wall: median(samples.map((s) => s.wall)),
		cpu: median(samples.map((s) => s.cpu)),
		memory: median(samples.map((s) => s.memory)),
	};
}

export default defineLoader({
	watch: '../public/blog/report-runs.csv',
	load([file]) {
		if (!file) throw new Error('Missing report measurements');
		const groups = new Map<string, Sample[]>();
		const lines = readFileSync(file, 'utf8').trim().split(/\r?\n/);
		if (lines.shift() !== 'command,round,build,wallMs,cpuMs,rssKiB,tokens,outputSha256') {
			throw new Error('Unexpected report columns');
		}
		for (const line of lines) {
			const [command, round, build, wall, cpu, rss, tokens, digest] = line.split(',');
			if (
				!command ||
				!build ||
				!digest ||
				!/^[0-9a-f]{64}$/.test(digest) ||
				!round ||
				!Number.isInteger(Number(round)) ||
				Number(round) < 0 ||
				Number(round) >= 12 ||
				![wall, cpu, rss, tokens].every((v) => Number.isFinite(Number(v)) && Number(v) > 0)
			) {
				throw new Error('Invalid report measurement');
			}
			const rows = groups.get(command) ?? [];
			rows.push({
				round: Number(round),
				build,
				wall: Number(wall),
				cpu: Number(cpu),
				memory: Number(rss) / 1024,
				digest,
			});
			groups.set(command, rows);
		}
		if (groups.size !== 10) throw new Error('Expected ten reports');
		return Array.from(groups, ([command, rows]): Report => {
			if (rows.length !== 36 || new Set(rows.map((s) => s.digest)).size !== 1) {
				throw new Error(`Incomplete or inconsistent results for ${command}`);
			}
			return {
				command,
				release: summarize(rows, 'release'),
				current: summarize(rows, 'current'),
				copy: summarize(rows, 'copy'),
			};
		});
	},
});
