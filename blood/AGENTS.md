# AGENTS.md - Agent Source Architecture

Follow the CLI module boundaries in [README.md](README.md).

- Keep loader code with its adapter and import shared behaviour from the common modules.
- Detection short-circuits as soon as one usable source file is found.
- Cover path discovery, parser behaviour, aggregation totals, and legacy compatibility with
  fixture-backed Blood tests, plus CLI JSON assertions and table snapshots for every affected report
  mode. Use isolated generated histories for local smoke tests.
- A new agent guide lands with its README usage examples, docs guide, related-guide links, and
  VitePress navigation in the same change unless the user scopes documentation out; use the `docs`
  skill to find every entrypoint that lists supported agents.
- Table layout, progress, or spinner changes get verified with `cmux-debug`; performance-sensitive
  changes get a `profile` comparison against main or the previous tag, recording whether JSON output
  still matches over the comparison window.
