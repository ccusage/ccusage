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

Use Bun 1.5 to run the TypeScript CLI and build the standalone binary. The
Codex adapter uses `Bun.TOML` to read the active profile in `config.toml`.
Use Node 24 for Vitest and the synthetic fixture generator.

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

Static worker entrypoints (`src/adapter/*/worker.ts`) keep parallel parsing
available in the compiled executable.

## Checks

Run these commands from `ts/`. The test runner sets up an isolated home for
the Bun tests and the Node-based Vitest suite.

```sh
bun run typecheck
bun run test
```

The root repository's treefmt, oxlint, and comment checker exclude `ts/` since
this package carries its own dependency set, tsconfig, and legacy formatting.

## Benchmarking

Start in `ts/`. Use a local, non-synchronised volume for the generated fixtures.
The example below creates a compact version of the 14-workload suite. The
generator also accepts the larger sizes used by the Rust performance job.

```sh
bench=$(mktemp -d)
fixtures="$bench/fixtures"
generator=../apps/ccusage/scripts/generate-large-fixture.ts
node "$generator" --output-dir "$fixtures/large-claude" --size-mib 512 \
  --codex-output-dir "$fixtures/large-codex" --codex-size-mib 256 \
  --grok-output-dir "$fixtures/large-grok" --grok-size-mib 16 \
  --opencode-output-dir "$fixtures/opencode" --opencode-size-mib 128
node "$generator" --output-dir "$fixtures/many-files" --size-mib 64 \
  --claude-shape many-small-files
node "$generator" --output-dir "$fixtures/proxy" --size-mib 128 \
  --claude-shape requestless-proxy
node "$generator" --output-dir "$fixtures/small" --size-mib 4

export CCUSAGE_BENCH_RUST_BIN=/path/to/unwrapped/rust/ccusage
export CCUSAGE_BENCH_FIXTURE_ROOT="$fixtures"
export CCUSAGE_BENCH_HOME="$bench"
bun scripts/bench.ts --suite --bin ts=dist/ccusage \
  --warmup 3 --runs 15 --samples --out "$bench/results.json"
```

Use the actual executables. Shell wrappers can override the fixture paths and
read iCloud data. The harness rejects scripts, runs each CLI with a temporary
home, UTC, telemetry disabled and only the selected source directories, and
rotates the order of the binaries. It accepts `large` as an alternative name
for `large-claude`. Python 3 and `wait4` are required on macOS or Linux to
record elapsed time, CPU time and peak resident memory for each process.

Before timing each workload, the suite compares the `ts` candidate's offline
JSON with Rust, including row order. Only cost fields allow floating-point
rounding differences (absolute tolerance `1e-10` or relative `1e-12`). Add
`--bin before=/absolute/path/to/previous` to time a previous executable too.
Use `--verify` to select a different candidate or check a custom workload.

```sh
bun scripts/bench.ts --fixture large-claude --verify ts \
  --command 'claude daily --offline --json'
```

See [the original baseline](./perf/BASELINE_REPORT.md) for the AOT flag study
and CPU profiles.
