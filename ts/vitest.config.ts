import { defineConfig } from 'vitest/config';

export default defineConfig({
	resolve: { tsconfigPaths: true },
	test: {
		include: ['test/cli-output.test.ts'],
		includeSource: ['src/**/*.ts'],
		exclude: ['src/adapter/codex/loader.ts', 'src/adapter/grok/parser.ts'],
		globals: true,
		unstubEnvs: true,
		unstubGlobals: true,
		maxWorkers: 3,
	},
});
