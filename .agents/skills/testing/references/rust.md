# Rust Tests

Fixture-backed tests cover parsing, path discovery, SQLite loading, dedupe,
aggregation, pricing, and CLI output parity.

## Fixtures

Tests needing temporary files or environment variables use the internal
`ccusage-test-support` crate rather than hand-rolled `env::temp_dir()` paths:

- `fs_fixture!` builds an inline tree; `Fixture::new()` exposes `create_dir_all`,
  `write_file`, and `path` for incremental setup.
- `EnvVarGuard::set` and `EnvVarsGuard::set_many` take a process-wide lock and
  restore the previous value on drop, which is what stops env-dependent tests from
  racing each other under `cargo test`.

A fixture owns an `assert_fs::TempDir` and deletes it when the fixture variable
drops, so keep that variable alive as long as paths under it are used — returning
only a `PathBuf` out of an inner scope loses the directory.

Working examples: `rust/adapters/codex/src/tests/loader/`,
`rust/adapters/gemini/src/paths.rs`.

## Snapshots

`insta` (with the `json` feature) covers CLI help, parse shapes, report JSON, and
table rendering — see `rust/crates/ccusage-cli-parser/src/tests/` and
`rust/adapters/codex/src/tests.rs`. Committed `.snap` files live in a `snapshots/`
directory beside the module. `cargo-insta` is in the dev shell, so review pending
snapshots with `cargo insta review` and read the diff before accepting, rather than
hand-editing `.snap` files.

Prefer JSON assertions for structured behavior, and snapshots or explicit layout
assertions for human-readable tables, so table layout and responsive behavior stay
reviewable for each affected agent/report combination.

## Readability

For expected failures, use `Result` tests, `matches!`, or explicit error assertions.
The workspace has no test-case crate, so cover table-driven cases with explicit case
structs or a small local macro for repeated assertions.

Doc tests run under `cargo test`. Use them for public helpers where the example
doubles as documentation, not for broad CLI behavior.

## Pricing And Model Names

Call `ccusage_test_support::install_pricing_snapshots()` before loading embedded
pricing. In `ccusage-core` tests, use the crate-local `test_support` equivalent.
Use `PricingMap::load_embedded()` for tests that need offline pricing.

Test builds embed the frozen pricing data in
`rust/crates/ccusage-pricing-snapshots/test-data/`, not the live snapshots, so
expected costs come from that frozen data. The guarantee comes from
`ccusage-test-support`: a crate whose tests price usage lists it under
`[dev-dependencies]` (workspace-inherited, never as a normal dependency). Never
make a test depend on the live snapshots, and never refresh `test-data/` as
part of a snapshot update; the crate README says when and how to refresh it.
A model the live snapshot must keep pricing belongs in
`.github/scripts/check-live-pricing.nu`, not in a test.

Use model IDs that resolve in the embedded snapshots, matching the forms the
tests in `rust/crates/ccusage-core/src/pricing/tests/` already cover (dated
`claude-sonnet-4-20250514`, undated `claude-opus-5`). Include both Sonnet and
Opus when model coverage matters. Alias forms such as `claude-4-sonnet-*` and
Claude 3 names belong in tests that specifically cover pricing lookup, alias
handling, or legacy compatibility.
