# TypeScript ccusage baseline performance report

> These measurements predate the JSONL and worker changes. See the
> [current benchmark instructions](../README.md#benchmarking) to compare builds.

Date: 2026-12-21 (local research worktree at `422840b10`)

## Environment and fixtures

- Host: macOS arm64 (Darwin 27.2.0), 18 logical CPUs, 128 GiB RAM.
- Bun: `1.5.0 (9749a871a)`; Rust reference: `ccusage 20.1.4` at
  `/nix/store/q5l6pz1m3sqq7gjxgky667i1krgny57l-ccusage-20.1.4/bin/ccusage` (7.39 MB).
- Clean environment for every run: `HOME=/tmp/ccusage-empty-home2`, `TZ=UTC`,
  `NO_COLOR=1`, `COLUMNS=200`, `LOG_LEVEL=0`, fixture path variable only
  (`CLAUDE_CONFIG_DIR` for Claude, `CODEX_HOME` for Codex). CWD is the empty HOME.
  The Rust binary is always invoked by its real Nix store path, never the
  `/etc/profiles-per-user` wrapper.
- Fixtures: `/tmp/ccusage-fixtures/small` (4 files, 4.0 MiB Claude JSONL) and
  `/tmp/ccusage-fixtures/many-smoke` (5000 files, 83 MiB Claude JSONL).
- Baseline TS output does not yet match Rust JSON (adapter parity ports are in
  progress), so timings include the baseline TS behavior only. The build flags
  below preserve the baseline TS output byte-for-byte on the checked commands.

## 1. Bun 1.5 build options

All builds were run from `ts/` with `bun build src/index.ts`. Sizes are exact
bytes from `stat`; build timings are `/usr/bin/time -l` on this host.

| Build | Flags (beyond `src/index.ts`) | Size | Build wall / user+sys / max RSS |
| --- | --- | ---: | --- |
| Rust ref | n/a | 7,391,952 B (7.05 MiB) | n/a |
| plain compile | `--compile` | 140,371,794 B (133.87 MiB) | 0.05 s / 0.12 s / 57 MB |
| AOT baseline | `--compile --aot` | 65,655,010 B (62.61 MiB) | 0.38 s / 2.98 s / 439 MB |
| AOT + minify | `--compile --aot --minify` | 65,522,914 B (62.49 MiB) | 0.35 s / 3.05 s / 439 MB |
| AOT + minify + trim | `--compile --aot --minify --trim` | 62,451,682 B (59.56 MiB) | 0.37 s / 3.06 s / 442 MB |
| AOT + no-fn-source | `--compile --aot --no-compile-function-source` | 64,565,218 B (61.57 MiB) | 0.31 s / 2.90 s / 428 MB |
| AOT + define test strip | `--compile --aot --define import.meta.vitest=undefined` | 64,730,338 B (61.73 MiB) | 0.30 s / 2.78 s / 432 MB |
| trim + no-fn + minify | `--compile --aot --minify --trim --no-compile-function-source` | 61,510,498 B (58.66 MiB) | not timed separately |
| **release (`scripts/compile.ts`)** | `--aot --minify --trim --no-compile-function-source --define import.meta.vitest=undefined` + no autoload | **60,800,482 B (57.98 MiB)** | **0.30 s / 2.77 s / 418 MB** |
| AOT + trim-locales=en | `--aot --minify --trim --trim-locales=en` | 62,451,682 B (same as trim) | 0.31 s / 3.08 s / 442 MB |
| AOT + minify-restructure | `--aot --minify --minify-restructure` | 65,522,914 B (no size change vs minify) | 0.31 s / 3.02 s / 433 MB |
| AOT + obfuscate | `--aot --obfuscate` | 64,433,122 B (61.45 MiB; writes `.map`) | 0.34 s / 2.91 s / 429 MB |
| AOT + harden | `--aot --aot-harden=proof-checks,bounds-checks` | 68,841,826 B (65.65 MiB) | 0.39 s / 4.00 s / 473 MB |
| AOT + allow disk code | `--aot --aot-allow-code-from-disk` | 66,315,490 B (63.24 MiB) | 0.33 s / 3.20 s / 445 MB |
| AOT without Bun runtime | `--aot --no-compile-runtime` | 7,882,389 B (7.52 MiB) | 0.30 s / 2.94 s / 414 MB |
| bytecode (default) | `--compile --bytecode` | build fails: CJS does not support top-level await | n/a |
| bytecode + ESM | `--compile --bytecode --format esm` | 143,525,586 B (136.88 MiB) | not timed |
| AOT + no autoload | all four `--no-compile-autoload-*` | 65,655,010 B (identical to AOT) | 0.30 s / 2.92 s / 441 MB |

Notes:

- `--aot` reduces the executable by 2.14x vs plain `--compile` (65.7 MB vs
  140.4 MB) and roughly halves startup; plain compile includes the full Bun
  runtime payload. `--minify` changes size by only ~132 KB.
- `--trim` removes ~3.0-3.2 MB (mostly unused Bun/Node APIs and data). After
  stripping in-source tests with `--define`, the remaining trim blocker listed
  by Bun is the logger re-export at `src/logger.ts:26:14`; before `--define`,
  test-only code at `src/config-loader-tokens.ts:520:7` and
  `src/internal/pricing.ts:425:24` blocked trim. `--trim-locales=en` did not
  shrink further on this build.
- `--no-compile-function-source` saves ~1.09 MB; `--define
  import.meta.vitest=undefined` saves ~0.92 MB in AOT and removes test-only
  code from the bundle. `--define` is accepted by Bun 1.5 even though it is
  not shown in `bun build --help`. Neither changes command output.
- `--compile-jit-policy` accepts numbers `>= 1` (default `1`; `0` and
  non-numbers fail). Size is unchanged; higher thresholds (2/10/100) gave no
  repeatable gain for this short-lived CLI and `100` was slightly slower on
  startup, so the release build keeps the default.
- `--minify-restructure` changes `fn.toString()` without size benefit;
  `--aot-harden` costs ~3.2 MB and was slower on many-smoke; `--obfuscate`
  writes a map and is not used. `--aot-allow-code-from-disk` adds ~0.66 MB for
  dynamic disk code and is unnecessary for the release binary.
- `--no-compile-runtime` produces a 7.9 MB AOT program that runs with
  `bun --aot-program-file <file>`; this matches Rust's binary size but requires
  Bun 1.5 on the target machine, so it is not a standalone executable.
- `--aot --explain` (bare) writes the report to stderr (12,350 bytes for the
  baseline build); it is captured verbatim in [aot-explain.txt](./aot-explain.txt).
  `--explain=json` produced ~3.7 MB, `--explain=trim` ~550 KB and
  `--explain=allocations` ~749 KB. The baseline report has 41 loop warnings;
  only 50.7% of property accesses in project code (2062/4060) and 34% in
  packages (378/1111) run at full speed. Top warnings are exposed-object or
  changed-shape reads in `src/adapter/claude/data-loader.ts:2817/2820`,
  `src/adapter/index.ts:93/105`, `src/internal/pricing.ts:287`,
  `src/debug.ts:281`, `src/adapter/claude/data-loader.ts:2653/2661` and
  `src/commands/agent.ts:198/204`; a few come from in-source test code
  (`src/adapter/shared.ts:590`, `src/debug.ts:313`).
- Workers / `new Worker`: a compiled probe confirmed `import.meta.url` is
  `file:///$bunfs/root/<entry>`. In ccusage, `getFileWorkerThreadCount`
  requires `moduleUrl.includes('/dist/')`, so AOT/compile binaries never
  start workers (the `$bunfs` path has no `/dist/`). The `new Worker(moduleUrl,
  ...)` site emits `TS100082` at AOT build time because the module URL is a
  runtime value. A static `new Worker(new URL('./worker.ts', import.meta.url))`
  does work under AOT in a small probe, but the current ccusage worker URL is
  the main module and would re-run the full CLI bundle per worker; see worker
  measurements below.

## 2. Startup and end-to-end timings

Measured with [`ts/scripts/bench.ts`](../scripts/bench.ts): interleaved
binaries, rotating order every round, per-child wall via `perf_counter` and
user+sys/max RSS via Python `os.wait4`. Each line is wall mean / median /
minimum; CPU is mean user+sys; RSS is mean max RSS.

### `--version` startup (small fixture, warmup 5, 20 runs)

| Binary | wall mean (ms) | wall median (ms) | CPU mean (ms) | max RSS (MiB) |
| --- | ---: | ---: | ---: | ---: |
| rust | 4.76 | 4.83 | 2.57 | 2.9 |
| plain compile | 24.42 | 24.13 | 22.03 | 24.0 |
| AOT baseline | 12.41 | 12.59 | 9.67 | 21.2 |
| AOT + minify + trim | 12.79 | 13.01 | 9.93 | 21.1 |
| release (`compile.ts`) | 13.37 | 13.50 | 9.77 | 20.8 |

A 25-run screen of individual flags gave: AOT 12.60, AOT+minify 12.43,
AOT+trim 13.12, AOT+define 13.45, AOT+no-fn 12.90, trim+no-fn+minify 13.24,
release 13.77 ms wall mean. Rebuilding plain AOT twice with identical flags
gave 13.48 vs 14.15 ms (release 14.67), so ~0.5-1 ms differences among AOT
flag combinations are within build/layout/run noise. The clear facts are:
plain `--compile` is ~2x slower to start than AOT, and the release AOT binary
is ~1 ms within baseline AOT while saving ~4.9 MB.

### `claude daily --offline --json` (warmup 3, 12 runs)

| Fixture | Binary | wall mean (ms) | wall median (ms) | wall min (ms) | CPU mean (ms) | max RSS (MiB) |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| small | rust | 7.74 | 7.48 | 6.73 | 6.28 | 6.9 |
| small | plain compile | 35.66 | 34.51 | 31.99 | 38.53 | 38.7 |
| small | AOT baseline | 16.82 | 16.93 | 15.49 | 14.25 | 30.2 |
| small | AOT + trim | 17.31 | 17.27 | 14.82 | 14.43 | 30.1 |
| small | release | 18.23 | 18.25 | 16.61 | 14.63 | 29.8 |
| many-smoke | rust | 64.47 | 62.98 | 57.89 | 277.57 | 21.5 |
| many-smoke | plain compile | 102.78 | 102.16 | 99.07 | 435.22 | 89.9 |
| many-smoke | AOT baseline | 79.91 | 78.79 | 76.42 | 383.11 | 79.0 |
| many-smoke | AOT + trim | 80.31 | 80.17 | 76.66 | 377.65 | 78.8 |
| many-smoke | release | 81.52 | 80.68 | 77.58 | 397.93 | 78.5 |

On small, startup dominates: release `--version` is 13.4 ms of an 18.2 ms
daily run (~74%). On many-smoke, file I/O/parsing dominates. Rust's CPU
exceeds wall time because it parses files in parallel; TS uses more CPU and
RSS and is ~1.24x slower wall than Rust on many-smoke and ~2.2-2.4x slower on
small. `--version` and daily timings here are from two different bench runs;
absolute numbers drift with host load, so compare ratios in one run.

## 3. CPU profiles and hotspots

Profiles used `bun --cpu-prof --cpu-prof-md src/index.ts ...` on the baseline
source (source run includes Bun transpile startup; compiled AOT profiling was
not available through the compiled CLI).

### many-smoke daily (`--cpu-prof-interval=100`, 852 samples, 273.2 ms, 262 functions)

| Self% | Function | Location |
| ---: | --- | --- |
| 57.8% (157.7 ms) | `async readBufferedBytesFile` | `src/internal/fs.ts:74` |
| 5.0% | `bytes` | native |
| 4.5% | `indexOf` | native |
| 3.4% | `anonymous` | native |
| 2.9% | `compareStrings` | `src/internal/sort.ts:4` |
| 1.7% / 1.6% / 0.4% | `file` / `readdir` / `injectFakeEmitter` | native / `node:worker_threads` |
| 1.5% | `extractStringMarker` | `src/adapter/claude/data-loader.ts:495` |
| 1.4% | `node:os` | `node:os:2` |
| 0.7% self, 2.1% total | `parseUsageDataLineFast` | `data-loader.ts:652` |
| 0.6% + 0.7% | `extractProjectFromPath` | `data-loader.ts:350/351` |
| 0.5% | date formatter callback | `src/date-utils.ts:71` |

The per-file read path is the dominant cost on many small files (the profile
attributes 62.8% total including file reads); JSONL marker extraction and
sorting follow. `worker_threads` is still imported eagerly even though the
worker count is zero.

### small daily / session

- small daily with default 1 ms sampling was only 8 samples / 24.8 ms, too
  coarse to rank; it showed native/Map samples under `picklist` (~23.5%) and
  `createInitialSubCommands` (~6.4%).
- small session with 100 us sampling (97 samples, 47.1 ms): native
  `anonymous` 35.3%, `toString` 17.9%, `getFullYear` 7.8% (Intl/date path),
  valibot module initialization ~6.0%, `node:worker_threads`
  `injectFakeEmitter` 4.8%, `node:os` bound 2.0%, `getFileWorkerThreadCount`
  + `collectWithUsageWorkers` ~1.3%.

### In-source test code bloat

Counting `if (import.meta.vitest ...)` blocks in `ts/src`: **10,406 lines /
299,681 bytes**, i.e. **40.3% of source lines and 39.5% of source bytes**
(25,797 lines / 759,183 bytes total). Largest blocks: `data-loader.ts`
(3998 lines, 114 KB), `session-blocks.ts` (759), `terminal/table.ts` (743),
`config-loader-tokens.ts` (719), `internal/pricing.ts` (370). They stay in the
bundle because `import.meta.vitest` is a runtime property check; they add
~0.9 MB to AOT and are why Bun's trim analysis sees test-only `vi`/dynamic
code. `--define import.meta.vitest=undefined` or moving tests out of
`src/` removes them from production builds.

### Startup / module-init / Intl / output / workers

- **Eager command and adapter graph**: `src/commands/index.ts` imports every
  command (`agent`, `all`, `blocks`, `codex`, `daily`, `monthly`, `session`,
  `statusline`, `weekly`) and `src/adapter/index.ts` imports all adapters
  (`amp`, `claude`, `codex`, `opencode`, `pi`). `claude daily` loads all of
  them plus the 53 KB `terminal/table.ts` (with its own in-source tests) even
  for JSON output. Gunshi's `createInitialSubCommands` and valibot schema
  construction appear in the short profiles. Generated pricing JSON is 161 KB
  total (`codex` 91 KB, `amp` 35 KB, `claude` 18 KB, `grok` 18 KB) and is
  imported at module init by pricing macros; offline pricing then builds a
  `Map` from all entries. This is small compared with file I/O on many-smoke
  but material for the ~12-18 ms small startup.
- **Intl/date**: UTC paths already avoid `Intl.DateTimeFormat` for grouping
  and use `YYYY-MM-DD` slices; `getFullYear`/date formatter callbacks remain
  visible on session/small profiles. Table code lazily builds
  `Intl.NumberFormat` and uses `Intl.Segmenter` only in the fallback text-width
  path (Bun's `Bun.stringWidth` is used when present). Keep UTC fast paths and
  avoid loading table code for JSON.
- **JSON/table output**: JSON is pretty-printed with `JSON.stringify(..., null, 2)`
  and written with backpressure-aware `writeStdoutLine`; output was <1% of the
  many-smoke profile (`stringify` 0.1%, stream writes minor). Table formatting
  is not on the JSON path but its module/import cost is paid eagerly.
- **Worker gating/startup**: compiled binaries disable workers because
  `moduleUrl` is under `$bunfs/root` (no `/dist/`). A JS bundle in
  `dist/main.bun.js` enables the worker path; on many-smoke (5 runs after 2
  warmups): `CCUSAGE_JSONL_WORKER_THREADS=0` = 117.5 ms wall, 482.8 ms CPU,
  90.7 MiB RSS; default workers = 587.3 ms wall, 6423.2 ms CPU, 571.6 MiB RSS;
  `CCUSAGE_JSONL_WORKER_THREADS=4` = 352.5 ms, 3193.3 ms CPU, 361.9 MiB.
  The current worker path is ~5x slower and ~6.3x RSS because each worker
  re-loads the full bundle. Keep AOT binaries on the single-thread fallback
  unless a dedicated lightweight worker entry is built and measured.

## 4. Prioritized recommendations (preserve Rust JSON parity)

1. **Keep the release build AOT + trim + test-strip flags** as in
   `ts/scripts/compile.ts`: 60.8 MB, ~2x faster startup than plain compile,
   same baseline TS output. If minimizing startup matters more than 4.9 MB,
   `--aot --minify` (65.5 MB) is the fallback; flag-level startup deltas are
   near build-layout noise (~0.5-1 ms). Rebuild/measure after parity ports.
2. **Remove in-source test code from production builds** via `--define
   import.meta.vitest=undefined` (already in `compile.ts`) or move tests out of
   `src/`. It removes 40% of source lines from the bundle, shrinks AOT by
   ~0.9 MB, and removes false trim/eval blockers and explain noise.
3. **Optimize file ingestion first** (largest many-smoke cost): reduce per-file
   `readBufferedBytesFile`/`Bun.file().bytes()` overhead and avoid redundant
   file reads/stats; consider fewer I/O crossings or reading+parsing in one
   pass. Then optimize the JSONL marker scan/`indexOf`/`extractStringMarker`
   and sort path. Validate duplicate-entry, project, and date-group semantics
   against Rust JSON after each change.
4. **Cut startup module initialization**: lazy-load command modules and
   adapters per selected command, defer generated pricing JSON/Map and schema
   construction until cost calculation needs it, avoid importing
   `node:worker_threads`/`node:os` unless workers are actually enabled
   (currently `injectFakeEmitter` shows up even at worker count 0), and avoid
   eagerly importing table rendering for JSON output.
5. **Apply `--aot --explain` loop fixes after parity**: expose stable object
   shapes and avoid adding/spreading properties in hot loops (`data-loader`
   aggregation/dedupe at 2817/2820/2653/2661, `adapter/index.ts` 93/105,
   `internal/pricing.ts` 287, `commands/agent.ts` 198/204). These preserve
   output and directly improve AOT-generated code.
6. **Keep UTC/Intl fast paths and lazy table formatting**: retain manual
   UTC date keys, reuse cached formatters, and avoid constructing
   `Intl.NumberFormat`/`DateTimeFormat`/table helpers on JSON or UTC paths.
7. **Do not enable the existing worker path in standalone binaries.** It
   currently re-executes the whole bundle per worker (5x slower on many-smoke).
   If multi-file parallelism is needed, build a small dedicated worker entry
   with a static worker URL and measure AOT worker startup/RSS before gating
   it on; Rust already gets parallelism from ~4x CPU/wall on many-smoke.
8. **Binary size**: ~60 MB is dominated by the Bun runtime (~62 MB base); the
   app adds ~3-4 MB. `--no-compile-runtime` (7.9 MB + `bun --aot-program-file`)
   is the only option close to Rust's 7.4 MB, with the tradeoff that Bun 1.5
   must be present on the target.
