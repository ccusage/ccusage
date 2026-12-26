# ccusage-effects

This private workspace crate defines the operations a caller can request
from a handler. It uses `no_std` with `alloc` and has no dependencies.
The concrete readers, files and child processes live in
[`ccusage-core`](../ccusage-core/README.md).

| Protocol                          | What Verus checks given the handler contracts                                |
| --------------------------------- | ---------------------------------------------------------------------------- |
| [Bounded input](src/bounded.rs)   | A successful frame fits the limit. Overflow and errors clear the buffer.     |
| [Publication](src/publication.rs) | A failed write or rename preserves the old destination and triggers cleanup. |
| [Pipes](src/pipe.rs)              | The handler closes input before waiting, including on a write error.         |

Compile-fail examples check that handlers with different capabilities
cannot be substituted for each other. These checks apply at the typed
interface. A caller with access to `std` can still call the OS directly.
Tests in the owning crates exercise the actual I/O.

## Build layer

The `foundation` Crane layer builds this crate alongside `ccusage-core`.
