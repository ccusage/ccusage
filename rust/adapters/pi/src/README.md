# pi-agent Source

Data source:

```text
${PI_AGENT_DIR:-~/.pi/agent/sessions/}
```

Commands:

```sh
ccusage pi daily
ccusage pi monthly
ccusage pi session
ccusage pi daily --json
ccusage pi daily --pi-path /path/to/sessions
ccusage pi daily --pi-agent-dir ~/.pi/agent
```

Cost rules: `--mode display` uses the `usage.cost.total` value from the session.
In the default `auto` mode, an explicit `pricingOverrides` entry for the
prefixed or bare model name recalculates cost from tokens, even when the session
contains a display cost of zero. Without an override, Auto keeps a valid stored
cost and calculates from tokens only when that cost is missing or invalid.

The default store is named `pi` and follows the same parsing and pricing rules
as configured stores. `PI_AGENT_DIR`, `--pi-path`, `pi.defaults.piPath`, and
`pi.stores[].path` name store roots directly, even when a root contains a
project directory called `sessions`. `--pi-agent-dir` and
`pi.defaults.piAgentDir` name Pi agent directories, whose store root is their
`sessions` child. Project names use the
first directory beneath the store root; files directly in the root have project
`unknown`.

Forked session files may replay the usage history of their parent. For Pi's
tree-format sessions, the parent candidate follows the root-to-leaf path ending
at the final physical entry rather than physical JSONL order; abandoned sibling
and disconnected-root branches stay counted in the parent. omp forks copy the
whole parent file instead, so the parent's physical JSONL order is also tried and
the longer matching prefix is removed. The candidate includes only raw records at
or before the child fork timestamp. The loader removes only a
leading prefix that matches that candidate,
and only when the parent file was discovered in the same store. A `parentSession`
value that matches no discovered file and holds no directory component resolves
to the session header with that `id`, which is how omp names a fork's parent; a
fixed-width `title` line before the session header does not hide the header.
Matching includes the timestamp, model, all token fields, the effective
total-token fallback, and the effective billed cost in Display or Auto mode.
omp `/tan` clones copy the parent with zero cost, so records inside their
inherited prefix match without the billed cost. The prefix ends at the header's
`inheritedThroughEntryId` entry, or, when the header has none, before the last
`tan-fork-boundary` custom entry; a header marker naming an entry the file does
not hold marks no prefix. The first mismatch and all later records remain in
the child session. Missing, malformed, self-referential, or cyclic lineage is
left unchanged so usage is not discarded speculatively.

omp forks also copy the parent's artifact directory, which holds task-subagent
and `/tan` transcripts, beside the new session, even when the fork lands in
another project. A session file nested below its project directory whose header
has an `id` is deduplicated by that `id` instead of by project, so each copied
call counts once. When the header's `parentSession` resolves to a discovered
file, the copy inside that file's artifact directory is read first and keeps
the parent's project.

With `--since`, a session file last changed more than a day before the since
date has only its header read. That keeps the lineage valid, so a recent
grandchild still drops the usage it replays from its recent parent.

pi-subagents writes derived debug transcripts under `subagent-artifacts/`
directories inside the sessions tree. Those transcripts duplicate calls already
recorded in the primary session files, so the loader skips any `.jsonl` file
with a `subagent-artifacts/` path segment. `run-*/` fresh-context child
sessions are the primary record for those children and keep counting.
