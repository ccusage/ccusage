# TypeScript ccusage rewrite (Bun 1.5 AOT)

This directory is a standalone TypeScript implementation of ccusage. It is
kept out of the root pnpm workspace so the Rust CLI, npm launcher, and their
checks remain unchanged while the rewrite is evaluated.

## Supported sources

- Claude Code (`claude daily|weekly|monthly|session|blocks|statusline`, plus all-agent reports)
- Codex (`codex daily|weekly|monthly|session`)
- OpenCode (`opencode daily|weekly|monthly|session`)
- Grok (`grok daily|weekly|monthly|session`)
- Amp (`amp daily|weekly|monthly|session`)
- pi-agent (`pi daily|weekly|monthly|session`)

The benchmark suite checks Claude, Codex, OpenCode, Grok and combined reports
against Rust 20.1.4. Separate tests cover Amp ledgers and message usage, plus
Pi journal copies and project-scoped sessions. The order of floating-point
additions can produce small differences in costs.

Pi accepts store roots via `--pi-path` or `PI_AGENT_DIR`. If roots overlap
or one is a symlink to another, the first matching root owns each journal.
Rust 20.1.4 can count the same path twice under different projects. Named
`pi.stores` are unsupported.

Pi skips copies under `subagent-artifacts` and keeps independent child
sessions. For a fork, the parent must be a discovered journal, identified
by path or by a unique session ID. Pi excludes the matching prefix of
inherited calls up to the fork time. Missing parents, cycles or broken
entry links leave the calls in the report, so a partial export of a store
can still include copied usage.

## Build

Build with Bun 1.5 from a checkout that includes `rust/crates/`. The build
embeds the shared pricing snapshots and speed multipliers. The resulting
executable runs independently of the checkout and the Rust toolchain.
Use Node 24 for Vitest and the synthetic fixture generator. The Codex adapter
uses `Bun.TOML` to read the active profile in `config.toml`.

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
available in the compiled executable. The Claude, Codex, Grok and Pi readers
select complete records for `Bun.JSONL.parseChunk()` and fall back to individual
records when a malformed line interrupts a batch.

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

For the fixture sizes used by the Rust performance job, run
`just generate-benchmark-fixtures "$bench/full"` from the repository root.
Use a fresh directory on a local disk with space for about 17 GiB of data.
Then run the suite from `ts/` with the same Rust binary and temporary home.

```sh
CCUSAGE_BENCH_FIXTURE_ROOT="$bench/full" bun scripts/bench.ts --suite \
  --bin ts=dist/ccusage --warmup 2 --runs 7 --samples --out "$bench/full.json"
```

See [the original baseline](./perf/BASELINE_REPORT.md) for the AOT flag study
and CPU profiles.
