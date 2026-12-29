import { readFileSync } from 'node:fs';
import { basename } from 'node:path';
import { defineLoader } from 'vitepress';

type Measurements = { wall: number; cpu: number; memory: number };

type Report = {
	command: string;
	release: Measurements;
	current: Measurements;
	copy: Measurements;
};

type Machine = { label: string; reports: Report[]; additional?: Report[] };

type Comparison = {
	release: string;
	current: string;
	machines: [Machine, ...Machine[]];
};

declare const data: Record<'20.1.5' | '20.1.6', Comparison>;
export { data };

type Sample = Measurements & {
	round: number;
	build: string;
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

function readReports(
	file: string | undefined,
	expected: number,
	outputs = new Map<string, string>(),
) {
	if (!file) throw new Error('Missing report measurements');
	const groups = new Map<string, Sample[]>();
	const lines = readFileSync(file, 'utf8').trim().split(/\r?\n/);
	if (lines.shift() !== 'command,round,build,wallMs,cpuMs,rssKiB,tokens,outputSha256') {
		throw new Error('Unexpected report columns');
	}
	for (const line of lines) {
		const columns = line.split(',');
		const [command, round, build, wall, cpu, rss, tokens, digest] = columns;
		if (
			columns.length !== 8 ||
			!command ||
			!build ||
			!digest ||
			!tokens ||
			!Number.isSafeInteger(Number(tokens)) ||
			!/^[0-9a-f]{64}$/.test(digest) ||
			!round ||
			!Number.isInteger(Number(round)) ||
			Number(round) < 0 ||
			Number(round) >= 12 ||
			![wall, cpu, rss, tokens].every((v) => Number.isFinite(Number(v)) && Number(v) > 0)
		) {
			throw new Error('Invalid report measurement');
		}
		const output = digest + '/' + tokens;
		if (outputs.has(command) && outputs.get(command) !== output) {
			throw new Error(`Different report contents for ${command} in ${file}`);
		}
		outputs.set(command, output);
		const rows = groups.get(command) ?? [];
		rows.push({
			round: Number(round),
			build,
			wall: Number(wall),
			cpu: Number(cpu),
			memory: Number(rss) / 1024,
		});
		groups.set(command, rows);
	}
	if (groups.size !== expected) throw new Error(`Expected ${expected} reports in ${file}`);
	return Array.from(groups, ([command, rows]): Report => {
		if (rows.length !== 36) {
			throw new Error(`Incomplete or inconsistent results for ${command}`);
		}
		return {
			command,
			release: summarize(rows, 'release'),
			current: summarize(rows, 'current'),
			copy: summarize(rows, 'copy'),
		};
	});
}

export default defineLoader({
	watch: '../public/blog/report-runs*.csv',
	load(files) {
		const inputs = new Map(files.map((file) => [basename(file), file]));
		const outputs = new Map<string, string>();
		function linux(cpus: number) {
			return {
				label: `Linux · ${cpus} vCPUs`,
				reports: readReports(inputs.get(`report-runs-20-1-6-linux-${cpus}.csv`), 19, outputs),
				additional: readReports(
					inputs.get(`report-runs-20-1-6-individual-${cpus}.csv`),
					28,
					outputs,
				),
			};
		}
		const machines = [linux(8), linux(32)] satisfies Comparison['machines'];
		if (outputs.size !== 47) throw new Error('Expected 47 distinct reports');
		for (const group of ['reports', 'additional'] as const) {
			const [first, second] = machines;
			if (first[group].some(({ command }, index) => command !== second[group][index]?.command)) {
				throw new Error('Different report order between CPU counts');
			}
		}
		return {
			'20.1.5': {
				release: 'v20.1.4',
				current: 'c20dc43dd',
				machines: [
					{ label: 'Linux · 32 vCPUs', reports: readReports(inputs.get('report-runs.csv'), 10) },
				],
			},
			'20.1.6': {
				release: 'v20.1.5',
				current: '3df236529',
				machines,
			},
		} satisfies typeof data;
	},
});
