import { existsSync, realpathSync, statSync } from 'node:fs';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import process from 'node:process';

const TS_DIR = path.resolve(import.meta.dir, '..');
const DEFAULT_TS_BINARY = path.join(TS_DIR, 'dist', 'ccusage');
const FIXTURE_ROOT = path.resolve(
	process.env.CCUSAGE_BENCH_FIXTURE_ROOT ?? '/tmp/ccusage-fixtures',
);

type Fixture = {
	name: string;
	env: Record<string, string>;
};

type Workload = { fixture: Fixture; command: string };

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

const SUITE: [string, string][] = [
	['large-claude', 'claude daily'],
	['large-claude', 'claude session'],
	['large-claude', 'claude daily --since 20260726'],
	['large-claude', 'claude daily --since 20260916'],
	['large-codex', 'codex daily'],
	['large-codex', 'codex session'],
	['large-grok', 'grok daily'],
	['large-grok', 'grok session'],
	['opencode', 'opencode daily'],
	['opencode', 'opencode session'],
	['large-all', 'daily'],
	['many-files', 'claude daily'],
	['proxy', 'claude daily'],
	['small', 'daily'],
];

const FIXTURE_VARS = [
	'CLAUDE_CONFIG_DIR',
	'CODEX_HOME',
	'GROK_HOME',
	'OPENCODE_DATA_DIR',
	'PI_AGENT_DIR',
	'AMP_DATA_DIR',
];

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
	workloads: Workload[];
	verify?: BenchmarkBin;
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

function fixtureDirectory(dir: string): string {
	const resolved = realpathSync(dir);
	if (!statSync(resolved).isDirectory()) {
		throw new Error(`Expected a fixture directory at ${dir}`);
	}
	if (
		resolved.includes('/Library/Mobile Documents/') ||
		resolved.includes('/Library/CloudStorage/')
	) {
		throw new Error('Use generated fixtures outside cloud storage');
	}
	return resolved;
}

function claudeFixture(): string {
	const standalone = path.join(FIXTURE_ROOT, 'large-claude');
	return existsSync(standalone) ? standalone : path.join(FIXTURE_ROOT, 'large');
}

function resolveFixture(spec: string): Fixture {
	if (spec === 'large-claude')
		return { name: spec, env: { CLAUDE_CONFIG_DIR: fixtureDirectory(claudeFixture()) } };
	if (spec === 'large-all') {
		return {
			name: spec,
			env: {
				CLAUDE_CONFIG_DIR: fixtureDirectory(claudeFixture()),
				CODEX_HOME: fixtureDirectory(path.join(FIXTURE_ROOT, 'large-codex')),
				GROK_HOME: fixtureDirectory(path.join(FIXTURE_ROOT, 'large-grok')),
				OPENCODE_DATA_DIR: fixtureDirectory(path.join(FIXTURE_ROOT, 'opencode')),
			},
		};
	}
	const [nameAndDir, ...envParts] = spec.split('|');
	const separator = nameAndDir!.indexOf('=');
	const name = separator === -1 ? path.basename(nameAndDir!) : nameAndDir!.slice(0, separator);
	const dir =
		separator === -1
			? nameAndDir!.includes(path.sep)
				? nameAndDir!
				: path.join(FIXTURE_ROOT, name)
			: nameAndDir!.slice(separator + 1);
	if (!name || !dir) throw new Error(`Invalid --fixture value: ${spec}`);
	const root = fixtureDirectory(dir);
	const env: Record<string, string> = {};
	for (const part of envParts) {
		const index = part.indexOf('=');
		const variable = part.slice(0, index);
		if (index <= 0 || !FIXTURE_VARS.includes(variable) || index === part.length - 1) {
			throw new Error(`Invalid fixture variable: ${variable}`);
		}
		env[variable] = fixtureDirectory(path.resolve(root, part.slice(index + 1)));
	}
	if (envParts.length === 0) {
		const key = /codex/i.test(name)
			? 'CODEX_HOME'
			: /grok/i.test(name)
				? 'GROK_HOME'
				: /opencode/i.test(name)
					? 'OPENCODE_DATA_DIR'
					: 'CLAUDE_CONFIG_DIR';
		env[key] = root;
	}
	return { name, env };
}

