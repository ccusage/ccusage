# ccusage-adapter-common

Share adapter file discovery, parsing infrastructure, and reports here. Choose
`EntrySource` for a loader producing standard entries and `UsageSource` for a
source with its own report pipeline. Keep typed read errors up to the shared
diagnostics boundary and keep raw log values out of warnings.

## Read concurrency

The [read plan](src/parallel/readers.rs) issues `ReadWorkers` for parallel
file discovery, chunked reads, the Claude walker and OpenCode message
scans. Serial reads skip the sizing callback. Streaming discovery starts
readers as files arrive, up to the planned worker count. Even one reader
can overlap discovery. A fixed batch needs at least two workers.

For plain `.json` and `.jsonl` files, take the larger of one reader per
16 files and one per 512 KiB, rounding up within the available slots.
A small batch runs on the calling thread. If any length is unknown, or
the batch includes other formats such as compressed logs or databases
with a write-ahead log, keep the full reader budget. Use `Split::ByCount`
for indirect reads such as Droid settings that lead to larger sidecars.

Use `Split::Shared` when adjacent inputs have similar costs but the
cost varies across the batch. For example, Codex probes the first line
of each rollout to find parents. An old compressed rollout may require
decoding a whole frame. Each free reader takes the next input, and the
caller receives the results in input order.

When a batch contains only `.json` documents with known sizes, the
reader plan also divides 32 MiB by the mean file size and rounds up.
This can reduce the number of readers to eight. Smaller plans keep
their original width. This is a scheduling estimate. Uneven file
sizes, decoded values and concurrent sources can increase peak memory.
A batch that also contains line-oriented logs keeps the file budget
above.

Amp, Cline, Codebuff, Gemini and legacy OpenCode message files reuse
JSON input storage within a single chunk or serial scan. Each reader
clears its buffer after each document, including skipped documents and
failed reads, and releases allocations over 4 MiB.
The buffer belongs to the scan and expires with it. Gemini JSONL
files still use the line reader.

Each thread started through a plan consumes a separate `ReadSlot`.
Neither the plan nor its slots can be copied. Verus checks the initial
worker count, the file and document budgets, the cap for grouped files
and that issuing a slot consumes exactly one available worker. Tests check
which thread runs callbacks. The policy applies within a source.
Independent sources and the native statusline have their own scheduling.

## Opening log files

The JSON, JSONL and reverse readers check the opened handle before
reading. On Unix the open is non-blocking so a FIFO substituted after
discovery cannot stall a worker. A link to a regular source is still
valid. The same metadata supplies the read stamp or the initial length.

An adapter selects a fixed decoder or opts into `MigratingJsonl`.
Only Codex uses the latter. If opening a discovered rollout returns
`NotFound`, the reader can open its `.jsonl` or `.jsonl.zst` sibling.
Verus checks the [decoder choices](src/jsonl/encoding.rs) and when
an alternate is allowed. Fixtures cover suffix recognition, the path
actually opened and corrupt input.

## Directory traversal

The shared walker stores unfinished directories on a stack, so the depth of
the directory tree does not determine the depth of the Rust call stack.
Verus checks [the work queue](src/walk/queue.rs) used at each step. A pending
directory runs before any deferred link. Links are taken in discovery order.
Taking one item preserves the other items. The queue returns no work exactly
when both collections are empty. Fixtures test early termination by the
visitor, filesystem identity resolution, duplicate suppression and directory
entry order.

## Parent chains

[Parent traversal](src/lineage.rs) resolves each reachable node once per
call. An adapter supplies the parent relation, how to inherit a result
and how to resolve a cycle. Only the repeated suffix is a cycle. Its
descendants inherit the shared result. Recompute after changing the
relation or the set of records that count towards a result.

## SQLite readers

The shared reader opens an existing database read-only and enables
`query_only` so that statements cannot populate temporary tables either.
SQLite accepts unknown pragmas silently. Each connection must report that
the setting took effect before the adapter can prepare its queries.

Verus checks the [setup sequence and token conversion](src/sqlite/session.rs).
The setup proof assumes each successful SQLite operation fulfills its contract.
Tests against the bundled SQLite library exercise the settings and attempted
writes. SQLite still manages its own locks, WAL sidecars and temporary storage.
Adapters use trusted queries and must leave the setting enabled.

When changing SQLite compile flags, rebuild `sqlite3-src` without cached
native objects. A library built with `SQLITE_OMIT_FLAG_PRAGMAS` cannot
confirm the setting and the reader will reject it.

### Idle SQLite databases on Unix

Verus checks the [decisions and writer model](src/sqlite/settled/decision.rs)
for the lock-free `immutable=1` path. If the read passes, every page at
every instant between the initial and final file observations belongs to
one committed image. A later commit may still be in the WAL.

The proof assumes the header identifies WAL mode throughout the interval.
An initially absent or empty WAL implies a committed main file. A write to
the WAL leaves the main file alone and the WAL non-empty. It may commit an
image or not, since a large transaction can write pages there before it
commits or rolls back, and it may append or overwrite a finished WAL from
the start. While the WAL holds
frames, the main file may have any contents and any size, which covers
partial checkpoints, growth and `VACUUM`. Emptying or deleting the WAL
requires a committed main file. Replacement installs a committed image
with an empty WAL. Nothing else changes main-file contents.

The reader must know that a later write cannot use the initial file's
timestamp. For a database last modified at least five seconds ago, it
assumes any content change invalidates the initial device, inode, size,
mtime and ctime tuple.

Closing the last WAL connection often removes the sidecars just after
the checkpoint writes the database. For a more recent file on macOS,
the reader checks the open handle for APFS. A strictly later parent
directory ctime on the same device shows that the clock has advanced.
The reader samples the open file again after the directory observation,
before reading the header. An equal or future directory time, another
filesystem or a failed observation keeps the normal SQLite connection,
which may create sidecars.

This second case assumes that a subsequent write to the original file
gets a ctime at least as recent as the directory sample. A backwards
clock step can violate that assumption. Other filesystems may also
assign different timestamp resolutions to files and directories. In both
cases, once the initial tuple changes it must never reappear during the
read. The proof trusts the order and accuracy of the I/O observations
and assumes the pages come from the observed file. It does not verify
SQLite, filesystem clock behavior, network attribute caches or Windows.

Consider two committed two-page images `00` and `11`. These examples show
why the checks matter.

- In rollback mode a paused writer can leave uncommitted `10` in the main
  file with no WAL and unchanged metadata throughout the read.
- With a non-empty WAL a paused checkpoint can leave the same `10` on disk.
- Without evidence that the tick passed, a commit, checkpoint and
  truncation can fit inside one timestamp tick. Reading the first page
  before and the second after gives `01`, with equal versions and an
  empty WAL at both ends.
- Without the final version comparison the same crossing works across
  ticks. Comparing only size and times can also miss a replacement with
  a different inode and matching size and times, invalidating the claim
  that the path held one image throughout.

One empty WAL observation anywhere between matching version samples
suffices for this theorem. The version comparison at the start of
`Database::read` and the extra WAL checks catch changes early. The file
sample after the directory observation in `Database::find` confirms that
the open file still matches the version recorded before that observation.

## Build layer

Built in the `foundation` Crane layer. A change here recompiles every adapter.
