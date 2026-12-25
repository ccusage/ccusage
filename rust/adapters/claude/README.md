# ccusage-adapter-claude

The Claude Code adapter: it turns the JSONL transcripts Claude Code writes per project and session
into the usage entries the reports render.

## Data source

- `~/.claude/projects/**/*.jsonl` and `~/.config/claude/projects/**/*.jsonl`

Record shapes, token mapping, and cost rules are documented in [`src/README.md`](src/README.md).

Read failures and rejected usage records produce sanitized diagnostics while readable usage is
retained. Focused loaders print the warnings after loading; unified reports return them with the
source rows. Optional missing sources, nonusage records and unsupported envelopes stay quiet.
Malformed confirmed usage is diagnosed even when the existing parser deliberately rejects it.
Existing lenient field conversions are unchanged.

Statusline reads share caller-owned diagnostics and emit warnings once after rendering.

## Statusline cache

The [cache decision](src/commands/statusline/cache/decision.rs) takes the timestamps,
transcript change and updater state as values. It can ask the caller to reuse the
output, refresh it or check a specific process. Only stale, non-empty output with
an updater and a recorded PID can request a process check. The caller uses that
output only if the process is alive.

Run `nix build --no-link .#verify-rust` from the repository root to verify these
conditions, including exact expiry and a clock moving backwards. The decision is
a Rust `const fn`. It cannot read the clock or call the process probe itself.
With `--no-cache`, the command gets no cache file handle. Rendering can still read
the transcript.

## Build layer

Built in the `adapters` Crane artifact layer.
