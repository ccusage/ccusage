import { spawnSync } from 'node:child_process';
import { mkdir } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { regex } from 'arkregex';
import { createFixture } from 'fs-fixture';

type DailyJsonOutput = {
	daily: Array<{
		agent: string;
		period: string;
		inputTokens: number;
		outputTokens: number;
		cacheCreationTokens: number;
		cacheReadTokens: number;
		totalTokens: number;
		metadata?: {
			agents?: string[];
		};
	}>;
};

type IsolatedEnvDirs = {
	home: string;
	config: string;
	data: string;
	state: string;
	cache: string;
	tmp: string;
	amp: string;
	codex: string;
	opencode: string;
	pi: string;
	grok: string;
};

async function createIsolatedEnvDirs(root: string): Promise<IsolatedEnvDirs> {
	const isolated = path.join(root, '.isolated');
	const home = path.join(isolated, 'home');
	const dirs: IsolatedEnvDirs = {
		home,
		config: path.join(home, '.config'),
		data: path.join(home, '.local', 'share'),
		state: path.join(home, '.local', 'state'),
		cache: path.join(home, '.cache'),
		tmp: path.join(isolated, 'tmp'),
		amp: path.join(isolated, 'agents', 'amp'),
		codex: path.join(isolated, 'agents', 'codex'),
		opencode: path.join(isolated, 'agents', 'opencode'),
		pi: path.join(isolated, 'agents', 'pi'),
		grok: path.join(isolated, 'agents', 'grok'),
	};
	await Promise.all(Object.values(dirs).map(async (dir) => mkdir(dir, { recursive: true })));
	return dirs;
}

function createBaseCliEnv(dirs: IsolatedEnvDirs): NodeJS.ProcessEnv {
	return {
		CCUSAGE_TELEMETRY_DISABLED: '1',
		CI: 'true',
		COLUMNS: '200',
		DO_NOT_TRACK: '1',
		HOME: dirs.home,
		LOG_LEVEL: '3',
		NO_COLOR: '1',
		PATH: process.env.PATH,
		TMPDIR: dirs.tmp,
		TZ: 'UTC',
		USERPROFILE: dirs.home,
		XDG_CACHE_HOME: dirs.cache,
		XDG_CONFIG_HOME: dirs.config,
		XDG_DATA_HOME: dirs.data,
		XDG_STATE_HOME: dirs.state,
	};
}

async function createCliEnv(fixturePath: string): Promise<NodeJS.ProcessEnv> {
	const dirs = await createIsolatedEnvDirs(fixturePath);
	return {
		...createBaseCliEnv(dirs),
		AMP_DATA_DIR: dirs.amp,
		CLAUDE_CONFIG_DIR: fixturePath,
		CODEX_HOME: dirs.codex,
		GROK_HOME: dirs.grok,
		OPENCODE_DATA_DIR: dirs.opencode,
		PI_AGENT_DIR: dirs.pi,
	};
}

