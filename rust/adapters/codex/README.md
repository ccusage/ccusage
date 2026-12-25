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

The cost calculation and reports share [the non-cached input calculation](../../crates/ccusage-core/src/input.rs).
For each bucket, ordinary input plus cache reads and writes must equal the input
total when the cache counts fit. If they exceed the total, ordinary input must
be zero, including when adding the cache counts would overflow a `u64`.

When reading a record, deriving a delta or pricing a request, cache reads take
priority. Writes can fill only the remaining input. Pricing assigns long
requests their share first. The short requests can use only the input,
reads and writes left over.

Report counters saturate independently at `u64::MAX`. If adding a request
would overflow an input or output count, pricing starts a new batch before
adding it. This keeps the request at its original rate and service tier
even when the report can no longer display the full count.

CI and `just check` run Verus on these input functions and the
[output split](../../crates/ccusage-core/src/accounting.rs) over their full `u64` domains.
From the repository root, run `nix build --no-link .#verify-rust`
to check them alongside the shared accounting proofs.
The proofs cover subtraction and the splits within each batch. They check
that the six short and long input counts sum to the batch input and preserve
valid cache counts. Long output is capped at total output, with the rest
assigned to short requests. Tests cover parsing, batching, request classification
and final currency amounts.
Normal Cargo builds do not need Verus.

## Build layer

Built in the `adapters` Crane artifact layer.
