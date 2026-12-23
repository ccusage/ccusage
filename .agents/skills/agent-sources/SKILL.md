---
name: agent-sources
description: Guides ccusage agent source formats. Use when checking where an agent stores its logs, how raw records map to tokens and models, how precomputed costs interact with cost modes, or which reports an agent supports.
---

# ccusage Agent Sources

Follow `blood/AGENTS.md` for adapter boundaries and test coverage. Check the
corresponding guide and the agent's module under `blood/` against the fixtures
in `tests/cli/`. Preserve source-specific stored cost, reasoning and residual
token policies. Apply the shared cost modes in `docs/guide/cost-modes.md` and
`blood/cost.blood` wherever those policies permit.

Keep supported reports in sync with `blood/cli-commands.json`, option parsing
and the generated help. Do not inspect real agent histories for examples.