function createAgentFixtureTree() {
	return {
		amp: {
			threads: {
				'amp-thread.json': JSON.stringify({
					v: 195,
					id: 'T-e2e-amp',
					created: 1_763_894_400_000,
					title: 'E2E Amp',
					messages: [
						{
							role: 'assistant',
							messageId: 1,
							usage: {
								model: 'claude-haiku-4-5-20251001',
								inputTokens: 100,
								outputTokens: 50,
								cacheCreationInputTokens: 20,
								cacheReadInputTokens: 10,
							},
						},
					],
					usageLedger: {
						events: [
							{
								id: 'amp-event-1',
								timestamp: '2026-01-02T00:00:00.000Z',
								model: 'claude-haiku-4-5-20251001',
								credits: 1.5,
								tokens: { input: 100, output: 50 },
								operationType: 'inference',
								toMessageId: 1,
							},
						],
					},
				}),
			},
		},
		claude: {
			projects: {
				project: {
					'session-id.jsonl': JSON.stringify({
						timestamp: '2026-01-02T00:00:00.000Z',
						sessionId: 'claude-session',
						message: {
							role: 'assistant',
							id: 'claude-message',
							model: 'claude-sonnet-4-20250514',
							usage: {
								input_tokens: 100,
								output_tokens: 50,
								cache_creation_input_tokens: 20,
								cache_read_input_tokens: 10,
							},
						},
						requestId: 'claude-request',
						costUSD: 0.25,
						version: '1.0.0',
					}),
				},
			},
		},
		codex: {
			sessions: {
				'codex-session.jsonl': [
					JSON.stringify({
						timestamp: '2026-01-02T00:00:00.000Z',
						type: 'turn_context',
						payload: { model: 'gpt-5' },
					}),
					JSON.stringify({
						timestamp: '2026-01-02T00:00:01.000Z',
						type: 'event_msg',
						payload: {
							type: 'token_count',
							info: {
								total_token_usage: {
									input_tokens: 100,
									cached_input_tokens: 10,
									output_tokens: 50,
									reasoning_output_tokens: 0,
									total_tokens: 150,
								},
								model: 'gpt-5',
							},
						},
					}),
				].join('\n'),
			},
		},
		opencode: {
			storage: {
				message: {
					'message.json': JSON.stringify({
						id: 'opencode-message',
						sessionID: 'opencode-session',
						providerID: 'anthropic',
						modelID: 'claude-sonnet-4-20250514',
						time: {
							created: 1_767_312_000_000,
						},
						tokens: {
							input: 100,
							output: 50,
							cache: {
								read: 10,
								write: 20,
							},
						},
					}),
				},
				session: {
					'session.json': JSON.stringify({
						id: 'opencode-session',
						title: 'E2E OpenCode',
						projectID: 'project',
						directory: '/tmp/project',
					}),
				},
			},
		},
		pi: {
			sessions: {
				project: {
					'session-id.jsonl': JSON.stringify({
						type: 'message',
						timestamp: '2026-01-02T00:00:00.000Z',
						message: {
							role: 'assistant',
							model: 'claude-opus-4-20250514',
							usage: {
								input: 100,
								output: 50,
								cacheRead: 10,
								cacheWrite: 20,
								totalTokens: 180,
							},
						},
					}),
				},
			},
		},
	};
}

async function createAgentCliEnv(fixturePath: string): Promise<NodeJS.ProcessEnv> {
	const dirs = await createIsolatedEnvDirs(fixturePath);
	return {
		...createBaseCliEnv(dirs),
		AMP_DATA_DIR: path.join(fixturePath, 'amp'),
		CLAUDE_CONFIG_DIR: path.join(fixturePath, 'claude'),
		CODEX_HOME: path.join(fixturePath, 'codex'),
		GROK_HOME: path.join(fixturePath, 'grok'),
		OPENCODE_DATA_DIR: path.join(fixturePath, 'opencode'),
		PI_AGENT_DIR: path.join(fixturePath, 'pi', 'sessions'),
	};
}

function runCcusage(args: string[], env: NodeJS.ProcessEnv): ReturnType<typeof spawnSync> {
	return spawnSync('bun', ['./src/index.ts', ...args], {
		cwd: fileURLToPath(new URL('../', import.meta.url)),
		encoding: 'utf8',
		env,
	});
}

function getStdout(result: ReturnType<typeof spawnSync>): string {
	return typeof result.stdout === 'string' ? result.stdout : result.stdout.toString('utf8');
}

