import { existsSync } from 'node:fs';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import process from 'node:process';

const TS_DIR = path.resolve(import.meta.dir, '..');
const DEFAULT_TS_BINARY = path.join(TS_DIR, 'dist', 'ccusage');
// The real Rust 20.1.4 binary. Never use /etc/profiles-per-user/ccusage; that
// wrapper overrides CLAUDE_CONFIG_DIR to iCloud and is not a clean baseline.
const REAL_RUST_BINARY =
	process.env.CCUSAGE_BENCH_RUST_BIN ??
	'/nix/store/q5l6pz1m3sqq7gjxgky667i1krgny57l-ccusage-20.1.4/bin/ccusage';
const EMPTY_HOME = process.env.CCUSAGE_BENCH_HOME ?? '/tmp/ccusage-empty-home2';
const FIXTURE_ROOT = process.env.CCUSAGE_BENCH_FIXTURE_ROOT ?? '/tmp/ccusage-fixtures';

type Fixture = {
	name: string;
	dir: string;
	env: Record<string, string>;
};

type BenchmarkBin = {
	label: string;
	path: string;
};

type Sample = {
	wallMs: number;
	userMs: number;
	sysMs: number;
	maxRssBytes: number;
	exitCode: number;
};

type Aggregate = {
	label: string;
	path: string;
	runs: number;
	wallMs: { mean: number; median: number; min: number; max: number };
	userMs: { mean: number; median: number };
	sysMs: { mean: number; median: number };
	cpuMs: { mean: number; median: number; min: number; max: number };
	maxRssMiB: { mean: number; median: number; max: number };
	samples?: Sample[];
};

type ResultGroup = {
	fixture: string;
	command: string;
	bins: Aggregate[];
};

const KNOWN_FIXTURES: Record<string, Fixture> = {
	small: {
		name: 'small',
		dir: path.join(FIXTURE_ROOT, 'small'),
		env: { CLAUDE_CONFIG_DIR: path.join(FIXTURE_ROOT, 'small') },
	},
	'many-smoke': {
		name: 'many-smoke',
		dir: path.join(FIXTURE_ROOT, 'many-smoke'),
		env: { CLAUDE_CONFIG_DIR: path.join(FIXTURE_ROOT, 'many-smoke') },
	},
	'claude-tiny': {
		name: 'claude-tiny',
		dir: path.join(FIXTURE_ROOT, 'claude-tiny'),
		env: { CLAUDE_CONFIG_DIR: path.join(FIXTURE_ROOT, 'claude-tiny') },
	},
	'codex-small': {
		name: 'codex-small',
		dir: path.join(FIXTURE_ROOT, 'codex-small'),
		env: { CODEX_HOME: path.join(FIXTURE_ROOT, 'codex-small') },
	},
	'large-all': {
		name: 'large-all',
		dir: path.join(FIXTURE_ROOT, 'large-claude'),
		env: {
			CLAUDE_CONFIG_DIR: path.join(FIXTURE_ROOT, 'large-claude'),
			CODEX_HOME: path.join(FIXTURE_ROOT, 'large-codex'),
			GROK_HOME: path.join(FIXTURE_ROOT, 'large-grok'),
			OPENCODE_DATA_DIR: path.join(FIXTURE_ROOT, 'opencode'),
		},
	},
	'large-claude': {
		name: 'large-claude',
		dir: path.join(FIXTURE_ROOT, 'large-claude'),
		env: { CLAUDE_CONFIG_DIR: path.join(FIXTURE_ROOT, 'large-claude') },
	},
	'large-codex': {
		name: 'large-codex',
		dir: path.join(FIXTURE_ROOT, 'large-codex'),
		env: { CODEX_HOME: path.join(FIXTURE_ROOT, 'large-codex') },
	},
	'large-grok': {
		name: 'large-grok',
		dir: path.join(FIXTURE_ROOT, 'large-grok'),
		env: { GROK_HOME: path.join(FIXTURE_ROOT, 'large-grok') },
	},
	opencode: {
		name: 'opencode',
		dir: path.join(FIXTURE_ROOT, 'opencode'),
		env: { OPENCODE_DATA_DIR: path.join(FIXTURE_ROOT, 'opencode') },
	},
	'many-files': {
		name: 'many-files',
		dir: path.join(FIXTURE_ROOT, 'many-files'),
		env: { CLAUDE_CONFIG_DIR: path.join(FIXTURE_ROOT, 'many-files') },
	},
	proxy: {
		name: 'proxy',
		dir: path.join(FIXTURE_ROOT, 'proxy'),
		env: { CLAUDE_CONFIG_DIR: path.join(FIXTURE_ROOT, 'proxy') },
	},
};

