# ccusage-terminal

Terminal rendering shared by the reports. Adapters use the `ccusage-core`
re-exports.

## Checking table width budgets

Verus checks the width budget helpers in [budget.rs](src/table/budget.rs) via
`nix build --no-link .#verify-rust`. `expansion_limit` proves date compaction
caps only the primary column while preserving natural width limits for other
columns such as `Models`. `required_width` checks saturating border-and-column
width accounting, and `distribute_spare_width` proves round-robin spare
allocation never shrinks any column, never exceeds any column's limit, and
allocates `min(spare, total_headroom)` cells exactly without overflowing the
terminal width.

## Build layer

Built in the `foundation` Crane layer. A change here recompiles every adapter.