describe('ccusage output snapshots', () => {
	it('matches daily JSON output', async () => {
		const tempDir = path.join(tmpdir(), 'ccusage-cli-output-fixtures');
		await mkdir(tempDir, { recursive: true });
		await using fixture = await createFixture(
			fileURLToPath(new URL('./fixtures/claude', import.meta.url)),
			{
				tempDir,
			},
		);

		const result = spawnSync('bun', ['./src/index.ts', 'daily', '--offline', '--json'], {
			cwd: fileURLToPath(new URL('../', import.meta.url)),
			encoding: 'utf8',
			env: await createCliEnv(fixture.path),
		});

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(result.stdout.replace(regex('\n$'), '')).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'daily-json.txt',
			),
		);
	});

	it('matches session JSON output', async () => {
		const tempDir = path.join(tmpdir(), 'ccusage-cli-output-fixtures');
		await mkdir(tempDir, { recursive: true });
		await using fixture = await createFixture(
			fileURLToPath(new URL('./fixtures/claude', import.meta.url)),
			{
				tempDir,
			},
		);

		const result = spawnSync('bun', ['./src/index.ts', 'session', '--offline', '--json'], {
			cwd: fileURLToPath(new URL('../', import.meta.url)),
			encoding: 'utf8',
			env: await createCliEnv(fixture.path),
		});

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(result.stdout.replace(regex('\n$'), '')).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'session-json.txt',
			),
		);
	});

	it('matches blocks JSON output', async () => {
		const tempDir = path.join(tmpdir(), 'ccusage-cli-output-fixtures');
		await mkdir(tempDir, { recursive: true });
		await using fixture = await createFixture(
			fileURLToPath(new URL('./fixtures/claude', import.meta.url)),
			{
				tempDir,
			},
		);

		const result = spawnSync('bun', ['./src/index.ts', 'blocks', '--offline', '--json'], {
			cwd: fileURLToPath(new URL('../', import.meta.url)),
			encoding: 'utf8',
			env: await createCliEnv(fixture.path),
		});

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(result.stdout.replace(regex('\n$'), '')).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'blocks-json.txt',
			),
		);
	});

	it('matches monthly JSON output', async () => {
		const tempDir = path.join(tmpdir(), 'ccusage-cli-output-fixtures');
		await mkdir(tempDir, { recursive: true });
		await using fixture = await createFixture(
			fileURLToPath(new URL('./fixtures/claude', import.meta.url)),
			{
				tempDir,
			},
		);

		const result = spawnSync('bun', ['./src/index.ts', 'monthly', '--offline', '--json'], {
			cwd: fileURLToPath(new URL('../', import.meta.url)),
			encoding: 'utf8',
			env: await createCliEnv(fixture.path),
		});

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(result.stdout.replace(regex('\n$'), '')).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'monthly-json.txt',
			),
		);
	});

	it('matches weekly JSON output', async () => {
		const tempDir = path.join(tmpdir(), 'ccusage-cli-output-fixtures');
		await mkdir(tempDir, { recursive: true });
		await using fixture = await createFixture(
			fileURLToPath(new URL('./fixtures/claude', import.meta.url)),
			{
				tempDir,
			},
		);

		const result = spawnSync('bun', ['./src/index.ts', 'weekly', '--offline', '--json'], {
			cwd: fileURLToPath(new URL('../', import.meta.url)),
			encoding: 'utf8',
			env: await createCliEnv(fixture.path),
		});

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(result.stdout.replace(regex('\n$'), '')).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'weekly-json.txt',
			),
		);
	});

	it('matches daily table output', async () => {
		const tempDir = path.join(tmpdir(), 'ccusage-cli-output-fixtures');
		await mkdir(tempDir, { recursive: true });
		await using fixture = await createFixture(
			fileURLToPath(new URL('./fixtures/claude', import.meta.url)),
			{
				tempDir,
			},
		);

		const result = spawnSync('bun', ['./src/index.ts', 'daily', '--offline'], {
			cwd: fileURLToPath(new URL('../', import.meta.url)),
			encoding: 'utf8',
			env: await createCliEnv(fixture.path),
		});

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(result.stdout.replace(regex('\n$'), '')).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'daily-table.txt',
			),
		);
	});

	it('matches session table output', async () => {
		const tempDir = path.join(tmpdir(), 'ccusage-cli-output-fixtures');
		await mkdir(tempDir, { recursive: true });
		await using fixture = await createFixture(
			fileURLToPath(new URL('./fixtures/claude', import.meta.url)),
			{
				tempDir,
			},
		);

		const result = spawnSync('bun', ['./src/index.ts', 'session', '--offline'], {
			cwd: fileURLToPath(new URL('../', import.meta.url)),
			encoding: 'utf8',
			env: await createCliEnv(fixture.path),
		});

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(result.stdout.replace(regex('\n$'), '')).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'session-table.txt',
			),
		);
	});

	it('matches blocks table output', async () => {
		const tempDir = path.join(tmpdir(), 'ccusage-cli-output-fixtures');
		await mkdir(tempDir, { recursive: true });
		await using fixture = await createFixture(
			fileURLToPath(new URL('./fixtures/claude', import.meta.url)),
			{
				tempDir,
			},
		);

		const result = spawnSync('bun', ['./src/index.ts', 'blocks', '--offline'], {
			cwd: fileURLToPath(new URL('../', import.meta.url)),
			encoding: 'utf8',
			env: await createCliEnv(fixture.path),
		});

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(result.stdout.replace(regex('\n$'), '')).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'blocks-table.txt',
			),
		);
	});
});

