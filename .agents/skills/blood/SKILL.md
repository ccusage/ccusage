---
name: blood
description: Guides ccusage native CLI and adapter changes, Blood effect boundaries and pricing data.
paths:
  - 'blood/**'
  - 'package.nix'
---

# ccusage Blood

Follow [the adapter rules](../../../blood/AGENTS.md) and
[native package guide](../../../blood/README.md). Preserve the public command,
JSON and table contracts, date windows, pricing and source discovery. Use the
requested tag or commit as the oracle for compatibility comparisons.

Keep external I/O at effect boundaries. Preserve narrow effect rows on parsing,
pricing and aggregation. Keep the parser control interchangeable with the
production scanner. Verify accounting invariants with executable model checks
and a failing mutation.

Keep catalogue filtering at build time. Do not hand-edit generated Blood code.
Keep the bundled speed overrides under `blood/prices/` distinct from live
snapshots. Use `testing` for fixtures, `profile` for performance and
`development` for workspace checks.
