# The native ccusage CLI

The `ccusage` executable and the npm launcher use the same command, configuration and report
formats. [main.blood](main.blood) is the native entry point. Python generates data and runs
compatibility checks at build time. No interpreter is needed to read histories or calculate prices.

## Build and test

From the repository root, use the development shell pinned by [flake.lock](../flake.lock).
The Blood overlay provides the compiler. [nix/system.nix](../nix/system.nix) selects the upstream
0.0.22 distribution for each supported build host. [package.lock](package.lock) pins the
test-only `verify` package to the same upstream tag.

```sh
nix build .#ccusage
nix build .#ccusage-tests --no-link
nix develop --command just blood::test-unit
nix flake check
```

The first command writes `result/bin/ccusage`. The test derivation runs the compiler checks,
unit tests, model checks, [snapshot matrix](../tests/cli/matrix.py) and
[CLI integration tests](../tests/cli/). The matrix compares exit status and both output streams.
It uses the [frozen catalogues](../tests/prices/) so a new market price cannot silently change a
test. Update individual expectations only after reviewing the output change.

For a fast development build, run `just blood::build` in the shell. This regenerates the local
catalogue from the locked inputs. `just blood::test-unit` regenerates it from the test data.
Use the Nix release package for distribution and measurements. It builds SQLite from the
locked amalgamation and links it into the executable. A direct compiler invocation uses the
SQLite library supplied by the host toolchain, which can have different WAL behaviour.

## Following a report

1. [cli.blood](cli.blood) parses arguments and [config.blood](config.blood) merges configuration.
   Edit the command and help specs in [cli-commands.json](cli-commands.json) and
   [cli-help.json](cli-help.json). Run `python3 blood/generate_help.py` after changing them.
   The config and telemetry generators are [config_schema.py](config_schema.py) and
   [telemetry_schema.py](telemetry_schema.py). `just fmt` runs all three.
2. [roots.blood](roots.blood) resolves source directories. [loaders.blood](loaders.blood) dispatches
   to each source. Keep stored-cost semantics and replay rules with the adapter. See the
   [adapter conventions](AGENTS.md) and the source notes below.
3. [scanner.blood](scanner.blood) and [fields.blood](fields.blood) walk JSON bytes and expose just
   the fields the caller asks for. [sqlite.blood](sqlite.blood) owns the read-only database
   interface. [diagnostics.blood](diagnostics.blood) groups rejected records without printing
   the underlying messages.
4. [pricing.blood](pricing.blood) resolves provider and model keys. [cost.blood](cost.blood)
   applies rates, context tiers and cache accounting. [report.blood](report.blood) aggregates
   usage before the JSON, table and statusline renderers format it.

[Amp](sources/amp.md), [Antigravity](sources/antigravity.md), [Claude Code](sources/claude.md), [Cline](sources/cline.md),
[Codebuff](sources/codebuff.md), [Codex](sources/codex.md), [GitHub Copilot CLI](sources/copilot.md), [Factory Droid](sources/droid.md),
[DeepSeek Harness](sources/dsh.md), [Gemini CLI](sources/gemini.md), [Goose](sources/goose.md), [Grok Build CLI](sources/grok.md),
[Hermes](sources/hermes.md), [Kilo Code](sources/kilo.md), [Kimi CLI](sources/kimi.md), [OpenClaw](sources/openclaw.md),
[OpenCode](sources/opencode.md), [Pi](sources/pi.md), [Qwen Code](sources/qwen.md), [ZCode](sources/zcode.md).

## Prices, network access and release packages

[build_prices.py](build_prices.py) compacts the locked LiteLLM and models.dev data and
[local rate rules](prices/) into the untracked `catalogue_data.blood`. The package also
supplies timezone data on hosts that cannot rely on a system zoneinfo tree.
`--offline` uses the embedded prices and local configuration. The online path in
[refresh.blood](refresh.blood) uses the system `curl` for HTTPS, caching and conditional
requests. If the fetch fails it can fall back to bundled prices. Install `curl` in `PATH` for
online refresh and telemetry. `--jq` uses the external `jq` executable.

[package.nix](../package.nix) defines the release builds. [nix/platforms.nix](../nix/platforms.nix)
exports `ccusage-release-<platform>-<arch>` for `darwin`, `linux` and `win32` on `arm64` and `x64`.
The Darwin packages require a Darwin builder. Linux packages link musl and mimalloc statically.
The Blood runtime and SQLite use the same allocator. The Linux builds disable SQLite’s global
memory counters and mimalloc’s requests for transparent huge pages. Each Linux executable
carries the allocator’s licence in the `.license.mimalloc` ELF section.