function parseArgs(argv: string[]): Options {
	const fixtureSpecs: string[] = [];
	const commands: string[] = [];
	const binSpecs: string[] = [];
	let warmup = 3;
	let runs = 10;
	let outPath: string | undefined;
	let includeSamples = false;
	let suite = false;
	let verifyLabel: string | undefined;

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
		if (arg === '--suite') {
			suite = true;
		} else if (arg === '--verify') {
			verifyLabel = next();
		} else if (arg.startsWith('--verify=')) {
			verifyLabel = arg.slice('--verify='.length);
		} else if (arg === '--fixture') {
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

	const rustBinary = process.env.CCUSAGE_BENCH_RUST_BIN;
	if (!rustBinary || !path.isAbsolute(rustBinary)) {
		throw new Error(
			'Set CCUSAGE_BENCH_RUST_BIN to the absolute path of the unwrapped Rust executable',
		);
	}
	const bins: BenchmarkBin[] = [{ label: 'rust', path: realpathSync(rustBinary) }];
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

	if (suite && (commands.length > 0 || fixtureSpecs.length > 0)) {
		throw new Error('--suite cannot be combined with --fixture or --command');
	}
	const label = verifyLabel ?? (suite ? 'ts' : undefined);
	const verify = bins.find((bin) => bin.label === label);
	if (label != null && (verify == null || label === 'rust')) {
		throw new Error(`Select a candidate with --verify and --bin ${label}=path`);
	}
	if (commands.length === 0) commands.push('claude daily --offline --json');
	if (fixtureSpecs.length === 0) fixtureSpecs.push('small');
	const workloads = suite
		? SUITE.map(([name, args]) => ({
				fixture: resolveFixture(name),
				command: `${args} --offline --json`,
			}))
		: fixtureSpecs
				.map(resolveFixture)
				.flatMap((fixture) => commands.map((command) => ({ fixture, command })));
	const options: Options = {
		workloads,
		verify,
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
			'  --suite                     Run the 14 reference cases and verify the ts binary against Rust',
			'  --verify <label>            Compare full JSON against Rust before timing a candidate',
			'  --fixture <name|name=path>  Generated fixture under CCUSAGE_BENCH_FIXTURE_ROOT or at path',
			'  --command <args>            Command arguments after the binary (repeatable)',
			'                              Default: "claude daily --offline --json"',
			'  --bin <label=path>          TS/variant binary (repeatable; Rust real binary is always included)',
			'  --warmup <n>                Warmup rounds per binary (default: 3)',
			'  --runs <n>                  Measured rounds per binary (default: 10)',
			'  --out <path>                Write JSON results to path',
			'  --samples                   Include raw per-run samples in JSON output',
			'  -h, --help                  Show this help',
			'',
			'Set CCUSAGE_BENCH_RUST_BIN to an unwrapped Rust executable and',
			'CCUSAGE_BENCH_FIXTURE_ROOT to a local directory of generated fixtures.',
			'Each run uses a temporary HOME, UTC and disabled telemetry.',
			'',
		].join('\n'),
	);
}