const PYTHON_MEASURE = [
	'import json, os, sys, time',
	'cmd = sys.argv[1:]',
	'if not cmd:',
	'    raise SystemExit("missing command")',
	'devnull = os.open(os.devnull, os.O_RDWR)',
	'start = time.perf_counter()',
	'pid = os.fork()',
	'if pid == 0:',
	'    try:',
	'        os.dup2(devnull, 0)',
	'        os.dup2(devnull, 1)',
	'        os.dup2(devnull, 2)',
	'        os.execvpe(cmd[0], cmd, os.environ)',
	'    except BaseException:',
	'        os._exit(127)',
	'_, status, ru = os.wait4(pid, 0)',
	'wall = time.perf_counter() - start',
	'os.close(devnull)',
	'if os.WIFEXITED(status):',
	'    exit_code = os.WEXITSTATUS(status)',
	'elif os.WIFSIGNALED(status):',
	'    exit_code = -os.WTERMSIG(status)',
	'else:',
	'    exit_code = 1',
	'maxrss = ru.ru_maxrss if sys.platform == "darwin" else ru.ru_maxrss * 1024',
	'print(json.dumps({"wallMs": wall * 1000, "userMs": ru.ru_utime * 1000, "sysMs": ru.ru_stime * 1000, "maxRssBytes": maxrss, "exitCode": exit_code}))',
].join('\n');

type Options = {
	fixtures: Fixture[];
	commands: string[];
	bins: BenchmarkBin[];
	warmup: number;
	runs: number;
	outPath: string | undefined;
	includeSamples: boolean;
};

function splitCommand(command: string): string[] {
	const args: string[] = [];
	let current = '';
	let quote: '"' | "'" | undefined;
	for (let index = 0; index < command.length; index++) {
		const char = command[index]!;
		if (quote != null) {
			if (char === quote) {
				quote = undefined;
			} else {
				current += char;
			}
			continue;
		}
		if (char === '"' || char === "'") {
			quote = char;
			continue;
		}
		if (/\s/.test(char)) {
			if (current !== '') {
				args.push(current);
				current = '';
			}
			continue;
		}
		current += char;
	}
	if (quote != null) {
		throw new Error(`Unterminated quote in command: ${command}`);
	}
	if (current !== '') {
		args.push(current);
	}
	if (args.length === 0) {
		throw new Error('Empty --command value');
	}
	return args;
}

function resolveFixture(spec: string): Fixture {
	const known = KNOWN_FIXTURES[spec];
	if (known != null) {
		if (!existsSync(known.dir)) {
			throw new Error(`Fixture directory does not exist: ${known.dir}`);
		}
		return known;
	}
	const [nameAndDir, ...envParts] = spec.split('|');
	const separator = nameAndDir!.indexOf('=');
	const name = separator === -1 ? path.basename(nameAndDir!) : nameAndDir!.slice(0, separator);
	const dir = separator === -1 ? nameAndDir! : nameAndDir!.slice(separator + 1);
	if (name === '' || dir === '') {
		throw new Error(`Invalid --fixture value: ${spec}`);
	}
	if (!existsSync(dir)) {
		throw new Error(`Fixture directory does not exist: ${dir}`);
	}
	if (envParts.length > 0) {
		const env: Record<string, string> = {};
		for (const part of envParts) {
			const envSeparator = part.indexOf('=');
			if (envSeparator <= 0) {
				throw new Error(`Invalid fixture env entry: ${part}`);
			}
			env[part.slice(0, envSeparator)] = part.slice(envSeparator + 1);
		}
		return { name, dir: path.resolve(dir), env };
	}
	const envKey = /codex/i.test(name)
		? 'CODEX_HOME'
		: /grok/i.test(name)
			? 'GROK_HOME'
			: /opencode/i.test(name)
				? 'OPENCODE_DATA_DIR'
				: 'CLAUDE_CONFIG_DIR';
	return { name, dir: path.resolve(dir), env: { [envKey]: path.resolve(dir) } };
}

