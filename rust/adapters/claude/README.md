# ccusage-adapter-claude

The Claude Code adapter: it turns the JSONL transcripts Claude Code writes per project and session
into the usage entries the reports render.

## Data source

- `~/.claude/projects/**/*.jsonl` and `~/.config/claude/projects/**/*.jsonl`

Record shapes, token mapping, and cost rules are documented in [`src/README.md`](src/README.md).

Read failures and rejected usage records produce sanitized diagnostics while readable usage is
retained. Focused loaders print the warnings after loading; unified reports return them with the
source rows. Optional missing sources, nonusage records and unsupported envelopes stay quiet.
Malformed confirmed usage is diagnosed even when the existing parser deliberately rejects it.
Existing lenient field conversions are unchanged.

Statusline reads share caller-owned diagnostics and emit warnings once after rendering.

## Repeated daily reports

On Unix, `CCUSAGE_CLAUDE_DAILY_CACHE=1 ccusage claude daily --offline`
allows the adapter to save closed days for up to five minutes. Unified
reports use the same file. An OpenCode mirror check needs current session
IDs, so it gets a full scan even on a cache hit. Weekly and
monthly reports can also reuse these daily totals when they use the same
unfiltered reader. Project, instance, date and debug filters bypass the cache.
Live pricing bypasses it too. Display mode uses costs from the transcript.

[The reader](src/daily/archive.rs) saves a prefix of complete days. If a live
file spans midnight, the reader rereads both days and every file whose
date range overlaps them. Each such file can extend the range further
back, even across unrelated sessions. Subsequent runs check each archived
file on an open handle, including stable files without usage. A new overlap
with archived dates or message IDs forces a full scan.

The cache key covers the ordered roots, executable, cost mode, price overrides,
model aliases, local day and time zone transitions since 1970. Earlier
usage bypasses reuse. The [expiry rule](src/cache/policy.rs) also rejects
clock rollback.

A private temporary file holds totals, model names, breakdowns, salted
file and ID digests and a checksum. The limit is 8 MiB. Like the statusline
index, reuse relies on the filesystem reporting changes to file metadata.
Leave the variable unset when that assumption is unsuitable.

## Date-filtered reports

Restored files can have recent usage and an old modification time. The tail
probe checks progress messages at their own timestamp and includes the record
that crosses the start of each window. If that boundary cannot be resolved
within the read budget, the report reader keeps the file.

Verus checks the [window arithmetic](src/paths/probe.rs). Extending the buffer
preserves both the original boundary and the end of the read, up to 1 MiB
plus a delimiter byte. For a valid line boundary, the next window ends where
the inspected records begin and a non-empty window makes progress. Tests
cover the file reads, newline search and usage decisions.

Within a single statusline invocation, widening the time range can bring
an older transcript back into scope. Keep the latest possible timestamp
for each linked session, including file modification times. A session
whose bound is strictly before the new cutoff stays out. Otherwise the
reader probes its files again. The final unbounded scan admits everything
still pending. Verus checks that combining two bounds yields their maximum.
The tests exercise session links and both probe locations.

## Block projections

[Block windows](src/blocks/window.rs) round the first entry down to
the hour. If that would overlap the previous usage block or put the
first entry at or beyond expiry, the block starts at the entry itself.
Given the previous expiry and a later first entry, Verus checks that
the new block starts at or after that expiry, covers its first entry
and cannot be active before the entry. The window builder rejects exactly
those endpoints that exceed the timestamp limit supplied by Jiff.
It also checks that only a pause longer than the duration produces a gap.

[Block forecasts](src/blocks/projection/counts.rs) round the remaining
time to whole minutes, apply the observed token rate as an exact ratio
and round half tokens up. Three tokens in 104 seconds with 13 minutes
remaining give 25.5 tokens, rounded to 26. A limit of 25 is exceeded.

Verus checks integer rounding, saturation and the strict thresholds
for a warning (above 80%) and an overrun (above 100%). Currency amounts
and displayed percentages still use floating point.

## Statusline cache

Run `nix build --no-link .#verify-rust` from the repository root to verify
when [`decide`](src/commands/statusline/cache/decision.rs) returns `Reuse`,
`Refresh` or `CheckOwner(pid)`. The proof covers exact expiry and a clock
moving backwards. A busy writer waives only the upper age limit. A cache
entry dated in the future, a changed transcript or missing output always
requires a refresh. Only expired, non-empty output with an unchanged
transcript, an update in progress and a recorded PID can trigger
`CheckOwner`. The caller checks the path and file identity, reads the clock
and probes the process.

