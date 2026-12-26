# ccusage-terminal

Terminal rendering shared by the reports. Adapters use the `ccusage-core`
re-exports.

## Checking table width budgets

Verus checks the entire [budget.rs](src/table/budget.rs) module (all 13
obligations, including helper lemmas and recursive specification termination)
via `nix build --no-link .#verify-rust`. `expansion_limit` proves date
compaction caps only the first primary column at `first_column_min` while
preserving `natural_width` for other columns such as `Models`. `required_width`
checks saturating border-and-column width accounting. `distribute_spare_width`
proves that no column shrinks, columns starting at or below their limit stay at
or below it, columns already above their limit stay unchanged, and total width
grows by exactly `min(spare, total_headroom)`. Terminal fit still depends on
the caller's spare calculation and stacked fallback, and round-robin fairness
is not part of the proof.

## Build layer

Built in the `foundation` Crane layer. A change here recompiles every adapter.