function parseArgs(argv: string[]): Options {
	const fixtureSpecs: string[] = [];
	const commands: string[] = [];
	const binSpecs: string[] = [];
	let warmup = 3;
	let runs = 10;
	let outPath: string | undefined;
	let includeSamples = false;

	for (let index = 0; index < argv.length; index++) {
		const arg = argv[index]!;
		const next = (): string => {
			const value = argv[++index];
			if (value == null || value === '') {
				throw new Error(`Missing value for ${arg}`);
			}
			return value;
		};
		if (arg === '--help' || arg === '-h') {
			printHelp();
			process.exit(0);
		}
		if (arg === '--fixture') {
			fixtureSpecs.push(next());
		} else if (arg.startsWith('--fixture=')) {
			fixtureSpecs.push(arg.slice('--fixture='.length));
		} else if (arg === '--command') {
			commands.push(next());
		} else if (arg.startsWith('--command=')) {
			commands.push(arg.slice('--command='.length));
		} else if (arg === '--bin') {
			binSpecs.push(next());
		} else if (arg.startsWith('--bin=')) {
			binSpecs.push(arg.slice('--bin='.length));
		} else if (arg === '--warmup') {
			warmup = parseNonNegativeInt(next(), '--warmup');
		} else if (arg.startsWith('--warmup=')) {
			warmup = parseNonNegativeInt(arg.slice('--warmup='.length), '--warmup');
		} else if (arg === '--runs') {
			runs = parsePositiveInt(next(), '--runs');
		} else if (arg.startsWith('--runs=')) {
			runs = parsePositiveInt(arg.slice('--runs='.length), '--runs');
		} else if (arg === '--out') {
			outPath = path.resolve(process.cwd(), next());
		} else if (arg.startsWith('--out=')) {
			outPath = path.resolve(process.cwd(), arg.slice('--out='.length));
		} else if (arg === '--samples') {
			includeSamples = true;
		} else {
			throw new Error(`Unknown argument: ${arg}`);
		}
	}

	if (!existsSync(REAL_RUST_BINARY)) {
		throw new Error(`Real Rust binary not found: ${REAL_RUST_BINARY}`);
	}
	const bins: BenchmarkBin[] = [{ label: 'rust', path: REAL_RUST_BINARY }];
	if (binSpecs.length === 0) {
		if (!existsSync(DEFAULT_TS_BINARY)) {
			throw new Error(
				`${DEFAULT_TS_BINARY} does not exist. Run "bun scripts/compile.ts" first or pass --bin label=path.`,
			);
		}
		bins.push({ label: 'ts', path: DEFAULT_TS_BINARY });
	} else {
		const seenLabels = new Set<string>(['rust']);
		for (const spec of binSpecs) {
			const separator = spec.indexOf('=');
			if (separator <= 0 || separator === spec.length - 1) {
				throw new Error(`Invalid --bin value "${spec}", expected label=path`);
			}
			const label = spec.slice(0, separator);
			if (seenLabels.has(label)) {
				throw new Error(`Duplicate benchmark label: ${label}`);
			}
			seenLabels.add(label);
			const binaryPath = path.resolve(TS_DIR, spec.slice(separator + 1));
			if (!existsSync(binaryPath)) {
				throw new Error(`Binary not found for ${label}: ${binaryPath}`);
			}
			bins.push({ label, path: binaryPath });
		}
	}

	const fixtures =
		fixtureSpecs.length === 0
			? [resolveFixture('small'), resolveFixture('many-smoke')]
			: fixtureSpecs.map(resolveFixture);
	const resolvedCommands = commands.length === 0 ? ['claude daily --offline --json'] : commands;
	const python = Bun.which('python3');
	if (python == null) {
		throw new Error('python3 is required to measure wall/CPU/max RSS per child process');
	}
	const options: Options = {
		fixtures,
		commands: resolvedCommands,
		bins,
		warmup,
		runs,
		outPath,
		includeSamples,
	};
	return options;
}