[Adapter tests](src/commands/statusline/tests.rs) cover the caller's process
checks. On `CheckOwner`, a live updater permits reuse of compatible history.
[CLI tests](../../crates/ccusage/tests/claude_cli.rs) cover cache file access.
With `--no-cache`, the command skips the cache file but can still read the
transcript to render the statusline.

The cache stores the session and daily costs, active block and any context
read from the transcript. Each invocation renders the current hook's model
and effort and recalculates the remaining block time. The session cost
comes from the hook (`--cost-source cc`), the local report (`ccusage`) or
both (`both`). The default (`auto`) prefers the hook's cost when present.
The CLI prefers the hook's `context_window` and falls back to the
transcript context when the hook omits it.

A change to the session, data roots, local day, cost mode, offline setting,
pricing overrides or required history invalidates the entry. A block expires
at its end time. Older entries without history refresh once.

The CLI checks the transcript path, file length and modification time at
the precision reported by the filesystem. On Unix it also checks the device,
inode and change time. On Windows it checks the creation time. A rewrite that
preserves every checked field can leave the rendered totals unchanged until
the next refresh. Changes in other transcripts can also take until then to
appear.

Verus checks that a session name is non-empty and contains no path separator,
colon or ASCII control character before the CLI appends the file extension.
Windows also skips reserved device names. On Unix the CLI uses a separate,
owner-only directory when a legacy cache directory is writable by others
or belongs to another user. Existing entries in a shared directory are
never read or deleted.
It rejects symbolic links at the cache directory and entry. On Windows it
opens the final cache or lock component without following reparse points
and rejects reparse points on the opened handle. The temporary directory
and its parent directories must remain trusted throughout the operation.

The CLI reads at most 1 MiB plus one byte to detect an oversized entry.
A successful refresh can repair that entry. If the new entry is too large,
the CLI still renders the statusline and leaves the file untouched.

A separate writer lock survives replacement of the cache entry. On Unix a
contending reader can reuse compatible history for the same transcript. If a
Windows lock prevents reading that entry, the CLI renders without waiting.
The writer checks for changes under the lock. The lock fixes the path
for publication, so a replacement only needs the bytes for that entry.
Renaming a complete sibling file keeps the previous entry intact if a
refresh is interrupted. Older versions can still race during upgrades. If the
cache cannot be written, `--debug` reports the failure and rendering continues.

### Refreshing a changed transcript

On Unix, a cached statusline can skip unrelated historical transcripts
when the active transcript changes. The first scan follows the usual
session or time window rules. Later refreshes still discover files, check
metadata on open handles and read the active transcript, including its
earlier turns. If the index might contain the resumed session's path ID
or recorded ID, the CLI scans the full history to calculate the session
cost. It keeps those matching files out of the rebuilt index, so later
refreshes can skip unrelated history.

Each set of Claude roots has a private, checksummed index of at most 8 MiB.
It holds timestamps, a random salt and digests of file identities and
deduplication keys. It stores no paths, message text, raw IDs or prices.
A match on a short key can only trigger a full scan. The index expires
after five minutes, at a change of local day or when the executable
changes. Refreshes never extend the index's deadline. The rendered totals
still use `--refresh-interval`. Use `--no-cache` to bypass all cache files.
`--debug` and a zero refresh interval bypass the index.

A file qualifies only after a complete read, at least a minute after its
last change. All its usage must precede both local midnight and the start of
the last five hours. Every refresh checks the path, project root, device, inode,
length, modification time and change time again. On a filesystem that
preserves all these fields across a rewrite, the index can reuse the old
file identity until it expires. A possible overlap with the session, a
message or the active block requires the ordinary scan.
An earlier turn can share an expired block with an archived file when
there is a gap of more than five hours before the first possible start of
the active block. The check includes turns from every live transcript.
An unreadable or damaged index is a cache miss.

When the hook supplies the session cost, the CLI calculates today's cost
before widening the block search. Only files read in full can enter the
index, so warming it never forces a wider scan. Any remaining file that
might be pruned from that first window triggers the ordinary search.
The ordinary search also prunes by modification time and timestamps
near the end of a file, even with `--no-cache`. A recent entry inserted
before an old tail can be missed if the modification time stays old.

Verus checks the [time bound](src/cache/policy.rs)
on the latest possible end of an archived block and the index age check.
[Tests](src/commands/statusline/archive/tests.rs)
compare the resulting session, day and block totals with a full scan and
exercise file replacement, duplicate requests and cache expiry.

## Build layer

Built in the `adapters` Crane artifact layer.
