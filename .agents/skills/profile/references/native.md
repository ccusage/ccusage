# Native profiling

Use the release package for each ref, with the same target, telemetry setting,
generated history, environment, date window and pricing mode. Verify report
output before timing. Compare elapsed time, CPU time and peak RSS in interleaved
rounds. For scanner work use the control build described in
[blood/README.md](../../../../blood/README.md). Keep the production command the
same in both builds.

Investigate I/O, allocations and copying before changing thread counts. Measure
parallelism on the relevant mix of file counts and sizes. Use the `binary-size`
skill before adding a dependency or changing the release profile.

## Comparing Refs And Reproducing The CI Comment

`just bench-history <ref|binary>...` builds each ref in release mode, runs every
report command over the generated realistic fixture in interleaved rounds, and
judges each ref against the previous one the same way the CI comment judges a
PR against its merge base. Run it on a `testbox-bench.yaml` box, or
`testbox-bench-macos.yaml` for macOS timing. For the final local real-log
confirmation, do not use `--real`: it also builds refs and runs the synthetic
section. Build both macOS binaries on a `testbox-bench-macos.yaml` box and fetch
them with `blacksmith testbox download`, then run them over APFS clones with
`hyperfine --export-json` (wall `mean`, and `user` + `system` for CPU) and
`/usr/bin/time -l` (peak RSS), and report the wall, CPU and peak-RSS ratios
only.

When a regression slips past the comparison, fix the fixture generator
(`apps/ccusage/scripts/generate-large-fixture.ts`) so its lines carry the shape
that triggered it; do not add a special-case benchmark.

When real histories outgrow the fixture, refresh its per-agent size profiles
from `apps/ccusage/scripts/profile-log-sizes.nu`. Commit only the file counts,
totals, and quantiles it prints, never real log content.
