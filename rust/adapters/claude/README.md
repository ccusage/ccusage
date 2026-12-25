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

Run `nix build --no-link .#verify-rust` from the repository root to verify
when [`decide`](src/commands/statusline/cache/decision.rs) returns `Reuse`,
`Refresh` or `CheckOwner(pid)`. The proof covers exact expiry and a clock
moving backwards. Only stale, non-empty output with an update in progress
and a recorded PID can trigger `CheckOwner`. This Rust `const fn` cannot
read the clock or probe a process itself.

[Adapter tests](src/commands/statusline/tests.rs) cover the caller's process
checks. On `CheckOwner`, the caller reuses the output if the updater is alive.
[CLI tests](../../crates/ccusage/tests/claude_cli.rs) cover cache file access.
With `--no-cache`, the command skips the cache file but can still read the
transcript to render the statusline.

On a cache miss, only the process holding the file lock can update the
entry. Other processes can render without waiting. The cached output keeps
its original transcript timestamp until the new output is ready. If the
cache cannot be written, `--debug` reports the failure and rendering continues.

## Build layer

Built in the `adapters` Crane artifact layer.
