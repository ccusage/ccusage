# ccusage-core

Shared runtime for the binary and adapters. Keep binary-only code in its own
crate and pricing snapshot data in `ccusage-pricing-snapshots`.

models.dev can list one model in several catalogs. Maintain
[`models-dev-catalog-rules.json`](../ccusage-pricing-snapshots/src/models-dev-catalog-rules.json) for the author, reseller, tier, and billing-unit
facts missing from the live response.

## Profiling

With `profiling`, each thread records its own spans and counters. The report
includes threads that recorded at least one event. The starting thread counts
from session start and workers count from thread start through the merge of
their local metrics. Serializing the report happens after the last sample.

Verus checks the [flush arithmetic](src/profiler/allocations.rs) for calls and
bytes. For nondecreasing samples, each flush adds the unreported work plus
the merge overhead, saturating at the counter limit. Splitting a flush into
two preserves the total. Runtime tests cover the allocator, thread isolation
and the order in which workers flush and exit.

## Pricing and I/O

The [access decision](src/pricing/access.rs) grants a refresh only for
online reports. Verus checks that rule. The same decision selects the
process cache. Only a `Refresh` can initialize the online map.
It supplies the LiteLLM request and a separate permit for a models.dev
lookup after a miss. Verus checks which catalogue each can select.
The HTTP client receives a `FetchCatalogue` with a private request and
loader. It can read the selected URL and offer a response to that loader.
It cannot replace the loader while forwarding the request.
The first models.dev attempt is cached, including failure. Embedded and
offline maps carry no permission to make the deferred request. Applying
user overrides preserves that choice. Display mode and automatic mode with
a recorded cost skip lookup altogether. The [fetch test](tests/pricing_fetch.rs)
checks both catalogues with an in-memory client while alternating online
and offline reports in one process.

After model and date resolution, `resolved_charge` takes the rates,
token counts and granularity. It is a `const fn` so Rust rejects ordinary
file, network, clock and terminal calls during speed and tier selection
and in the arithmetic that follows. Tests evaluate request, aggregate
and fast charges at compile time. Rust still allows panics in constant
functions, and the surrounding resolver and reporting code can perform I/O.

## JSON reports

[`json_output`](src/output/json.rs) returns a `JsonOutput` only when
the caller requested JSON or a jq filter. It carries the filter and
cost visibility together. Construct a `ReportJson` from a value or use
`ReportJson::sections` to retain field order. The report keeps its values
private and cannot be serialized directly.
Preparation applies the selected cost policy and binds the report to its
destination. The terminal consumes this `PreparedJson` request. With
`--no-cost`, single reports and ordered sections remove scalar costs
before writing to stdout or feeding jq. Cover new
cost fields with the actual serialized keys in the CLI tests.

Verus checks the [output routing and call order](src/output/json/delivery.rs)
under the callbacks’ contracts. Given the cost visibility and filter options,
the verified code calls the redaction callback exactly when requested. It
runs before the stdout or jq callback. The jq callback receives the original
filter.
The [pipe protocol](../ccusage-effects/src/lib.rs) asks the handler to
write and close the child's input before waiting, even when writing fails.
Both operations must succeed. CLI tests cover JSON serialization, the keys
redacted, pipe closure and the behavior of an actual jq process.

## Checking timestamp arithmetic

The [time calculations](src/date_utils/time_math.rs) convert a parsed
day, time and signed offset to UTC milliseconds. Verus checks the
clock ranges and the sign and scale of the offset. In the other direction,
the day count and clock fields must reconstruct the original millisecond,
including times before 1970. Flooring never moves a timestamp forwards.
An hour below
the first representable millisecond is clamped to `i64::MIN`.

Parsing, calendar validity and timezone rules are tested separately.

## Reading lines

The [line reader](src/fast/line_reader.rs) keeps complete lines separate
from the remaining bytes when a stream fails. Verus checks how the cursor
advances to the byte after a newline, returns an unterminated tail at EOF,
and preserves both unread and already scanned lengths during compaction.
An impossible byte count from a reader leaves the cursor unchanged and
returns an error. These checks assume the newline search returns a valid
index, the buffer copy preserves bytes and the reader fills the bytes
it reports. Tests exercise short reads, interruption and resumption.

## Checking log pruning

`ReportWindow::prune_before` supplies the threshold needed to probe stale
logs in Claude Code, Pi, Kimi and Qwen. Verus checks that a future or
absent start cannot enable pruning and that the margin is exactly 24
hours. A timestamp on the boundary still qualifies for reading. The
threshold cannot be constructed directly outside the policy module.

Timezone conversion, filesystem timestamps and Claude's transcript
probes are covered by fixtures. The proof assumes the supplied start and
current time and does not infer a file's contents from its metadata.

## Checking token accounting

Run `nix build --no-link .#verify-rust` from the repository root. CI and
`just check` run the same proofs on the Rust functions used by the CLI.
Verus accepts a unique substring as a function selector. Each check also
requires the exact function name in the Verus report so a renamed function
cannot silently take its place.

In [accounting.rs](src/accounting.rs), the unclassified count fills the gap
between the reported total and the known counts including reasoning. It is
zero when the known counts exceed the report. Whole-request pricing switches
tiers only when the saturated sum of input, reads and both write durations
exceeds the threshold. Output tokens do not select the tier.

Marginal pricing splits each bucket at its threshold before converting
tokens to currency. The parts sum to the original count, even when the
limit is zero or larger than the bucket. Codex uses the same split for
reported long-context output and the remaining short-context output.

Entry, model and report totals include each supplied bucket once and
saturate at `u64::MAX`. Message counts and one-hour cache counts stay
absent until at least one count is recorded, including an explicit zero.
Parsing can still reject an overflowing log entry via `checked_total_usage_tokens`.

These proofs cover the integer decisions. Tests still check which counts
reach them and how the selected rates translate into charges.

[Inclusive input](src/input.rs) has two distinct contracts. Codex, Grok,
Qwen and ZCode allocate cache reads first, then cap writes at the remaining
input. Copilot and Gemini keep the logged cache counts and subtract only
their overlap from ordinary input. Gemini decides which records include
cache reads before applying this subtraction.

## Replacing state files

[State writers](src/state_file.rs) hold a sidecar lock for one target.
The caller supplies only replacement bytes. Settings reserve the `.lock`
suffix and Claude statusline caches reserve `.writer`, including ASCII
case variants. All writers must use the same locking convention for a
given target.

Verus checks the order of writes, renames and cleanup in the production
[publication protocol](../ccusage-effects/src/lib.rs). Given a fresh
sibling file, it proves that success publishes exactly the
requested bytes. On a write or rename error the old destination remains
visible and the caller attempts to remove the temporary file.

The proof assumes that the [filesystem operations](src/publication.rs)
obey their contracts. In particular, an unsuccessful rename must leave
the destination intact. Concurrent writers need their own coordination
when the order of their updates matters. The protocol makes no guarantee
about power loss or whether the OS can remove an abandoned file.

## Bounded input

Pricing responses, local HTTP cache files and Codex MCP messages use the
[same read protocol](../ccusage-effects/src/lib.rs). Verus checks that successful
reads return a complete frame within the limit. Overflow consumes one extra
byte and clears the buffer. An unrepresentable probe is rejected before
reading. An I/O error also clears the buffer. The proof assumes the Rust
reader returns the requested prefix or an error. Tests cover actual byte
streams, newline framing, invalid UTF-8 and interrupted reads.

## Build layer

Built in the `foundation` Crane layer. A change here recompiles every adapter.
