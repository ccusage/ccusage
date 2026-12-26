import { precompile } from '@ark/aot/unplugin';
import { voidSvelte } from '@void/svelte/plugin';
import { voidPlugin } from 'void';
import { defineConfig } from 'vitest/config';

export default defineConfig({
	build: { assetsInlineLimit: 0, minify: true },
	define: { 'import.meta.vitest': 'undefined' },
	plugins: [
		voidPlugin(),
		voidSvelte({ svelte: { compilerOptions: { experimental: { async: true } } } }),
		precompile.vite({ prune: false }).map((plugin) => ({
			...plugin,
			applyToEnvironment: (environment) => environment.config.consumer === 'server',
		})),
	],
	test: {
		globals: true,
		include: [],
		includeSource: ['{src,crons}/**/*.ts'],
		env: { TZ: 'UTC' },
	},
});
