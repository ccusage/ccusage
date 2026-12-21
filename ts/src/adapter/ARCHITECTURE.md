# Agent Adapter Architecture

Agent adapters live under `apps/ccusage/src/adapter/<agent>/` and put agent-specific log handling on top of the shared ccusage reporting foundation.

The shared foundation should own terminal rendering, JSON output shape, date formatting, progress reporting, worker gating, file walking primitives, pricing fetcher lifecycle, and common aggregation helpers. Adapter code should own only the differences forced by each coding agent's data source.

## Adapter Layers

Each adapter should be organized around these layers:

1. Detect source files

   Resolve explicit CLI paths, environment variables, and default locations. This layer answers whether the agent has usable data without parsing the full dataset. Adapters may have multiple roots, such as Claude's config directories, or multiple source kinds, such as OpenCode JSON files plus SQLite databases.

2. Load files

   Walk the source directory with shared file utilities. Use shared worker gating, file-size chunking, worker spawn, and indexed result restoration when there are enough files and the bundled runtime can safely launch workers. The discovered source type does not have to be a string path; it can be a tagged union such as `{ kind: "json"; path: string } | { kind: "sqlite"; path: string }`.

3. Parse records

   Convert source records into small normalized usage events. Prefer hot-path string extraction for large JSONL logs when the format is stable enough. Use schema validation where it protects compatibility or filters messy source data, but avoid Valibot on the hot path when it is only validating fields that parser logic already checks.

4. Aggregate rows

   Aggregate normalized usage events into `AgentUsageRow` by daily, monthly, or session period. Use shared helpers such as `defineAgentLogLoader()` when the adapter can aggregate in the parent process. If an agent needs worker-side aggregation for performance, keep the result shape compatible with `AgentUsageRow`.

5. Return to parent process

   Workers should return compact parsed events or pre-aggregated rows. Parent code is responsible for stable ordering, final cost totals, and integration with all-agent output.

## File Layout

Use small files under each adapter directory:

- `index.ts` - public adapter exports and high-level wiring.
- `paths.ts` - source directory resolution and environment variables.
- `parser.ts` or `loader.ts` - file walking, JSONL/JSON/DB parsing, and worker orchestration.
- `schema.ts` - validation schemas and small source-shape helpers.
- `pricing.ts` or `pricing-macro.ts` - model aliases, provider filters, and bundled pricing.
- `types.ts` - adapter-local types.

Do not put source logic outside the ccusage adapter directories. The standalone wrapper packages have been removed, and `apps/ccusage/src/adapter/<agent>/` is the implementation home.

When migrating an existing root-level implementation into an adapter, update internal import sites to point at `adapter/<agent>/...` directly. Avoid root-level re-export shims unless the path is part of the package's declared public exports or a dedicated bundled worker entry. `apps/ccusage/src/data-loader.ts` is such an entry: it keeps the optimized Claude loader in the separate `data-loader` chunk introduced by PR #984, while source logic stays under `adapter/claude/`.

## Definition Hooks

When an adapter fits the common lifecycle, define it with hooks equivalent to:

```ts
defineAgentAdapter({
	agent,
	detect,
	discover,
	parse,
	aggregate,
});
```

The generic `Source` type should represent the agent's actual source units. For example:

- Claude can discover `{ root: string; file: string }` across multiple Claude roots.
- Codex can discover JSONL file paths under `CODEX_HOME/sessions`.
- OpenCode can discover a tagged union for SQLite DB files and JSON message files.
- Amp can discover thread JSON files.
- pi-agent can discover JSONL files under one or more session roots.

Keep the lifecycle explicit even when an adapter needs a custom fast path. The shared hooks document where file discovery, worker launch, parsing, and aggregation happen.

## Optimisation baseline

Discover files in a stable order and restore that order before resolving
duplicates, replayed sessions or equal-cost rows. Use the shared worker limits
and indexed results in `@ccusage/internal/workers`. When workers are disabled,
bound concurrent file reads with `mapWithConcurrency()`.

- Claude hands out small batches on demand for large file counts. Keep file
  indices in the results so the fastest worker cannot decide which copy wins.
- Codex balances files by size and reads plain and Zstandard rollouts through
  the same record parser. Resolve parent history before pricing child usage.
- OpenCode partitions large SQLite reads by row ID. Check the database identity
  and data version before accepting parallel results. Use the serial reader
  when a consistent snapshot cannot be established.
- Amp reads whole JSON thread files. Pi and Grok read JSONL logs.

For JSONL, `@ccusage/internal/jsonl-blocks` keeps partial records across reads.
Filter complete rows by stable markers before passing them to
`Bun.JSONL.parseChunk()`. Include escaped keys and recover valid neighbours
when a row is malformed. The selected rows are compacted in place, so a
consumer must finish with each block before the buffer is reused.

Keep worker messages compact. Aggregate rows where accounting permits it,
or transfer typed arrays and string tables where the parent needs individual
events. Share the pricing lifecycle and keep source-specific pricing rules in
the adapter.

## Testing Policy

Tests should cover behavior at the layer where the logic lives:

- Path helpers: explicit paths, environment paths, missing paths, and default fallback.
- Parsers/loaders: realistic fixture files and ignored invalid records.
- Aggregators: date/month/session grouping, token totals, models, metadata, and cost.
- CLI output: JSON assertions for structure and snapshots for human-readable tables.
- Local smoke tests: use skipped tests for real user data directories when useful, so clean CI machines do not fail.
- Terminal validation: use cmux for table layout, progress, spinner, and responsive output changes.
- Performance: compare affected agents against main or the previous release tag, and verify JSON parity for the benchmark window.

Schema-only tests are usually lower value than loader tests with realistic logs. Add schema-adjacent tests only when the schema encodes compatibility or filtering behavior not otherwise visible through parser or loader tests.
