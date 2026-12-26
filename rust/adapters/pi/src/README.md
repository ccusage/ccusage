# pi-agent Source

Data source:

```text
${PI_AGENT_DIR:-~/.pi/agent/sessions/}
```

Commands:

```sh
ccusage pi daily
ccusage pi monthly
ccusage pi session
ccusage pi daily --json
ccusage pi daily --pi-path /path/to/sessions
ccusage pi daily --pi-agent-dir ~/.pi/agent
```

Counted records, matching pi's own session totals (`getUsageCostBreakdown`):

- assistant messages
  (`{"type":"message","message":{"role":"assistant","model",...,"usage"}}`);
- pi `usage` entries (`{"type":"usage","kind","provider","model",...,"usage"}`),
  which `pi.appendUsage()` writes for side calls such as cache warming and
  extension calls;
- omp `model_usage` entries (`{"type":"model_usage","model",...,"usage"}`), which
  omp writes for model calls outside the transcript such as title generation and
  judges;
- `usage` on `toolResult` messages, `compaction` entries, and `branch_summary`
  entries. These name no model, so they count in totals without a model
  breakdown, and calculate mode cannot price them.

All of them read tokens and `usage.cost.total` the same way, and all take part
in the fork-replay matching below. A record without tokens is dropped only when
its cost in the selected mode is not positive, so a zero-token record with a
recorded cost still adds that cost in display and auto modes, as it does in
pi's totals.

Cost rules: `--mode display` uses the `usage.cost.total` value from the session.
In the default `auto` mode, an explicit `pricingOverrides` entry for the
prefixed (`[store] model`), bare, or provider-qualified model name recalculates
cost from tokens, even when the session contains a recorded cost (with
`[store] model`, then bare, then provider-qualified override precedence). Without
an override, Auto keeps a valid stored cost and calculates from tokens only when
that cost is missing or invalid. When pricing from tokens (in
`--mode calculate`, with an override, or when no valid stored cost is recorded),
the entry's recorded `provider` (`message.provider` on message records,
top-level `provider` on `usage` and `model_usage` records) selects the billing
route and emits a canonical provider-qualified `Exact` lookup candidate without
doubling an existing provider prefix: direct vendor IDs (including
`openai-codex` for OpenAI) keep the vendor's dated price schedules, host aliases
such as `google-vertex` normalize to their catalogue host (`vertex_ai`) and
follow the host's listing, and third-party hosts such as `openrouter` or
`boundless` stay flat at the host or catalogue rate instead of inheriting a
vendor's dated schedule. Missing or `"unknown"` providers preserve unrouted
lookup. The cost-mode precedence, route-category dispatch, and
provider-candidate action decision functions are checked with Verus in
`src/parser/provider_pricing.rs`.

The default store is named `pi` and follows the same parsing and pricing rules
as configured stores. `PI_AGENT_DIR`, `--pi-path`, `pi.defaults.piPath`, and
`pi.stores[].path` name store roots directly, even when a root contains a
project directory called `sessions`. `--pi-agent-dir` and
`pi.defaults.piAgentDir` name Pi agent directories, whose store root is their
`sessions` child. Project names use the
first directory beneath the store root; files directly in the root have project
`unknown`.

Separate stores must have disjoint roots and transcripts. A link can expose
the same file under two otherwise separate roots, so discovery checks the
eligible transcripts before loading usage. Within a store, discovery counts
one physical file once and keeps the other names for fork resolution.
On Unix it compares the device and inode. On Windows it requests the volume
serial number and full file ID. If those identifiers are unavailable, the
resolved path still detects symbolic links but can miss hard links.

For a relative `parentSession`, the loader checks the working directory and
each discovered location of the child against the files in this store.
It never opens a path supplied by the journal. Multiple names for one
parent agree. Distinct matches keep the child's usage intact,
even if the reference also matches a session ID. The Verus check on
`ParentMatch::include` proves that further matches cannot undo ambiguity.

The loader resolves each shared parent chain once per set of links. A
cycle prevents replay suppression along the entire chain, but only
inferred links on the cycle itself are removed. Rechecking the remaining
links lets descendants keep a parent that is still valid.

