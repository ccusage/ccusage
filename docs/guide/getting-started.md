# Getting Started

Welcome to ccusage! This guide will help you get up and running with analyzing your coding (agent) CLI usage data.

## Prerequisites

- At least one supported coding CLI installed and used
- Bun 1.3+ recommended for direct execution

## Quick Start

The fastest way to try ccusage is to run it directly without installation:

::: code-group

```bash [bunx (Recommended)]
bunx ccusage
```

```bash [Nix]
nix run github:ccusage/ccusage -- daily
```

```bash [npx]
npx ccusage@latest
```

```bash [pnpm]
pnpm dlx ccusage
```

```bash [pkg.pr.new preview]
bunx -p https://pkg.pr.new/ccusage@<pr-number-or-commit-sha> ccusage --offline
```

:::

This will show your daily usage report for all detected supported coding CLIs by default.

::: tip Runtime
For frequent runs, try [`bunx --bun ccusage daily`](https://bun.com/docs/pm/bunx) to start the native CLI without launching Node.js. Bun can reuse a local or cached copy. Use `bunx --bun ccusage@latest daily` to request the registry’s `latest` tag.
Put `--bun` before `ccusage` so Bun handles the flag. This also works for [statusline hooks](./statusline.md#setup).
:::

Use a data source namespace when you want the same report focused on one source:

```bash
ccusage claude daily
ccusage codex daily
ccusage opencode weekly
ccusage amp session
ccusage pi monthly
ccusage cline daily
ccusage kilo daily
ccusage kimi daily
ccusage qwen daily
ccusage dsh daily
```

## Your First Report

When you run ccusage for the first time, you'll see a title box naming the detected sources, then a table of usage by date. Each date has an `All` row followed by one row per source. This excerpt of the table, taken from the test fixtures, keeps one date and the Total row:

```text
┌────────────┬──────────────────────┬───────────────────────────┬────────────┬───────────┬───────────────┬─────────────┬───────────────┬─────────────┐
│ Date       │ Agent                │ Models                    │      Input │    Output │  Cache Create │  Cache Read │  Total Tokens │  Cost (USD) │
├────────────┼──────────────────────┼───────────────────────────┼────────────┼───────────┼───────────────┼─────────────┼───────────────┼─────────────┤
│ 2026-04-21 │ All                  │                           │      1,000 │       500 │             0 │       2,000 │         3,500 │       $0.00 │
├────────────┼──────────────────────┼───────────────────────────┼────────────┼───────────┼───────────────┼─────────────┼───────────────┼─────────────┤
│            │ - Kimi               │ - kimi-for-coding         │      1,000 │       500 │             0 │       2,000 │         3,500 │       $0.00 │
├────────────┼──────────────────────┼───────────────────────────┼────────────┼───────────┼───────────────┼─────────────┼───────────────┼─────────────┤
│ Total      │                      │                           │  1,347,424 │    58,720 │        17,765 │   1,309,967 │     2,737,293 │      $28.15 │
└────────────┴──────────────────────┴───────────────────────────┴────────────┴───────────┴───────────────┴─────────────┴───────────────┴─────────────┘
```

## Understanding the Output

### Columns Explained

- **Date**: The date when an agent was used
- **Agent**: The coding CLI that generated the usage
- **Models**: Which models were used
- **Input**: Number of input tokens sent to the agent/model
- **Output**: Number of output tokens received from the agent/model
- **Cost (USD)**: Estimated cost based on model pricing

### Cache Tokens

The cache columns and Total Tokens are dropped in the compact layout that narrow terminals and `--compact` use:

- **Cache Create**: Tokens used to create cache entries
- **Cache Read**: Tokens read from cache (typically cheaper)
- **Total Tokens**: Input, output, cache tokens, and any extra tokens reported separately by the source, such as reasoning tokens

## Next Steps

Now that you have your first unified view, explore these features:

1. **[All Sources (Default)](/guide/all-reports)** - Understand the default unified behavior
2. **[Weekly Usage](/guide/weekly-reports)** - Track usage patterns by week
3. **[Monthly Usage](/guide/monthly-reports)** - See usage aggregated by month
4. **[Session Usage](/guide/session-reports)** - Analyze individual conversations
5. **[Configuration](/guide/configuration)** - Customize ccusage behavior
6. **[Claude Code](/guide/claude/)** - Claude Code-specific setup and features
7. **[Cline](/guide/cline/)** - Cline extension and CLI data locations
8. **[DeepSeek Harness](/guide/dsh/)** - DeepSeek Harness session log locations

## Common Use Cases

### Monitor Daily Usage

```bash
ccusage daily --since 2026-05-01 --until 2026-05-16
```

### Focus on One Source

```bash
ccusage codex daily
ccusage claude monthly
ccusage zcode daily
```

### Use Source-Specific Options

```bash
ccusage claude daily --mode display
ccusage codex daily --speed fast
ccusage opencode weekly
ccusage cline weekly
```

### Analyze Sessions

```bash
ccusage session
```

### Export for Analysis

```bash
ccusage monthly --json > usage-data.json
```

### Claude Code Features

See [Claude Code](/guide/claude/) for Claude-specific features such as blocks and statusline integration.

## Colors

ccusage automatically colors the output based on the terminal's capabilities. If you want to disable colors, you can use the `--no-color` flag. Or you can use the `--color` flag to force colors on.

## Automatic Table Adjustment

ccusage automatically adjusts its table layout based on terminal width:

- **Wide terminals (≥100 characters)**: Full table with all columns including cache metrics, model names, and detailed breakdowns
- **Narrow terminals (<100 characters)**: Compact view with essential columns only (Date, Models, Input, Output, Cost)

The layout adjusts automatically based on your terminal width - no configuration needed. If you're in compact mode and want to see the full data, simply expand your terminal window.

## Troubleshooting

### No Data Found

If ccusage shows no data, check:

1. **A supported coding CLI is installed and used** - ccusage reads from local usage files
2. **Data directory exists** - Common locations:
   - Claude Code: `~/.config/claude/projects/` or `~/.claude/projects/`
   - Codex: `${CODEX_HOME:-~/.codex}`
   - OpenCode: `${OPENCODE_DATA_DIR-${XDG_DATA_HOME:-$HOME/.local/share}/opencode}` (the fallback applies only when `OPENCODE_DATA_DIR` is unset)
   - Amp: `${AMP_DATA_DIR:-~/.local/share/amp}`
   - Droid: `${DROID_SESSIONS_DIR:-~/.factory/sessions}`
   - Codebuff: `${CODEBUFF_DATA_DIR:-~/.config/manicode}`
   - Cline: `~/.cline/data/sessions/` and editor `globalStorage/saoudrizwan.claude-dev/tasks/`
   - Hermes Agent: `${HERMES_HOME:-~/.hermes}/state.db`
   - pi-agent: `${PI_AGENT_DIR:-~/.pi/agent/sessions}`
   - Goose: standard Goose data roots or `GOOSE_PATH_ROOT`
   - Kilo: `${KILO_DATA_DIR:-~/.local/share/kilo}`
   - Kimi: `${KIMI_DATA_DIR:-~/.kimi}` (also scans `~/.kimi-code`)
   - OpenClaw: `${OPENCLAW_DIR:-~/.openclaw}` (also scans `~/.clawdbot`, `~/.moltbot`, `~/.moldbot`)
   - Qwen: `${QWEN_DATA_DIR:-~/.qwen}`
   - GitHub Copilot CLI: `${COPILOT_HOME:-~/.copilot}/session-state/*/events.jsonl`, `${COPILOT_HOME:-~/.copilot}/otel/**/*.jsonl`, or the single file specified by `COPILOT_OTEL_FILE_EXPORTER_PATH`
   - Antigravity: `ANTIGRAVITY_DATA_DIR` or the [Antigravity, Orca, and T3 Code roots](/guide/antigravity/#data-source)
   - Grok Build CLI: `${GROK_HOME:-~/.grok}`
   - ZCode: `${ZCODE_HOME:-~/.zcode}/cli/db/db.sqlite`
   - DeepSeek Harness: `${DSH_HOME:-~/.dsh}/sessions/`

### Custom Data Directory

If your agent data is in a custom location, set the matching environment variable:

```bash
export CLAUDE_CONFIG_DIR="/path/to/your/claude/data"
export CODEX_HOME="/path/to/codex"
export OPENCODE_DATA_DIR="/path/to/opencode"
export AMP_DATA_DIR="/path/to/amp"
export DROID_SESSIONS_DIR="/path/to/factory/sessions"
export CODEBUFF_DATA_DIR="/path/to/manicode"
export CLINE_DATA_DIR="/path/to/cline,/path/to/Code/User/globalStorage/saoudrizwan.claude-dev"
export HERMES_HOME="/path/to/hermes"
export PI_AGENT_DIR="/path/to/pi/sessions"
export GOOSE_PATH_ROOT="/path/to/goose"
export OPENCLAW_DIR="/path/to/openclaw"
export KILO_DATA_DIR="/path/to/kilo"
export KIMI_DATA_DIR="/path/to/kimi"
export QWEN_DATA_DIR="/path/to/qwen"
export COPILOT_HOME="/path/to/copilot"
export ANTIGRAVITY_DATA_DIR="/path/to/antigravity"
export COPILOT_OTEL_FILE_EXPORTER_PATH="/path/to/copilot-otel.jsonl"
export GROK_HOME="/path/to/grok-home"
export ZCODE_HOME="/path/to/zcode-home"
export DSH_HOME="/path/to/dsh-home"
```

Directory variables can contain comma-separated directories, except `COPILOT_HOME` and `GROK_HOME`, which take a single root. `COPILOT_OTEL_FILE_EXPORTER_PATH` points to one JSONL file, and `ZCODE_HOME` and `DSH_HOME` support multiple roots and deduplicate them:

```bash
export CODEX_HOME="/path/to/codex,/archive/codex,/path/to/codex-exec-jsonl"
export OPENCODE_DATA_DIR="/path/to/opencode,/archive/opencode"
export AMP_DATA_DIR="/path/to/amp,/archive/amp"
export DROID_SESSIONS_DIR="/path/to/factory/sessions,/archive/factory/sessions"
export CODEBUFF_DATA_DIR="/path/to/manicode,/archive/manicode"
export CLINE_DATA_DIR="/path/to/cline,/archive/cline"
export HERMES_HOME="/path/to/hermes,/archive/hermes"
export PI_AGENT_DIR="/path/to/pi/sessions,/archive/pi/sessions"
export GOOSE_PATH_ROOT="/path/to/goose,/archive/goose"
export OPENCLAW_DIR="/path/to/openclaw,/archive/openclaw"
export KILO_DATA_DIR="/path/to/kilo,/archive/kilo"
export KIMI_DATA_DIR="/path/to/kimi,/archive/kimi"
export QWEN_DATA_DIR="/path/to/qwen,/archive/qwen"
export ANTIGRAVITY_DATA_DIR="/path/to/antigravity,/archive/antigravity"
export ZCODE_HOME="/path/to/zcode,/archive/zcode"
export DSH_HOME="/path/to/dsh,/archive/dsh"
```

## Getting Help

- Use `ccusage --help` for command options
- Visit our [GitHub repository](https://github.com/ccusage/ccusage) for issues
- Use [JSON Output](/guide/json-output) for programmatic usage
