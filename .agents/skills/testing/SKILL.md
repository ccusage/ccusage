---
name: testing
description: Guides Blood, CLI and Node tests, synthetic fixtures, pricing and output snapshots.
---

# ccusage Testing

The `tdd` skill owns the Red-Green-Refactor loop and the focused runner commands.

- Prefer behavior-focused tests over schema-shape tests, unless schema normalization
  itself is the behavior under test.
- Branching behavior belongs in separate tests or table-driven cases rather than an
  `if` inside a test body.
- Isolate the home and data directories of every integration test.

## Native CLI

Keep focused tests in the owning Blood module or its sibling `*_tests.blood`.
Read [CLI tests](references/native.md) for fixtures, snapshots and model pricing.

## Node

Read [Node tests](references/node-test.md) for launcher and JS tooling tests.
Test CLI behaviour through the native executable.

## Telemetry Worker

`telemetry/` tests run with Vitest, never `node:test`. Write them in-source in an
`if (import.meta.vitest)` block of the module they cover, using the Vitest globals,
with no separate `*.test.ts` files. Keep tests out of `routes/` and `pages/`: put the
handler in `src/` and re-export it from the route file. Write test values inline
instead of building them with helper functions.
