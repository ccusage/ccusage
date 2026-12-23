# Contributing to ccusage

This guide exists to save maintainers and contributors time.

## The One Rule

**You must understand your change.** If you cannot explain what your code does and how it interacts with the rest of the project, the PR may be closed.

Using AI tools is fine. Submitting generated output that you have not reviewed and cannot explain is not.

If you use an agent, run it from the repository root so it picks up `AGENTS.md` and the repo-local skills.

## Contribution Gate

Issues and PRs from new contributors are assessed by an automated contribution gate.
Clear, actionable contributions are kept open; spam, duplicates, invalid reports, and
clearly out-of-scope work may be closed. Uncertain cases are left for maintainer review.

This gate is based on the contributor approval workflow used by [earendil-works/pi](https://github.com/earendil-works/pi).

Start with an issue before opening a PR. Keep it short, concrete, and written in your own voice.

Maintainers may approve contributors by replying on an issue:

- `lgtmi`: future issues bypass the contribution gate
- `lgtm`: future issues and PRs bypass the contribution gate

`lgtmi` does not grant rights to submit PRs. Only `lgtm` grants rights to submit PRs.

## Quality Bar For Issues

Use one of the GitHub issue templates.

- Keep it concise.
- Write in your own voice.
- State the bug or request clearly.
- Explain why it matters.
- If you want to implement the change yourself, say so.

Maintainers may reopen clear, useful issues and approve the author for future issues or PRs.

## Before Submitting a PR

Open an issue first and wait for approval with `lgtm` before submitting a PR whenever possible.
If an unapproved PR is opened, the contribution gate assesses its content rather than closing it
solely because of the author.

Before submitting a PR, run:

```bash
just install
just fmt
just typecheck
just test
```

`just install` is only needed once per checkout (and after a lockfile change);
`git wt` runs it for you when it creates a worktree.

Use the canonical `ccusage` command in docs and tests. Standalone wrapper packages such as `ccusage-codex`, `ccusage-opencode`, `ccusage-amp`, and `ccusage-pi` have been removed and should not be reintroduced.

Do not proactively create documentation files unless the change requires user-facing documentation.

## Commit and PR Titles

Commits and PR titles follow [Conventional Commits](https://www.conventionalcommits.org/). When a change
belongs to one agent, use the agent's command name as the scope, as in `fix(kimi)` or `feat(codex)`.
Use `blood` for shared native CLI changes. The [native CLI guide](blood/README.md) covers tests and profiling.

A `commit-msg` hook checks this against your staged files, and CI checks the PR title, since a squash merge
turns that title into the commit that lands on `main`.

The dev shell sets up the Git hooks as config-based hooks, which need Git 2.54 or later. Older Git skips
them without a warning, so commit with the dev shell's Git or another Git 2.54+.

## FAQ

### How does the contribution gate work?

ccusage receives agent-assisted reports and changes. Pullfrog reviews new contributions from
unapproved authors and closes only clear spam, duplicates, invalid reports, or work outside the
repository scope. Meaningful or uncertain contributions remain available for maintainers.

### Why might an issue get no reply?

Low-signal issues, unclear reports, duplicates, and issues that do not follow this guide may be closed without discussion. A reply is maintenance work too.

### Is AI-generated code banned?

No. AI assistance is allowed. The requirement is that the contributor understands the change, tests it, and can explain it in their own words.