Forked session files may replay the usage history of their parent. pi copies
the path to any entry into a fork and omp copies the whole parent file; both
keep the copied entry IDs. omp's short random IDs are unique only within one
journal, so a shared ID alone does not prove shared history; a real copy keeps
its whole ancestor chain. When both files hold the same root entry (an entry ID
with no parent ID in either file), each child record is looked up in the parent
by its ID, so abandoned sibling and disconnected-root branches stay counted in
the parent, and a new child record never matches an uncopied parent record with
the same usage. A parent `model_usage` entry that omp journals for a discarded
assistant turn also answers to the discarded entry's ID. Version 1 pi sessions
have no entry IDs, and omp gives a version 1 parent and its fork different
random IDs, so when the files share no root entry and neither file's entry
links are invalid, the records are compared with the parent's in physical
JSONL order. Two independent migrations that happen to
give both roots the same ID but their descendants different IDs look like a
genuine fork whose new calls repeat the parent's usage; the records cannot tell
the two apart, so those copies stay counted. Only parent
records at or before the child fork timestamp count as originals. Matching
covers every usage record, including zero-token records the report leaves out,
because a `/tan` clone that zeroes the cost of such a record leaves it in only
one of the two reports. omp completes the usage of assistant messages when it writes a fork: when any
of the ten usage or cost fields is missing, a message without `usage` gets zero
usage, a missing or null `totalTokens` becomes the component sum plus any
`orchestration` input, cacheRead, and output tokens (the exact `u64` decision
and fork-copy equivalence are checked with Verus in `src/parser/omp_fill.rs`),
and a missing or null `cost.total` becomes the sum of the cost components. When
all ten fields are already defined (including explicit `null` or invalid values),
omp returns without rewriting. Matching reads assistant messages on both sides
the same way, while reports keep the recorded values.
The loader removes only a leading prefix of copies, and only when the parent
file was discovered in the same store. A `parentSession`
value that matches no discovered file and holds no directory component resolves
to the session header with that `id`, which is how omp names a fork's parent; a
fixed-width `title` line before the session header does not hide the header.
Matching includes the carrier, the timestamp, model, all token fields, the
effective total-token fallback, and the effective billed cost in Display or
Auto mode. The only cross-carrier match is a parent discarded-turn
`model_usage` entry found by ID for the fork's copy of that assistant message;
matching by file order always requires the same carrier.
omp `/tan` clones copy the parent with zero cost, so records inside their
inherited prefix match without the billed cost. The prefix ends at the header's
`inheritedThroughEntryId` entry, or, when the header has none, before the last
`tan-fork-boundary` custom entry; a header marker naming an entry the file does
not hold marks no prefix. The first mismatch and all later records remain in
the child session. Missing, malformed, self-referential, or cyclic lineage is
left unchanged so usage is not discarded speculatively.

Records within one session that agree on carrier, timestamp, model, tokens,
cost, and journal entry ID are counted once. Two pi entries written in the same
millisecond with the same usage keep their distinct entry IDs and both count;
records without an entry ID collapse on the other fields. omp assigns entry IDs
when it migrates a version 1 session, so another file of the same session can
hold an older copy of a call without its ID. A record without an entry ID is
taken for such a copy, and dropped, only when another file of the session holds
an identified record with the same usage whose ID the record's own file does
not hold; an ID the file already holds is that file's own call.

omp also copies the parent's artifact directory when forking a session. For a
resolved fork, the loader pairs transcripts at the same relative path in the
two directories when their parsed headers agree and include a session ID.
When forks nest, the loader compares every matching original and skips the
longest verified prefix. Later calls stay with the fork. When a nested fork
identifies its parent by ID, a copy can be set aside only if it contains
usage records and every one matches. This includes zero-token calls that
add no rows to the report. A rejected usage record leaves the ID ambiguous
even if all the readable records match. The loader discards inferred links
that close a parent cycle and checks that the remaining links still have
the copies that established them. Unrelated projects can share an ID
without losing usage.

With `--since`, the loader initially reads only the header of a session last
changed more than a day before the since date. That keeps the lineage valid
for newer forks. If a live artifact names a matching original in a pruned
file, the loader reads that original and its session parents to verify the
copied prefix and avoid counting inherited calls again. A live fork can
also need an older copy to establish which file owns its parent's ID.
This applies when only a nested transcript is live. The loader follows
the headers of candidate files and their enclosing forks across as many
generations as needed. Unrelated pruned histories stay unread.

pi-subagents writes derived debug transcripts under `subagent-artifacts/`
directories inside the sessions tree. Those transcripts duplicate calls already
recorded in the primary session files, so the loader skips any `.jsonl` file
with a `subagent-artifacts/` path segment. `run-*/` fresh-context child
sessions are the primary record for those children and keep counting.
An ordinary session or a session reached through a linked directory takes
precedence over a debug alias. When the only routes to an external file
are loose file links and one is a debug link, the loader skips that file.