describe('ccusage all-agent CLI', () => {
	it.each([
		['claude', 'daily', 'daily'],
		['claude', 'session', 'sessions'],
		['codex', 'monthly', 'monthly'],
		['pi', 'daily', 'daily'],
		['amp', 'session', 'sessions'],
	])('keeps zero totals with no matching rows for %s %s', async (agent, command, key) => {
		await using fixture = await createFixture(createAgentFixtureTree());
		const result = runCcusage(
			[agent, command, '--since', '20990101', '--offline', '--json'],
			await createAgentCliEnv(fixture.path),
		);
		expect(result.status).toBe(0);
		expect(JSON.parse(getStdout(result))).toEqual({
			[key]: [],
			totals: {
				inputTokens: 0,
				outputTokens: 0,
				cacheCreationTokens: 0,
				cacheReadTokens: 0,
				totalTokens: 0,
				...(agent === 'codex' ? { reasoningOutputTokens: 0, costUSD: 0 } : { totalCost: 0 }),
			},
		});
	});

	it.each([
		{ command: 'claude weekly', expected: { week: '2025-12-28', totalTokens: 180 } },
		{ command: 'opencode weekly', expected: { week: '2025-12-29', totalTokens: 180 } },
		{ command: 'opencode weekly -w friday', expected: { week: '2025-12-26', totalTokens: 180 } },
		{
			command: 'weekly --start-of-week friday --timezone America/New_York',
			expected: { period: '2025-12-26', totalTokens: 870 },
		},
	])('keeps calendar dates west of UTC for $command', async ({ command, expected }) => {
		await using fixture = await createFixture(createAgentFixtureTree());
		const result = runCcusage([...command.split(' '), '--offline', '--json'], {
			...(await createAgentCliEnv(fixture.path)),
			TZ: 'America/Los_Angeles',
		});
		expect(result.status).toBe(0);
		expect(JSON.parse(getStdout(result))).toMatchObject({ weekly: [expected] });
	});

	it('loads all configured agents from the main ccusage command', async () => {
		await using fixture = await createFixture(createAgentFixtureTree());

		const result = runCcusage(
			['daily', '--offline', '--json', '--since', '20260102', '--until', '20260102'],
			await createAgentCliEnv(fixture.path),
		);

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');

		const stdout = getStdout(result).replace(regex('\n$', 'u'), '');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(stdout).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'all-agent-daily-json.txt',
			),
		);

		const output = JSON.parse(stdout) as DailyJsonOutput;
		expect(output.daily).toHaveLength(1);
		expect(output.daily[0]).toEqual(
			expect.objectContaining({
				agent: 'all',
				cacheCreationTokens: 80,
				cacheReadTokens: 50,
				inputTokens: 490,
				outputTokens: 250,
				period: '2026-01-02',
				totalTokens: 870,
			}),
		);
		expect(output.daily[0]?.metadata?.agents).toEqual(['amp', 'claude', 'codex', 'opencode', 'pi']);
	});

	it('passes agent namespace config to all-agent loaders', async () => {
		const fixtureTree = createAgentFixtureTree();
		await using fixture = await createFixture({
			...fixtureTree,
			claude: {
				...fixtureTree.claude,
				'ccusage.json': JSON.stringify({
					defaults: {
						json: true,
						offline: true,
					},
					codex: {
						commands: {
							daily: {
								since: '20260103',
								until: '20260103',
							},
						},
					},
				}),
			},
		});

		const result = runCcusage(['daily'], await createAgentCliEnv(fixture.path));

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		const output = JSON.parse(getStdout(result)) as DailyJsonOutput;
		expect(output.daily).toHaveLength(1);
		expect(output.daily[0]).toEqual(
			expect.objectContaining({
				agent: 'all',
				cacheCreationTokens: 80,
				cacheReadTokens: 40,
				inputTokens: 400,
				outputTokens: 200,
				period: '2026-01-02',
				totalTokens: 720,
			}),
		);
		expect(output.daily[0]?.metadata?.agents).toEqual(['amp', 'claude', 'opencode', 'pi']);
	});

	it('runs Codex default daily JSON through the main ccusage namespace instead of the deprecated standalone wrapper', async () => {
		await using fixture = await createFixture(createAgentFixtureTree());

		const result = runCcusage(
			['codex', '--offline', '--json', '--since', '20260102', '--until', '20260102'],
			await createAgentCliEnv(fixture.path),
		);

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		const stdout = getStdout(result).replace(regex('\n$', 'u'), '');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(stdout).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'codex-direct-daily-json.txt',
			),
		);

		const output = JSON.parse(stdout) as {
			daily: Array<{ inputTokens: number; outputTokens: number; totalTokens: number }>;
		};
		expect(output.daily).toEqual([
			expect.objectContaining({
				inputTokens: 90,
				outputTokens: 50,
				totalTokens: 150,
			}),
		]);
	});

	it('runs Claude daily JSON through the main ccusage namespace while preserving the Claude Code optimized loader output shape', async () => {
		await using fixture = await createFixture(createAgentFixtureTree());

		const result = runCcusage(
			['claude', '--offline', '--json', '--since', '20260102', '--until', '20260102'],
			await createAgentCliEnv(fixture.path),
		);

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		const stdout = getStdout(result).replace(regex('\n$', 'u'), '');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(stdout).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'claude-direct-daily-json.txt',
			),
		);
	});

	it('runs pi-agent daily JSON through the main ccusage namespace with its agent-specific path option still available', async () => {
		await using fixture = await createFixture(createAgentFixtureTree());

		const result = runCcusage(
			['pi', '--offline', '--json', '--since', '20260102', '--until', '20260102'],
			await createAgentCliEnv(fixture.path),
		);

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		const stdout = getStdout(result).replace(regex('\n$', 'u'), '');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(stdout).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'pi-direct-daily-json.txt',
			),
		);
	});

	it('passes offline mode through OpenCode namespaces without fetching pricing from the network', async () => {
		await using fixture = await createFixture(createAgentFixtureTree());

		const result = runCcusage(
			['opencode', '--offline', '--json'],
			await createAgentCliEnv(fixture.path),
		);

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(getStdout(result).replace(regex('\n$', 'u'), '')).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'opencode-direct-daily-json.txt',
			),
		);
	});

	it('loads agent namespace config for direct agent commands', async () => {
		const fixtureTree = createAgentFixtureTree();
		await using fixture = await createFixture({
			...fixtureTree,
			claude: {
				...fixtureTree.claude,
				'ccusage.json': JSON.stringify({
					codex: {
						defaults: {
							json: true,
							offline: true,
						},
						commands: {
							daily: {
								since: '20260102',
								until: '20260102',
							},
						},
					},
				}),
			},
		});

		const result = runCcusage(['codex', 'daily'], await createAgentCliEnv(fixture.path));

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		const output = JSON.parse(getStdout(result)) as {
			daily: Array<{ inputTokens: number; outputTokens: number; totalTokens: number }>;
		};
		expect(output.daily).toEqual([
			expect.objectContaining({
				inputTokens: 90,
				outputTokens: 50,
				totalTokens: 150,
			}),
		]);
	});

	it('includes cache tokens in Amp direct total tokens', async () => {
		await using fixture = await createFixture(createAgentFixtureTree());

		const result = runCcusage(
			['amp', '--offline', '--json'],
			await createAgentCliEnv(fixture.path),
		);

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');

		const stdout = getStdout(result).replace(regex('\n$', 'u'), '');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(stdout).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'amp-direct-daily-json.txt',
			),
		);

		const output = JSON.parse(stdout) as {
			daily: Array<{ totalTokens: number }>;
			totals: { totalTokens: number };
		};
		expect(output.daily[0]?.totalTokens).toBe(180);
		expect(output.totals.totalTokens).toBe(180);
	});

	it('keeps full Amp direct tables when all columns fit', async () => {
		await using fixture = await createFixture(createAgentFixtureTree());

		const result = runCcusage(['amp', '--offline'], {
			...(await createAgentCliEnv(fixture.path)),
			COLUMNS: '150',
		});

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		const output = getStdout(result).replace(regex('\n$', 'u'), '');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(output).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'amp-direct-full-table.txt',
			),
		);
		expect(output).not.toContain('Running in Compact Mode');
		expect(output).toContain('Cache Create');
		expect(output).toContain('Cache Read');
		expect(output).toContain('Total Tokens');
	});

	it('uses compact Amp direct tables when full columns do not fit', async () => {
		await using fixture = await createFixture(createAgentFixtureTree());

		const result = runCcusage(['amp', '--offline'], {
			...(await createAgentCliEnv(fixture.path)),
			COLUMNS: '100',
		});

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		const output = getStdout(result).replace(regex('\n$', 'u'), '');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(output).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'amp-direct-compact-table.txt',
			),
		);
		expect(output).toContain('Running in Compact Mode');
		expect(output).toContain('Credits');
		expect(output).not.toContain('Cache Create');
		expect(output).not.toContain('Total Tokens');
	});

	it('renders same-day all-agent table rows as one grouped period', async () => {
		await using fixture = await createFixture(createAgentFixtureTree());

		const result = runCcusage(
			['daily', '--offline', '--since', '20260102', '--until', '20260102'],
			{
				...(await createAgentCliEnv(fixture.path)),
				COLUMNS: '120',
			},
		);

		expect(result.status).toBe(0);
		expect(result.stderr).toBe('');
		const output = getStdout(result).replace(regex('\n$', 'u'), '');
		await mkdir(fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)), {
			recursive: true,
		});
		await expect(output).toMatchFileSnapshot(
			path.join(
				fileURLToPath(new URL('./snapshots/cli-output/', import.meta.url)),
				'all-agent-daily-table.txt',
			),
		);
		expect(output).toContain('Coding (Agent) CLI Usage Report - Daily');
		expect(output).toContain('Detected: Amp, Claude, Codex, OpenCode, pi-agent');
		expect(output.match(regex('2026-01-02', 'gu'))).toHaveLength(1);
		expect(output).toContain('Amp');
		expect(output).toContain('Codex');
		expect(output).toContain('OpenCode');
		expect(output).toContain('pi-agent');
		expect(output).toContain('$');
	});

	it('keeps agent selection on subcommands instead of --agent filters', async () => {
		await using fixture = await createFixture({});
		const result = runCcusage(['daily', '--agent', 'codex'], await createAgentCliEnv(fixture.path));

		expect(result.status).not.toBe(0);
		expect(result.stderr).toContain('Agent filters like --agent are not supported.');
		expect(result.stderr).toContain('ccusage codex daily');
	});

	it('rejects unsupported agent report combinations in ccusage', async () => {
		await using fixture = await createFixture({});
		const result = runCcusage(['codex', 'blocks'], await createAgentCliEnv(fixture.path));

		expect(result.status).not.toBe(0);
		expect(result.stderr).toContain('The "blocks" report is only available for Claude Code usage.');
	});
});