The matching `-telemetry` variants embed the release endpoint. The test and default packages omit it.
See the [runtime requirements](../docs/guide/installation.md#runtime-requirements) for CPU support.

Native Apple silicon and Linux releases train on the same 27 synthetic reports as the Rust
release. Clang instruments the linked Blood IR and uses the merged counts for the final build.
The [training script](../nix/pgo-profile.nix) checks each report and requires a profile from each
invocation. The SQLite amalgamation is compiled separately. Cross builds skip training because
they cannot run the target executable.

## Effects and bounded verification

Functions declare the services they use in `needs` and propagate recoverable errors in `fails`.
The entry point supplies the host, SQLite and the diagnostic collector. After parsing and
loading, it supplies `Prices.Configured` for the report. A unit test can supply `Prices.Fixed`
and run the same aggregation without a filesystem or network. `--single-thread` selects the
deterministic task implementation during loading.

[experiments.py](experiments.py) checks negative examples in a temporary package. The compiler
must reject unwired pricing, filesystem and diagnostics services, an unhandled I/O failure and
a worker reading the host environment. The Codex statusline resolves its settings before the
worker starts. Its reader can serve one of 16 recent thread summaries while a bounded queue
coalesces refreshes. The worker checks the local day, thread, file metadata and pricing tier
before parsing any rollouts again. With `--single-thread` the reader refreshes inline.
The [cache model](accounting_tests.blood) explores 24 starting configurations through three
iterations of eight event choices. These include valid advisor usage, malformed cache counts
and a null speed that suppresses just one advisor. The model checks 14,040 states and 14,016
transitions. The [price models](price_model_tests.blood) exercise the boundary between split
and whole-request long-context prices, historical cut-offs and overrides.
For cache reads, writes and one-hour writes, they also check every combination of four published
prices (missing, free, equal to the default or different) and three override choices (missing,
free or paid) when the input price changes. This adds 64 starting states and 1,728 transitions.
Together the four checks cover 16,916 states and 16,808 transitions. Each model requires an
exhausted state space and a proved verdict. The price tests also require counterexamples
for five deliberately broken variants. These checks establish the stated invariants for the finite
models. Parsing, source discovery, platform integration and the catalogue data still need tests.

## Reproduce the comparison

Run the commands from a clone containing both commits on an Apple silicon Mac or a Linux x64
host with Node, Python and Nix. Use native builds on each host so that both compilers can run
their profile training. The same pair runs on both platforms. Both implementations embed the
same three pricing inputs. Keep the pair together when repeating a run, since changing the
catalogue can change costs and executable sizes.

The three-host comparison in [#2786](https://github.com/ccusage/ccusage/pull/2786) uses
Blood 0.0.22 and the revisions below. Both Macs ran byte-identical copies of the arm64
executables. The earlier CPU affinity sweep used `4635315e8bcba2e87e0b85df0430d7dbf65a9547`.
The fixed-worker experiment used `6de1557c13f9a0ef345b4d3916548b1a46d2e7dd`.
Those builds have the same price inputs. For the follow-up with the directory layout fixes on
Linux and the M5 Max, use `candidate=73dbc222e4aa5d2c9d622ee0dcc41a0c43c635a5`.

The [original comparison](https://github.com/ccusage/ccusage/blob/1734abfdccb9efa35d2cd787bae1aa1d832841c7/blood/README.md#reproduce-the-comparison)
uses the earlier pair of commits and a separate price snapshot.

Both Blood builds use the same adapters, record filters, pricing and output code. The
standard-parser control substitutes [standard.blood.in](controls/standard.blood.in) for the
scanner and field cursor in the build directory. All three builds omit telemetry.

```sh
work=$(mktemp -d)
base=7bbf43df7f8ae4a140cc703b26b40ec89c7f068f
candidate=9b08457eaf009d39b92ffc42061b05322847624e
case "$(uname -s)/$(uname -m)" in
  Darwin/arm64)
    target=ccusage-release-darwin-arm64
    ;;
  Linux/x86_64)
    target=ccusage-release-linux-x64
    ;;
  *) echo "Choose a native release target on a supported host" >&2; exit 1 ;;
esac
repo="git+file://$PWD"
rust=$(nix build --no-link --print-out-paths "$repo?rev=$base#$target")
blood=$(nix build --no-link --print-out-paths "$repo?rev=$candidate#$target")
standard=$(RELEASE_TARGET="$target" SOURCE_FLAKE="$repo?rev=$candidate" nix build --no-link --print-out-paths --impure --expr '
  let source = builtins.getFlake (builtins.getEnv "SOURCE_FLAKE");
      packages = builtins.getAttr builtins.currentSystem source.packages;
      release = builtins.getAttr (builtins.getEnv "RELEASE_TARGET") packages;
  in release.override { parserControl = true; }
')
python3 blood/fixtures.py --data "$work" --suite compact
python3 blood/fixtures.py --data "$work" --suite full
python3 blood/all_agents.py --out "$work/all" --scale 1000

compare_reports() {
  python3 blood/bench.py --data "$work" --rust "$rust/bin/ccusage" \
    --blood "$blood/bin/ccusage" "$@"
}
compare_reports --suite all --only all-daily --rounds 24 --out "$work/confirm-all.json"
compare_reports --suite compact --only combined --rounds 24 --out "$work/confirm-compact.json"
compare_reports --suite full --only combined --rounds 24 --out "$work/confirm-full.json"
```

The three timed commands compare the two release builds. Add
`--standard "$standard/bin/ccusage"` to include the parser control in a separate run. Give
each run a new output filename.

Each generator expects a fresh output directory. The full suite uses about 25 GiB. Compact also
generates the fork, Amp and Pi cases. `--only combined` selects the single `daily` invocation over
Claude, Codex, Grok and OpenCode. The all-agent suite includes daily and session reports for every
adapter and three unified commands. Run the following in the same shell to check all 93
reports without timing them.

```sh
for suite in all compact forks full; do
  compare_reports --suite "$suite" --standard "$standard/bin/ccusage" --rounds 0
done
```

[bench.py](bench.py) creates a temporary home and working directory, sets only the generated
roots, disables telemetry and runs `--offline --json` in UTC. Before timing, it compares every
JSON document including key sets, array order and token counts. Only money fields allow a
rounding difference (`rel_tol=1e-12`, `abs_tol=1e-10`). Empty reference reports and failed
commands stop the run. Three warm-ups per binary precede fresh-process measurements with
output sent to the null device. The runner cycles through every ordering of the binaries.
The results contain SHA-256 digests, byte counts, token totals, individual samples and medians
for wall time, user plus system CPU time and peak RSS. The OS file cache stays warm.
Count changes within 3% of the Rust median as ties. This practical threshold does not provide
a statistical significance test. When timings shift during a run, also compare the median of
the Blood/Rust ratios within each round. The ratio of the two overall medians can change
substantially if one series crosses the midpoint of a slowdown first.

### Varying the CPU count on Linux

Run the same binaries with a smaller CPU affinity mask to see how each implementation scales.
This test selects the first available logical CPUs from the original mask. The child processes
inherit the limit. It leaves the parent shell and the rest of the host unchanged.

```sh
for count in 1 2 4 8 16 32; do
  cpus=$(python3 -c 'import os, sys
n = int(sys.argv[1])
allowed = sorted(os.sched_getaffinity(0))
if n <= len(allowed):
    print(",".join(map(str, allowed[:n])))' "$count")
  [ -n "$cpus" ] || continue
  taskset --cpu-list "$cpus" python3 blood/bench.py --data "$work" \
    --rust "$rust/bin/ccusage" --blood "$blood/bin/ccusage" --suite compact \
    --only combined --rounds 24 --out "$work/compact-$count.json"
done
```

Use `--suite all --only all-daily` for all 20 sources, or `--suite full --only combined` for the
large report, with a fresh output name for each run. The Rust baseline can still load separate
adapters concurrently with `--single-thread`. An operating system affinity mask constrains every
thread. Compare results within the same machine and build configuration.

To vary the Blood runtime's worker count while keeping CPU affinity and the Rust baseline
fixed, run the following on the same 32-CPU host. The benchmark passes `BLOOD_THREADS` only
to the Blood executables, including during output verification. It records the override as
`blood_threads` in the result. A runtime worker limit and the number of Rust file parsers
control different work. Neither setting limits the total number of operating system threads.

```sh
for workers in 8 14 22 32; do
  compare_reports --suite full --only combined --blood-threads "$workers" \
    --rounds 24 --out "$work/workers-$workers.json"
done
```
