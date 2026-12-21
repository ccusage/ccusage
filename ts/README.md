# TypeScript ccusage rewrite (Bun 1.5 AOT)

This directory is a standalone TypeScript implementation of ccusage. It is
kept out of the root pnpm workspace so the Rust CLI, npm launcher, and their
checks remain unchanged while the rewrite is evaluated.

## Supported sources

- Claude Code (`claude daily|weekly|monthly|session|blocks|statusline`, plus all-agent reports)
- Codex (`codex daily|monthly|session`)
- OpenCode (`opencode daily|weekly|monthly|session`)
- Grok (`grok daily|weekly|monthly|session`)
- Amp (`amp daily|monthly|session`)
- pi-agent (`pi daily|monthly|session`)

The JSON shapes and token accounting for Claude, Codex, OpenCode, Grok, and
all-agent reports are aligned with the Rust 20.1.4 implementation on the
generated benchmark fixtures. Minor floating-point cost differences can remain
because both implementations accumulate prices in a different order.

## Build

```sh
cd ts
bun install --frozen-lockfile
bun run compile
# -> ts/dist/ccusage (Bun 1.5 standalone AOT executable)
```

`bun run compile` runs `scripts/compile.ts`, which uses `bun build --compile
--aot --minify --trim --no-compile-function-source --define
'import.meta.vitest=undefined'` and disables runtime dotenv/bunfig/tsconfig/package
autoloading.

Static worker entrypoints (`src/adapter/*/worker.ts`) are required for Bun AOT
worker threads; the AOT executable path does not contain `/dist/`, so worker
gating no longer depends on that path.

## Benchmarking

```sh
cd ts
CCUSAGE_BENCH_RUST_BIN=/path/to/rust/ccusage \
CCUSAGE_BENCH_FIXTURE_ROOT=/path/to/fixtures \
bun scripts/bench.ts --warmup 3 --runs 7 --bin ts=dist/ccusage \
  --fixture large-claude --command 'claude daily --offline --json'
```

Generate fixtures with the repository's `apps/ccusage/scripts/generate-large-fixture.ts`
inside the repository root. Always point `HOME` and source environment
variables at local fixtures; never benchmark against iCloud-backed Claude
directories.

See [`perf/BASELINE_REPORT.md`](./perf/BASELINE_REPORT.md) for the Bun AOT flag
study, CPU profiles, and baseline measurements.

## Checks

```sh
bun run typecheck
```

The root repository's treefmt, oxlint, and comment checker exclude `ts/` since
this package carries its own dependency set, tsconfig, and legacy formatting.
