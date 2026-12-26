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

Codex service tier detection follows a linked `config.toml` when the
target is a regular file. Missing, unreadable or non-regular settings
supply no default tier. On Unix, a named pipe cannot stall this lookup.

## Native statusline cache

The native statusline refreshes in the background. Reuse requires the same
thread, local day, speed policy and [rollout metadata](src/statusline/native/fingerprint.rs).
On Unix this includes device, inode and change time, so replacing a file
while preserving its length and modification time invalidates the entry.
Other platforms use creation time when available. These checks use the
existing metadata read. A change that leaves every field unchanged can
still escape detection. Missing metadata or read failures for selected
rollouts prevent reuse. Discovery runs on every refresh, so an unresolved
link can keep reporting a warning without forcing a full reload. Once its
target appears the file list changes.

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

## Checking replay counts

Within one rollout, each event tracked by signature advances its count.
Only events without a recorded response ID advance the recordless ordinal,
even if a later pass pairs them with a named request.
The [counter and pairing rules](src/aggregate/dedupe/occurrences.rs)
use Verus to check that an ordinal cannot wrap and that pairing at one
fork depth cannot discard a request needed to explain the largest
rollout. If the same signature exceeds `u32::MAX` occurrences in one
file, the report fails before reusing an ordinal.

For each signature, [fork depth](src/aggregate/dedupe.rs) counts the
distinct ancestors that participated in the match. A previously paired
copy still counts. Unrelated intermediate threads contribute no depth.
The walk starts at the parent and stops at the first repeated thread,
so even a malformed cycle contributes each participating thread once.

Fixtures check how the parser matches response IDs, advances cumulative
usage and assigns events to fork depths. These steps determine the
inputs to the pairing rule.

## Build layer

Built in the `adapters` Crane artifact layer.
