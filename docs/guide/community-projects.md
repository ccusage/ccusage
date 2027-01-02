# Community Projects

Community projects built around ccusage, Claude Code usage tracking, or related workflows.

These projects are maintained independently and are not affiliated with the ccusage project or ryoppippi.

## Desktop Applications

- [claude-usage-tracker-for-mac](https://github.com/penicillin0/claude-usage-tracker-for-mac) - macOS menu bar app for tracking Claude usage
- [ClaudeCode_Dashboard](https://github.com/m-sigepon/ClaudeCode_Dashboard) - Web dashboard with charts and visualizations
- [Ccusage App](https://github.com/EthanBarlo/ccusage-app) - Native application to display ccusage data in graphs and visualizations
- [CCOwl](https://github.com/sivchari/ccowl) - A cross-platform status bar application that monitors Claude Code usage in real-time.
- [ccx](https://github.com/aaronwong1999/ccx) - macOS menu bar app that continues a Claude Code session in Codex (and back) with its full context; reads `ccusage blocks --json` to warn when the current 5-hour block is on pace to pass your largest one
- [Token Usage](https://github.com/nanami-he/token-usage) - Native macOS app that shows ccusage token usage across multiple computers over SSH, with usage by month, model, and session

## Extensions & Integrations

- [ccusage Raycast Extension](https://www.raycast.com/nyatinte/ccusage) - Raycast integration for quick usage checks
- [ccusage.nvim](https://github.com/S1M0N38/ccusage.nvim) - Track Claude Code usage in Neovim

## CLI Utilities

- [scx](https://github.com/yamamuteki/scx) - Convert ccusage USD output from stdin into a local currency
- [cachemiss](https://github.com/CedricConday/cachemiss) - Lists every prompt-cache rebuild in your Claude Code transcripts with its reason (from `message.diagnostics.cache_miss_reason` when the field is present, otherwise inferred and marked as such), the tokens rewritten, and the write premium over a cache read, per session, agent, and model
- [ccusage-recap](https://github.com/drugoi/ccusage-recap) - Unofficial CLI (`npx ccusage-recap`) that replays a year of coding-agent activity day by day as a terminal animation and ends with a shareable summary card; also supports `--static`, `--json`, and `--stdin`

## Web Applications

- [Straude](https://straude.com) - Strava-style Claude Code telemetry for logging usage, tracking spend, and comparing pace
- [viberank](https://viberank.app) - A community-driven leaderboard for Claude Code usage. ([GitHub](https://github.com/sculptdotfun/viberank))
- [CCWarriors](https://ccwarriors.xyz) - Live leaderboard of AI coding spend across Claude Code, Codex, Gemini, and other ccusage-readable agents, with per-tool filters and real-time updates. ([GitHub](https://github.com/distroinfinity/ccwarriors))
- [Token Battle](https://tokenbattle.vercel.app) - AI coding cost leaderboard for comparing monthly ccusage exports from Claude Code, Codex CLI, and Gemini CLI, with dashboard uploads, public rankings, and shareable profiles.
- [TokenNations](https://tokennations.app) - Country-vs-country leaderboard for AI coding usage. The CLI reads Claude Code, Codex, Gemini CLI, and other ccusage-readable agents locally and syncs only token counts.

## Contributing

If you've built something that uses ccusage, please feel free to open a pull request to add it to this list!
