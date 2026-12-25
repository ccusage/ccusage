# ccusage-adapter-codex

The Codex adapter: it turns Codex session JSONL, including forked and replayed sessions
into the usage entries the reports render.

## Data source

- `~/.codex/sessions/**/*.jsonl`
- `~/.codex/sessions/**/*.jsonl.zst`
- `~/.codex/archived_sessions/**/*.jsonl`
- `~/.codex/archived_sessions/**/*.jsonl.zst`

Record shapes, token mapping, and cost rules are documented in [`src/README.md`](src/README.md).

Read failures and rejected usage records produce sanitized diagnostics while readable usage is
retained. Focused loaders print the warnings after loading; unified reports return them with the
source rows. Optional missing sources and deliberately suppressed records stay quiet. Existing
lenient field conversions are unchanged.

## Checking input accounting

The cost calculation and reports share [the non-cached input calculation](src/input.rs).
For each bucket, ordinary input plus cache reads and writes must equal the input
total when the cache counts fit. If they exceed the total, ordinary input must
be zero, including when adding the cache counts would overflow a `u64`.

`nix flake check` runs Verus on that function for all three `u64` inputs.
To run just this check on the current system, use
`nix build --no-link ".#checks.$(nix eval --impure --raw --expr builtins.currentSystem).codex-input"`.
The proof covers the subtraction within a bucket. Parsing, classification into
short and long requests and the final currency amounts still rely on tests.
Normal Cargo builds do not need Verus.

## Build layer

Built in the `adapters` Crane artifact layer.
