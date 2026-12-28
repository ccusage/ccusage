# Claude Code Source

Default data directories:

- `~/.config/claude/projects/`
- `~/.claude/projects/`

`CLAUDE_CONFIG_DIR` can specify one path or comma-separated multiple paths. Data from valid directories is combined.

File shape:

```text
projects/{project}/{sessionId}/{file}.jsonl
projects/{project}/{sessionId}.jsonl
```

`projects/` is scanned recursively, so both nested session directories and legacy flat JSONL files can be loaded.

When projects link to the same transcript, discovery assigns it to the original
project before applying `--project`. This keeps each project's share consistent
with the unfiltered report. Only the selected transcripts are opened, but a
directory that cannot be scanned can still produce a diagnostic for another
project.

Sidechain entries:

- Claude Code may write `isSidechain: true` entries for isolated sidechain
  conversations such as `/btw` `aside_question` logs under `subagents/`. See
  the Claude Code
  [side questions documentation](https://code.claude.com/docs/en/interactive-mode#side-questions-with-btw).
- These files can replay parent conversation messages with the same message ID
  but a different request ID, including the parent cache-read usage.
- A progress record in the parent transcript can contain just the first output
  token of a subagent's response. When the message, request and effective
  session IDs agree, check that the model, speed, input and cache counts
  (including the one-hour split) match. The subagent record must contain more
  output than every matching parent copy. Check the timestamp and price across
  all parent copies with that message and request ID, even when the prompt
  counts differ. The update must be at least as recent as the latest copy.
  If any copy records a price, the update must carry one too.
  If another parent copy has different counts for the same message and
  request, compare the complete rows using the usual token and detail rules.
  Never combine one copy's input with another's output. Keep the parent
  sessions for matching conversations mirrored in OpenCode. A statusline
  session can also match the parent transcript by filename even if the
  completed response lives in a different file.
- A copy without a request ID can match the timestamp and session of the
  completion or of any matching parent record. Its prompt must match too.
  Keep the entire priced row if an unpriced completion would discard a charge.
  A rewrite can win its slot without carrying the request ID. The slot still
  belongs to that request and cannot join two distinct parent requests.
- For a different request ID, keep the parent entry and drop the sidechain
  replay. Distinct sidechain responses with their own message IDs still count.
- A sidechain row repeats another row when both have the same message and
  request IDs, or the same message ID and effective session. Their timestamps
  can differ. A parent claims every copy of it at once.
- Some gateways give every response the same message ID
  ([#1635](https://github.com/ccusage/ccusage/issues/1635)). Treat an ID as
  reused when its parent rows have two different request IDs, or when their
  input or cache counts differ and any of them has no request ID. Ignore
  parents with no request ID and no tokens. For a reused ID, the session only
  identifies a copy if the input and cache counts are equal too. If all of
  those counts are zero, the timestamps must be equal instead.
- Follow these links between sidechain rows before choosing survivors. Drop
  every copy linked to a parent. If no parent explains a linked group, count
  the row with the most tokens once. Break ties by the usual detail rules, then
  by the earliest timestamp. Rows of one session whose ID is not reused skip
  this grouping, so equal copies there keep the first row read. Links never
  merge two parent requests, and copies with no link to each other stay
  separate.
- A parent row without a request ID belongs to a request when a sidechain row
  has the same session, timestamp, input and cache counts, and that request's
  parent has the same counts (and timestamp, if all of them are zero). That parent must share the sidechain row's
  request ID or the session. Otherwise count the row separately, unless the
  timestamp and response rules below match it.
- Skip the last two steps for a message with an empty request ID.
- This behavior fixes the overcounting reported in
  [#913](https://github.com/ccusage/ccusage/issues/913).
- When `requestId` is missing, all reports deduplicate by message ID, effective
  session ID, and timestamp. Repeated writes at the same timestamp still
  collapse; distinct timestamps stay separate, except that content blocks of one
  response collapse across timestamps because Claude Code writes one line per
  content block. A later block belongs to an earlier one when its `parentUuid`
  chain reaches it through non-usage lines and tool results for that response's
  own `tool_use` blocks, and both report the same input and cache tokens. The
  message ID's spelling plays no part. All reports keep gateway responses that
  reuse a message ID in different sessions separate.
- When `requestId` is present, all reports deduplicate matching message and
  request IDs across sessions because Claude Code can copy one response into
  multiple session transcripts.
- Claude Agent SDK `forkSession` transcripts copy earlier entries into a new
  session and mark each copy with `forkedFrom.sessionId` naming the parent
  session. All reports skip a usage record whose `forkedFrom.sessionId` names
  another session, while keeping the fork's own records and records whose
  `forkedFrom.sessionId` names their own session.

The term `session` has two meanings in this codebase:

- Session report grouping uses project directories.
- For nested files, session reports derive `sessionId` from the session directory name.
- True Claude Code session ID may also appear in each JSONL entry's `sessionId` field.

Malformed JSONL lines are skipped during parsing.

Advisor entries:

- Advisor usage is stored in `message.usage.iterations` records whose type is
  `advisor_message`. AgentProgress wrappers carry the same assistant message
  under `data.message.message`, including its advisor iterations.
- ccusage counts each advisor record separately under the record's own model.
  The top-level usage remains attributed only to the main model, and other
  iteration types are not added again.
- Advisor iterations do not include a precomputed `costUSD`, so `auto` and
  `calculate` modes price their tokens separately while `display` mode reports
  zero cost for them.

The top-level `cache_creation_input_tokens`, when present, is the record's cache-write
count, and the `cache_creation` split, or the summed splits of its `message`
iterations, only says how much of that count used the 1-hour TTL; the rest counts as
5-minute writes. Without the top-level field, the split total is the count. After
auto-compact, Claude Code 2.1.321 copies the last assistant record into the continued
transcript with zeroed top-level counters but the original split and iterations, so
that copy counts nothing even after the original transcript is deleted. A real
response never reports zero top-level counters beside `message` iterations that
report usage, so such a record also adds no advisor entries, though its malformed
advisor iterations are still diagnosed; while the original transcript remains, its
advisor entries are counted once.

A positive message counter above the unsigned 64-bit limit is evidence of a
copy but cannot be billed. An ambiguous counter supplies no evidence. A
separate, unambiguous counter can still identify a copy, including the
other cache duration when one duration is repeated. Pricing still requires
an unambiguous split and falls back to the parent breakdown otherwise.

Run `nix build --no-link .#verify-rust` from the repository root to check
[the split](usage_wire/cache_split.rs) for every pair of counts. The one-hour
share cannot exceed the declared total, and the five-minute share accounts
for the rest. Fixture tests cover which fields supply those counts and what
happens when the total is absent.

Verus also checks [how each iteration field is recorded](usage_wire/iterations/field.rs).
The first occurrence stores its value. Every later occurrence leaves the field
marked as repeated, even if the values agree. Tests cover escaped keys, independent
counters and malformed advisors in both direct and progress records.

All reports parse direct assistant records first, then AgentProgress records under
`data.message.message`. Duplicate selection prefers main-thread usage, then the
larger token total, then the speed tier (Fast, Standard, unspecified, in that order)
and cache-write TTL detail, then the copy
that recorded a `costUSD`. The priced cost never decides, so the survivor does not
depend on `--mode` or pricing.

Explicit null values in the record fields ccusage reads (`sessionId`, `requestId`,
`version`, `costUSD`, `isApiErrorMessage`, message `id` and `model`, and usage
`speed`, `cache_read_input_tokens` and `cache_creation_input_tokens`) reject that
record quietly; so does such a null in an advisor iteration that is read. Missing
optional fields remain valid. Unread members, including `cwd`, nested tool-result
metadata and non-advisor iterations, do not impose a null contract. An advisor
iteration that cannot be decoded for other reasons produces an invalid-data diagnostic while the
parent usage and valid sibling iterations remain counted.
