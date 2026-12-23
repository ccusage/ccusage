# AGENTS.md

## Repository Shape

The production CLI is written in Blood. Keep each agent's loader and parser in
`blood/<agent>.blood` or its related modules. Shared discovery, diagnostics, pricing,
aggregation and rendering belong in the shared modules in `blood/`. Keep adapter logic
out of the npm package in `apps/ccusage`.

`telemetry/` collects daily usage pings from `blood/telemetry.blood`. Regenerate
the Worker schema with `just telemetry::generate-schema` when the payload changes.

Read the nearest `AGENTS.md` before editing:

- `apps/ccusage/AGENTS.md` - published npm package
- `blood/AGENTS.md` - CLI and adapters
- `docs/AGENTS.md` - VitePress documentation site

## Credit

When a change reuses someone else's commit, branch, fork, or PR, including one
linked from an issue, credit them with a `Co-authored-by:` trailer as the
`commit` skill describes.
