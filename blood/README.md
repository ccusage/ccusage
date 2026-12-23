# Offline reports in Blood

This experiment measures end-to-end ccusage reports produced by a native Blood executable.
The published CLI, Cargo workspace, npm launcher and root flake are unchanged.
Use synthetic histories with the experiment. The Rust CLI remains the reference for billing.

## Build on Apple silicon

Use the repository's Rust toolchain, Node 24 with TypeScript and SQLite support, Python 3.9 or later,
and the macOS command line developer tools. Run these commands from the repository root.
The [Blood 0.0.19 addition to nixpkgs](https://github.com/NixOS/nixpkgs/pull/606197)
[was reverted](https://github.com/NixOS/nixpkgs/pull/606380).
This pins the [separate flake](https://github.com/polyvariant/blood-nix/tree/2a03691a9dabfdaacde49936a4664600a4cd279c)
used for this experiment.

```sh
cargo build --manifest-path rust/Cargo.toml --locked --release --bin ccusage
nix shell github:polyvariant/blood-nix/2a03691a9dabfdaacde49936a4664600a4cd279c#blood
```

In that shell, use a local temporary directory with enough free space.
The compact inputs, including OpenCode forks, take a few GiB.
Allow another 20 GiB for the full run. Keep the inputs on the same volume for all three builds.

```sh
export BLOOD_CC=/usr/bin/clang
work=$(mktemp -d /private/tmp/ccusage-blood.XXXXXXXX)
cd blood
blood --version
blood check
blood lint
blood test --release
blood build --release --opt 3 --lto full -o ccusage
uv run --no-project python experiments.py standard "$work/standard"
uv run --no-project python experiments.py effects
```

## Reproduce the comparison

Run from this directory in the same shell. Each generator expects fresh output directories.
The harness passes only the corresponding fixture roots to the CLIs, sets an isolated home and
working directory, disables telemetry, uses UTC and runs every command with `--offline --json`.
No account, network access or existing history is required to run the binaries.

```sh
uv run --no-project python fixtures.py --data "$work" --suite compact
CLAUDE_CONFIG_DIR="$work/compact/small" ./ccusage claude daily --offline --json
compare_reports() {
  uv run --no-project python bench.py --data "$work" \
    --rust ../rust/target/release/ccusage --blood ./ccusage --standard "$work/standard" "$@"
}
compare_reports --suite compact --rounds 18 --out "$work/compact.json"
uv run --no-project python fixtures.py --data "$work" --suite full
compare_reports --suite full --rounds 12 --out "$work/full.json"
compare_reports --suite forks --rounds 6 --out "$work/forks.json"
```

Use `--only combined` for the main comparison or `--rounds 0` for just the equivalence checks.
The primary workload is a single `daily` command over Claude, Codex, Grok and OpenCode.
The compact set adds separate Amp and Pi workloads. The fork suite varies the number of children,
the boundary type and the presence of a sequence index. The large inputs use the repository's
[fixture generator](../apps/ccusage/scripts/generate-large-fixture.ts) and its CI size profiles.

Before timing a suite, the runner compares every JSON document with Rust, including array order,
model breakdowns and token counts. Only cost fields have floating-point tolerances
(`rel_tol=1e-12`, `abs_tol=1e-10`). It rejects an empty reference report or a failed command.
Every trial launches a fresh process and includes parsing, aggregation and writing JSON to
the null device. Three warm-ups per binary precede the timed runs. Process order cycles through
all six permutations. The output contains binary hashes, token totals, raw samples and medians
for elapsed time, user plus system CPU time and peak resident memory. Use the same binaries on
each machine. Compare each workload independently. The OS file cache stays warm.

## What the experiment covers

- Daily, weekly, monthly and session JSON for six sources, plus Claude usage blocks.
  See `./ccusage --help` for flags and source environment variables. Directories must be explicit.
- The input reader in [scanner.blood](scanner.blood) and [fields.blood](fields.blood) consumes
  borrowed byte slices. It validates skipped values, decodes escapes and reads integers directly.
  It uses Blood's UTF-8, numeric and SIMD primitives, JSON error and token types, and JSON output writer.
  The control build removes the custom parser and uses `std.json.Pull`, `std.json.Cursor` and
  `std.json.key_eq` in a temporary copy. Both builds share the file filters, adapters and report code.
- The CLI streams JSONL and compressed Codex rollouts. It reconciles repeated responses and copied
  history before aggregating. Claude date pruning assumes append-ordered transcripts. It checks
  the tail of old files and retains related session paths together. OpenCode uses a read-only
  SQLite connection, a single snapshot and batched decoding of assistant messages.
- The scope is UTC and offline JSON. [pricing.blood](pricing.blood) covers a small set of model
  families. Unsupported model rates, older database layouts, other adapters, arbitrary configurations,
  terminal rendering and online pricing are outside the comparison. Output agreement on these
  synthetic inputs cannot establish agreement on every user history.

## Effects in this program

`aggregate` declares `needs { Prices }`. The executable supplies `Prices.Offline` once at the root.
A unit test supplies `Prices.Fixed` for the same call. Other tests substitute an in-memory filesystem,
a fixed environment, deterministic tasks and a controlled clock. File and SQLite failures travel in
`fails` clauses until handled. A scoped task loads file sources while the caller owns the database.

The `effects` command above checks three intentionally invalid callers in a temporary copy.
The compiler must reject missing `Prices` and transitive `std.sys.Fs` requirements with
`service_wiring` and an unhandled `std.sys.IoError` with `unhandled_failure`.
To inspect how the price provider is wired, emit LLVM IR separately from the timed release build.

```sh
blood build --emit ir -o "$work/ir"
rg 'call .*ccusage\.(Prices\.Offline|offline_rate)' "$work/ir"
```

With this toolchain the IR contains direct calls to the offline layer and price lookup.
This observation applies to that binding. The timings measure the complete program and do
not isolate the cost of effects.