function makeEnv(fixture: Fixture, home: string): Record<string, string> {
	return {
		PATH: '/usr/bin:/bin',
		HOME: home,
		DO_NOT_TRACK: '1',
		CCUSAGE_TELEMETRY_DISABLED: '1',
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
		cwd: env.HOME,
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

function summarize(
	label: string,
	binPath: string,
	samples: Sample[],
	includeSamples: boolean,
): Aggregate {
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

async function checkExecutable(bin: BenchmarkBin): Promise<void> {
	// A launcher can silently replace CLAUDE_CONFIG_DIR with an iCloud-backed directory.
	const header = await Bun.file(bin.path).slice(0, 4).arrayBuffer();
	const magic = header.byteLength === 4 ? new DataView(header).getUint32(0) : 0;
	if (![0x7f454c46, 0xcffaedfe, 0xfeedfacf, 0xcafebabe, 0xcafebabf].includes(magic)) {
		throw new Error(`Use an ELF or Mach-O executable for ${bin.label}, without a wrapper`);
	}
}

function difference(a: unknown, b: unknown, key = '$'): string | undefined {
	if (a === b) return;
	if (typeof a === 'number' && typeof b === 'number' && /cost/i.test(key.split('.').at(-1)!)) {
		if (Math.abs(a - b) <= Math.max(1e-10, 1e-12 * Math.max(Math.abs(a), Math.abs(b)))) return;
	}
	if (
		!a ||
		!b ||
		typeof a !== 'object' ||
		typeof b !== 'object' ||
		Array.isArray(a) !== Array.isArray(b)
	)
		return key;
	for (const field of new Set([...Object.keys(a), ...Object.keys(b)])) {
		const child = `${key}.${field}`;
		if (!Object.hasOwn(a, field) || !Object.hasOwn(b, field)) return child;
		const mismatch = difference(Reflect.get(a, field), Reflect.get(b, field), child);
		if (mismatch != null) return mismatch;
	}
}

async function readReport(
	bin: BenchmarkBin,
	args: string[],
	env: Record<string, string>,
): Promise<unknown> {
	const proc = Bun.spawn([bin.path, ...args], {
		env,
		cwd: env.HOME,
		stdin: 'ignore',
		stdout: 'pipe',
		stderr: 'ignore',
	});
	const [text, code] = await Promise.all([new Response(proc.stdout).text(), proc.exited]);
	if (code !== 0) throw new Error(`${bin.label} failed verification with exit code ${code}`);
	return JSON.parse(text) as unknown;
}

async function run(options: Options, home: string, python: string): Promise<void> {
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

	for (const { fixture, command } of options.workloads) {
		const env = makeEnv(fixture, home);
		const commandArgs = splitCommand(command);
		if (options.verify != null) {
			if (!commandArgs.includes('--json') || !commandArgs.includes('--offline')) {
				throw new Error('Verification requires --json and --offline');
			}
			const reference = await readReport(options.bins[0]!, commandArgs, env);
			const candidate = await readReport(options.verify, commandArgs, env);
			const mismatch = difference(reference, candidate);
			if (mismatch != null) throw new Error(`${fixture.name} ${command} differs at ${mismatch}`);
		}
		process.stdout.write(`${command}\n`);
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
				summarize(bin.label, bin.path, samplesByBin.get(bin.label)!, options.includeSamples),
			),
		};
		results.push(group);
		for (const aggregate of group.bins) {
			process.stdout.write(`${formatRow(group, aggregate)}\n`);
		}
	}

	if (options.outPath != null) {
		await mkdir(path.dirname(options.outPath), { recursive: true });
		const document = {
			measuredAt: new Date().toISOString(),
			platform: process.platform,
			arch: process.arch,
			verified: options.verify?.label,
			rustBinary: options.bins[0]!.path,
			warmup: options.warmup,
			runs: options.runs,
			results,
		};
		await writeFile(options.outPath, `${JSON.stringify(document, null, 2)}\n`);
		process.stdout.write(`\nwrote ${options.outPath}\n`);
	}
}

const options = parseArgs(process.argv.slice(2));
const python = Bun.which('python3');
if (python == null) throw new Error('python3 is required to measure child processes');
for (const bin of options.bins) await checkExecutable(bin);
const parent = path.resolve(process.env.CCUSAGE_BENCH_HOME ?? tmpdir());
await mkdir(parent, { recursive: true });
const home = await mkdtemp(path.join(parent, 'ccusage-bench-'));
try {
	await run(options, home, python);
} finally {
	await rm(home, { recursive: true, force: true });
}
