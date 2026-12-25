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

Verus checks the permission and worker counts, including the cap for
grouped files. Tests check which thread runs callbacks. The policy
applies within a source. Independent sources and the native statusline
have their own scheduling.

## Opening JSONL files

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

## Build layer

Built in the `foundation` Crane layer. A change here recompiles every adapter.