function parseNonNegativeInt(value: string, flag: string): number {
	if (!/^\d+$/.test(value)) {
		throw new Error(`Invalid ${flag} value: ${value}`);
	}
	return Number.parseInt(value, 10);
}

function parsePositiveInt(value: string, flag: string): number {
	const parsed = parseNonNegativeInt(value, flag);
	if (parsed < 1) {
		throw new Error(`${flag} must be at least 1`);
	}
	return parsed;
}

function printHelp(): void {
	process.stdout.write(
		[
			'Usage: bun scripts/bench.ts [options]',
			'',
			'Measures wall time, user+sys CPU and max RSS per process, interleaving',
			'benchmark binaries across warmups and measured rounds.',
			'',
			'Options:',
			'  --fixture <name|name=path>  Fixture (repeatable). Known: small, many-smoke, claude-tiny, codex-small',
			'  --command <args>            Command arguments after the binary (repeatable)',
			'                              Default: "claude daily --offline --json"',
			'  --bin <label=path>          TS/variant binary (repeatable; Rust real binary is always included)',
			'  --warmup <n>                Warmup rounds per binary (default: 3)',
			'  --runs <n>                  Measured rounds per binary (default: 10)',
			'  --out <path>                Write JSON results to path',
			'  --samples                   Include raw per-run samples in JSON output',
			'  -h, --help                  Show this help',
			'',
			'Environment: HOME=/tmp/ccusage-empty-home2, TZ=UTC, NO_COLOR=1,',
			'COLUMNS=200, LOG_LEVEL=0, plus the fixture path variable. The real Rust',
			`binary is always ${REAL_RUST_BINARY}`,
			'',
		].join('\n'),
	);
}

function makeEnv(fixture: Fixture): Record<string, string> {
	return {
		PATH: '/usr/bin:/bin',
		HOME: EMPTY_HOME,
		TZ: 'UTC',
		NO_COLOR: '1',
		COLUMNS: '200',
		LOG_LEVEL: '0',
		...fixture.env,
	};
}

async function measureOnce(
	python: string,
	binary: string,
	commandArgs: string[],
	env: Record<string, string>,
): Promise<Sample> {
	const proc = Bun.spawn([python, '-c', PYTHON_MEASURE, binary, ...commandArgs], {
		cwd: EMPTY_HOME,
		env,
		stdout: 'pipe',
		stderr: 'pipe',
	});
	const [stdout, stderr, exitCode] = await Promise.all([
		new Response(proc.stdout).text(),
		new Response(proc.stderr).text(),
		proc.exited,
	]);
	if (exitCode !== 0 || stdout.trim() === '') {
		throw new Error(
			`measurement helper failed (exit ${exitCode}): ${stderr.trim() || stdout.trim()}`,
		);
	}
	const sample = JSON.parse(stdout) as Sample;
	if (sample.exitCode !== 0) {
		throw new Error(
			`command failed with exit code ${sample.exitCode}: ${binary} ${commandArgs.join(' ')}`,
		);
	}
	return sample;
}

function mean(values: number[]): number {
	return values.reduce((sum, value) => sum + value, 0) / values.length;
}

function median(values: number[]): number {
	const sorted = [...values].sort((a, b) => a - b);
	const middle = Math.floor(sorted.length / 2);
	if (sorted.length % 2 === 0) {
		return (sorted[middle - 1]! + sorted[middle]!) / 2;
	}
	return sorted[middle]!;
}

