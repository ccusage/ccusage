# ccusage-pricing-snapshots

Set `CCUSAGE_PRICING_JSON_PATH` to build with the pinned LiteLLM snapshot.
Nix and the dev shell set it automatically. Enable `fetch-litellm-pricing`
for a plain Cargo build that needs to download the locked snapshot.
Run `just gen-models-dev-pricing` to regenerate the models.dev snapshots.

The build script uses `ccusage_core::pricing::encode_pricing_table` to build
the primary `PRICING_TABLE` and the compressed `MODELS_DEV_TABLE` fallback.
Reports read primary rows directly from the binary. The fallback stays
compressed until a lookup passes the membership filter and needs its rows.
A filter hit can still miss in the catalog. The binary also embeds the LiteLLM
source rules and the models.dev catalog rules. The JSON snapshots are exported
for tests.

## Frozen test data

`test-data/` holds a frozen copy of the upstream inputs: the raw LiteLLM
`model_prices_and_context_window.json`, `models-dev-pricing.json`, and
`models-dev-catalog-rules.json`. The `frozen-test-data` feature makes the
build script read them instead of `CCUSAGE_PRICING_JSON_PATH` and `src/`.
`litellm-sources.json` is ccusage's own filter configuration and is always
read from `src/`.

The feature is test-only. The workspace's `ccusage-test-support` dependency
turns it on through that crate's `frozen-pricing` feature, and every crate
lists `ccusage-test-support` only as a dev-dependency; this crate's own tests
turn it on through a dev-dependency on itself. So every `cargo test` build,
including the `ccusage` binary that CLI integration tests run, prices against
the frozen data, and a release build resolves without it and embeds the live
snapshots. Never enable `frozen-test-data` outside tests, neither with
`--features` on a build command nor from a normal dependency. The
`ccusage-test-only-features` flake check fails when a dependency enables a
test-only feature in a non-test build; it cannot see a `--features` flag, so
release build commands must not pass this one.

The scheduled update-pricing workflow refreshes only the live snapshots and
must never touch `test-data/`, so upstream price changes cannot fail tests.
Refresh `test-data/` by hand only when a test needs a model or rate the
frozen data lacks, as its own commit, and review the resulting test and
snapshot changes in that commit:

```sh
cp "$CCUSAGE_PRICING_JSON_PATH" rust/crates/ccusage-pricing-snapshots/test-data/litellm-pricing.json
cp rust/crates/ccusage-pricing-snapshots/src/models-dev-*.json rust/crates/ccusage-pricing-snapshots/test-data/
```

The build script still validates the live snapshots whenever it embeds them,
so `nix flake check` and every release build check the live data. After
regenerating, the update-pricing workflow also runs
`.github/scripts/check-live-pricing.nu` against the live release binary, which
fails when the live snapshot stops pricing a model that offline reports rely
on.

## Build layer

Compiled with the final binary, so refreshing snapshots leaves the cached
foundation and adapter layers intact. Keep `fetch-litellm-pricing` off by
default to keep its HTTPS build dependencies off the normal build path.
