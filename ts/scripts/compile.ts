import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { existsSync, statSync } from 'node:fs';
import { mkdir, readFile } from 'node:fs/promises';
import path from 'node:path';
import process from 'node:process';
import { performance } from 'node:perf_hooks';

const TS_DIR = path.resolve(import.meta.dir, '..');
const ENTRYPOINT = path.join(TS_DIR, 'src', 'index.ts');
const DEFAULT_OUTFILE = path.join(TS_DIR, 'dist', 'ccusage');

/**
 * Best-known standalone build flags from ts/perf/BASELINE_REPORT.md.
 *
 * --aot compiles JavaScript to machine code and shrinks the executable from
 * ~140 MB to ~61 MB. --trim drops unused Bun/Node APIs and data. --define
 * removes in-source vitest blocks so they do not bloat the binary or block
 * --trim. Autoload flags are disabled so user .env/bunfig/tsconfig files
 * cannot change a release binary at runtime.
 */
export const RELEASE_BUILD_FLAGS = [
	'--compile',
	'--aot',
	'--minify',
	'--trim',
	'--no-compile-function-source',
	'--define',
	'import.meta.vitest=undefined',
	'--no-compile-autoload-dotenv',
	'--no-compile-autoload-bunfig',
	'--no-compile-autoload-tsconfig',
	'--no-compile-autoload-package-json',
] as const;

function printHelp(): void {
	process.stdout.write(
		[
			'Usage: bun scripts/compile.ts [--outfile <path>]',
			'',
			'Builds the standalone TypeScript ccusage binary with the release AOT flags.',
			`Default output: ${DEFAULT_OUTFILE}`,
			'',
		].join('\n'),
	);
}

function parseOutfile(argv: string[]): string {
	let outfile = DEFAULT_OUTFILE;
	for (let index = 0; index < argv.length; index++) {
		const arg = argv[index]!;
		if (arg === '--help' || arg === '-h') {
			printHelp();
			process.exit(0);
		}
		if (arg === '--outfile' || arg === '-o') {
			const value = argv[++index];
			if (value == null || value === '') {
				throw new Error(`Missing value for ${arg}`);
			}
			outfile = path.resolve(process.cwd(), value);
			continue;
		}
		if (arg.startsWith('--outfile=')) {
			const value = arg.slice('--outfile='.length);
			if (value === '') {
				throw new Error('Missing value for --outfile');
			}
			outfile = path.resolve(process.cwd(), value);
			continue;
		}
		throw new Error(`Unknown argument: ${arg}`);
	}
	return outfile;
}

async function main(): Promise<void> {
	const outfile = parseOutfile(process.argv.slice(2));
	if (!existsSync(ENTRYPOINT)) {
		throw new Error(`Entrypoint not found: ${ENTRYPOINT}`);
	}
	if (!existsSync(path.join(TS_DIR, 'node_modules'))) {
		throw new Error(
			`Missing ${path.join(TS_DIR, 'node_modules')}. Run "bun install --frozen-lockfile" in ts/ first.`,
		);
	}

	await mkdir(path.dirname(outfile), { recursive: true });
	const args = [
		'build',
		ENTRYPOINT,
		...RELEASE_BUILD_FLAGS,
		'--outfile',
		outfile,
	];
	const startedAt = performance.now();
	const bun = process.execPath;
	const result = spawnSync(bun, args, { cwd: TS_DIR, stdio: 'inherit' });
	const elapsedMs = performance.now() - startedAt;
	if (result.error != null) {
		throw result.error;
	}
	if (result.status !== 0) {
		throw new Error(`bun build failed with exit code ${result.status ?? 'unknown'}`);
	}

	const bytes = await readFile(outfile);
	const sha256 = createHash('sha256').update(bytes).digest('hex');
	process.stdout.write(
		[
			`built ${outfile}`,
			`  size: ${statSync(outfile).size} bytes (${(statSync(outfile).size / 1024 / 1024).toFixed(2)} MiB)`,
			`  sha256: ${sha256}`,
			`  build wall: ${elapsedMs.toFixed(1)} ms`,
			'',
		].join('\n'),
	);
}

await main();
