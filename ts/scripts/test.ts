import { mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

const home = mkdtempSync(path.join(tmpdir(), 'ccusage-test-'));
try {
	mkdirSync(path.join(home, '.claude', 'projects'), { recursive: true });
	const env = {
		PATH: process.env.PATH,
		HOME: home,
		CI: 'true',
		TZ: 'UTC',
		DO_NOT_TRACK: '1',
		CCUSAGE_TELEMETRY_DISABLED: '1',
	};
	const commands = [
		[process.execPath, 'test', './test/bun'],
		['node', './node_modules/vitest/vitest.mjs', 'run'],
	];
	for (const cmd of commands) {
		const { exitCode } = Bun.spawnSync(cmd, {
			cwd: path.resolve(import.meta.dir, '..'),
			env,
			stdout: 'inherit',
			stderr: 'inherit',
		});
		if (exitCode !== 0) {
			process.exitCode = exitCode;
			break;
		}
	}
} finally {
	rmSync(home, { recursive: true, force: true });
}
