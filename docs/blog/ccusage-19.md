---
title: 'How ccusage 19 brought five coding agents into one report'
description: 'In May 2026, the same daily command began answering a different question. How we combined five sources, avoided double counting and made Claude Code reports faster in TypeScript.'
date: 2026-12-27
---

# How ccusage 19 brought five coding agents into one report

_27 December 2026 · ccusage_

Imagine starting the day in Claude Code, switching to Codex for a code review and finishing in OpenCode. Until May, you needed three commands to work out what that day cost. If you ran `ccusage daily` alone, you only saw the first part.

On 17 May 2026, [ccusage 19](https://github.com/ccusage/ccusage/releases/tag/v19.0.0) changed the answer to that familiar command. The new table gave each day an **All** row, followed by a row for each agent it found. It covered Claude Code, Codex, OpenCode, Amp and pi-agent.

## One command, two questions

That default was convenient for anyone using several tools. It also meant a script could start reporting a higher total overnight. To keep answering “what did I spend on Claude Code?”, you had to name Claude explicitly.

| What to report                         | Command in v19                       |
| -------------------------------------- | ------------------------------------ |
| Daily usage across all detected agents | `ccusage daily`                      |
| Daily usage for Claude Code alone      | `ccusage claude daily`               |
| Claude Code's daily usage by model     | `ccusage claude daily --breakdown`   |
| Monthly Codex costs at the fast rate   | `ccusage codex monthly --speed fast` |

The [combined reports](https://github.com/ccusage/ccusage/pull/1000) shared a small set of options, including date ranges, time zones, offline pricing and JSON output. A project filter meant something specific to Claude Code, so it belonged under `ccusage claude`. The existing `ccusage blocks` and `ccusage statusline` shortcuts still worked.

The two views could answer different questions even about the same data. With [shared adapters](https://github.com/ccusage/ccusage/pull/1004), the combined weekly report could group daily usage from all five sources. At the time, only Claude Code and OpenCode had a [dedicated weekly command](https://github.com/ccusage/ccusage/blob/v19.0.0/apps/ccusage/src/commands/index.ts).

## What counts as one request?

Once we could read [several profiles and archives together](https://github.com/ccusage/ccusage/pull/1011), it became easier to find the same work twice. For instance, you could ask for both of your Codex profiles in one command.

```bash
CODEX_HOME="$HOME/.codex,$HOME/.codex-work" ccusage codex daily
```

Each agent left different clues about which records to count.

- A forked Codex session could carry a copy of its parent's history. [#989](https://github.com/ccusage/ccusage/pull/989) detected copies of the same token event in different files.
- OpenCode had moved to SQLite. We [read its database first](https://github.com/ccusage/ccusage/pull/982), then checked older JSON files for messages the database lacked.
- A Claude Code message could appear several times as it streamed. Some providers omitted the request ID. We [fell back to the message ID](https://github.com/ccusage/ccusage/pull/985) in that case, and [kept the record with the most tokens](https://github.com/ccusage/ccusage/blob/v19.0.0/apps/ccusage/src/adapter/claude/data-loader.ts) when copies disagreed.

Even knowing the token count left a pricing question. Codex logs didn't always say whether fast mode was on. The [new speed option](https://github.com/ccusage/ccusage/pull/996) let you state the tier explicitly. In auto mode, ccusage could consult `config.toml`. Today's setting is an imperfect guide to last month's bill.

## The second trip through the logs

One of the biggest changes was easy to miss in the new table. The [old Claude reader](https://github.com/ccusage/ccusage/blob/v18.0.11/apps/ccusage/src/data-loader.ts#L760) scanned each file for its earliest timestamp so that it could sort the files. Then it opened them again to count the tokens.

In [#984](https://github.com/ccusage/ccusage/pull/984), we stopped doing that preliminary scan. We could keep track of the record to use for each request as we went. We also reused date formatters and skipped lines that couldn't contain a usage record.

The [development measurements](https://github.com/ccusage/ccusage/commit/b5ec88bca) capture an early step. Across 3,119 Claude files, the Node.js 24.15.0 CLI went from 12.86 seconds to 5.13 seconds on average over three runs per build. That step removed the extra scan and reused formatters. Both builds were still TypeScript.

## What happened to the separate packages?

By the [v19.0.0 tag](https://github.com/ccusage/ccusage/compare/v18.0.11...v19.0.0), the old Codex, OpenCode, Amp and pi packages printed a migration message and exited with status 1. Anyone calling them from a script had to switch to `ccusage <agent> <report>`.

We also removed `--locale` and the built-in `--jq` option. You could pipe the result to jq directly.

```bash
ccusage daily --json | jq '.daily'
```

The [launcher](https://github.com/ccusage/ccusage/blob/v19.0.0/apps/ccusage/src/cli.ts) required Node.js 22 or later for the Node path and looked for Bun automatically. That arrangement lasted only a few days. [Version 20](/blog/ccusage-20) kept the commands and changed the program behind them.

For today's syntax, see [All Sources](/guide/all-reports), [Claude Code](/guide/claude/) and [Configuration Files](/guide/config-files).