function summarize(label: string, binPath: string, samples: Sample[], includeSamples: boolean): Aggregate {
	const walls = samples.map((sample) => sample.wallMs);
	const users = samples.map((sample) => sample.userMs);
	const systems = samples.map((sample) => sample.sysMs);
	const cpus = samples.map((sample) => sample.userMs + sample.sysMs);
	const rssMiB = samples.map((sample) => sample.maxRssBytes / 1024 / 1024);
	return {
		label,
		path: binPath,
		runs: samples.length,
		wallMs: {
			mean: mean(walls),
			median: median(walls),
			min: Math.min(...walls),
			max: Math.max(...walls),
		},
		userMs: { mean: mean(users), median: median(users) },
		sysMs: { mean: mean(systems), median: median(systems) },
		cpuMs: {
			mean: mean(cpus),
			median: median(cpus),
			min: Math.min(...cpus),
			max: Math.max(...cpus),
		},
		maxRssMiB: {
			mean: mean(rssMiB),
			median: median(rssMiB),
			max: Math.max(...rssMiB),
		},
		...(includeSamples ? { samples } : {}),
	};
}

function formatRow(group: ResultGroup, aggregate: Aggregate): string {
	const n = String(aggregate.runs).padStart(3);
	return [
		group.fixture.padEnd(12),
		aggregate.label.padEnd(20),
		n,
		aggregate.wallMs.mean.toFixed(2).padStart(8),
		aggregate.wallMs.median.toFixed(2).padStart(8),
		aggregate.wallMs.min.toFixed(2).padStart(8),
		aggregate.cpuMs.mean.toFixed(2).padStart(8),
		aggregate.maxRssMiB.mean.toFixed(1).padStart(7),
	].join('  ');
}

async function main(): Promise<void> {
	const options = parseArgs(process.argv.slice(2));
	const python = Bun.which('python3');
	if (python == null) {
		throw new Error('python3 is required');
	}
	if (!existsSync(EMPTY_HOME)) {
		await mkdir(EMPTY_HOME, { recursive: true });
	}
	const results: ResultGroup[] = [];
	const header = [
		'fixture'.padEnd(12),
		'bin'.padEnd(20),
		'runs',
		'wall_mean'.padStart(8),
		'wall_med'.padStart(8),
		'wall_min'.padStart(8),
		'cpu_mean'.padStart(8),
		'rss_MiB'.padStart(7),
	].join('  ');
	process.stdout.write(`${header}\n`);
	process.stdout.write(`${'-'.repeat(header.length)}\n`);

	for (const fixture of options.fixtures) {
		const env = makeEnv(fixture);
		for (const command of options.commands) {
			const commandArgs = splitCommand(command);
			// Warm up every binary before any measured round.
			for (let round = 0; round < options.warmup; round++) {
				for (let index = 0; index < options.bins.length; index++) {
					const bin = options.bins[(index + round) % options.bins.length]!;
					await measureOnce(python, bin.path, commandArgs, env);
				}
			}
			const samplesByBin = new Map<string, Sample[]>();
			for (const bin of options.bins) {
				samplesByBin.set(bin.label, []);
			}
			// Rotate order every round so no binary always runs first/last.
			for (let round = 0; round < options.runs; round++) {
				for (let index = 0; index < options.bins.length; index++) {
					const bin = options.bins[(index + round) % options.bins.length]!;
					const sample = await measureOnce(python, bin.path, commandArgs, env);
					samplesByBin.get(bin.label)!.push(sample);
				}
			}
			const group: ResultGroup = {
				fixture: fixture.name,
				command,
				bins: options.bins.map((bin) =>
					summarize(
						bin.label,
						bin.path,
						samplesByBin.get(bin.label)!,
						options.includeSamples,
					),
				),
			};
			results.push(group);
			for (const aggregate of group.bins) {
				process.stdout.write(`${formatRow(group, aggregate)}\n`);
			}
		}
	}

	if (options.outPath != null) {
		await mkdir(path.dirname(options.outPath), { recursive: true });
		const document = {
			measuredAt: new Date().toISOString(),
			platform: process.platform,
			arch: process.arch,
			cwd: EMPTY_HOME,
			emptyHome: EMPTY_HOME,
			rustBinary: REAL_RUST_BINARY,
			warmup: options.warmup,
			runs: options.runs,
			results,
		};
		await writeFile(options.outPath, `${JSON.stringify(document, null, 2)}\n`);
		process.stdout.write(`\nwrote ${options.outPath}\n`);
	}
}

await main();
