---
name: tdd
description: Guides t-wada Red-Green-Refactor TDD for ccusage logic changes. Use when implementing a feature, writing a regression test for a bug, or refactoring Blood or TypeScript behaviour test-first.
---

# TDD

Logic changes here — bug fixes, features, refactors — follow t-wada style
Red-Green-Refactor. For unfamiliar APIs, prototypes, and data exploration,
execute-inspect-adjust first; not every probe needs a test.

The `testing` skill owns the ccusage-specific side: fixtures, adapter coverage,
pricing, model names, snapshots, and CLI output.

## Cycle

1. List behaviours in order of increasing complexity. Reproduce a bug in a focused test first.
2. **Red** — write the failing test and confirm it fails for the expected reason.
3. **Green** — write the minimum production code that passes. Fake it, make it real,
   then triangulate with more tests.
4. **Refactor** — clean up test and production code while everything stays green.
   Restructure only while green; when a test is red, fix the production code first.
5. Run the affected tests after each green and each refactor step. Full-suite runs are
   for final verification and CI.

Keep each test on one observable behavior, named after that behavior and asserted
through a public interface; never weaken a valid test to get a green build. A test
that asserts a document contains certain wording freezes text rather than proving a
contract.

Write one failing test and its minimum implementation at a time. Derive
expected values independently. Substitute only external boundaries such as
pricing fetches and agent log directories.

## Focused runs

Use the pinned dev shell for focused tests.

```sh
just blood::test-unit '<name-filter>'
node --test --test-name-pattern '<name-filter>' apps/ccusage/src/cli.test.ts
```

`just test` runs both suites. `just blood::test` runs the native CLI checks, and
`just test-node` runs the Node tests.
