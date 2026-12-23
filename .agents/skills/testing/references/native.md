# Native CLI tests

Use the in-memory filesystem and effects for focused Blood tests. For CLI
coverage, build per-case temporary directories using the helpers under
`tests/cli/`. Pass the synthetic environment explicitly. Keep network access
disabled and stub the transport in tests of live price refresh.

Check exit status, stdout and stderr against `tests/cli/snapshots/`. Review
changes to individual reports, including the table layout. Generate expected
values independently of the implementation under test.

## Pricing and model names

The test build uses `tests/prices/`. Never refresh these fixtures as a side
effect of a live price update. Put requirements on the published catalogue in
`.github/scripts/check-live-pricing.nu`. Test embedded lookup and user overrides
separately. Keep the named schedule, context boundaries and cache rates in the
expected amounts.

Use model IDs present in the frozen catalogue. Cover Sonnet and Opus where
model coverage matters. Use legacy aliases only when testing compatibility.
