# Codex Data Source (Beta)

![ccusage daily report focused on Codex usage](/codex-cli.jpeg)

> ⚠️ Codex log support is experimental while the Codex CLI log format continues to evolve.

ccusage can read OpenAI Codex CLI session logs as one of its supported local data sources. Codex uses the same unified and focused report model as Claude Code, OpenCode, Amp, Droid, Codebuff, Cline, Hermes Agent, pi-agent, Goose, OpenClaw, Kilo, Kimi, Qwen, GitHub Copilot CLI, and Gemini CLI.

Codex logs store no cost, so `--mode display` shows $0. This corrects earlier versions that calculated Codex costs in Display mode; unified reports configured with `mode: "display"` also exclude that calculated share.

## Focused Views

```bash
# Daily Codex usage
ccusage codex daily

# Weekly Codex usage with a Sunday start
ccusage codex weekly --start-of-week sunday

# Monthly Codex usage
ccusage codex monthly

# Codex sessions
ccusage codex session
```

Most users can start with unified reports such as `ccusage daily`. Add the `codex` namespace only when you want to focus the same report shape on Codex usage or pass Codex-specific options such as `--speed`.

Codex weekly reports start on Monday by default. Set [`startOfWeek`](/guide/config-files#weekly-command) under `codex.commands.weekly` or pass `--start-of-week` to choose a different day.

## Statusline

`ccusage codex statusline --mcp` provides usage and estimated cost inside Codex CLI `0.171.0` and later. Enable **Custom status line** in Codex's `/experimental` menu, restart Codex, and follow the [native statusline setup](/guide/statusline#codex-native-statusline-experimental) to register and select ccusage. Its stdio MCP server is built into the Rust binary and adds no MCP SDK or runtime dependency.

`ccusage codex statusline` prints today's Codex token usage and estimated cost as one plain line, using embedded pricing by default. It reads local Codex session logs and does not need input on stdin.

```text
Codex | Today: 1,050 tokens | Est. $0.00
```

Use `--id <session-id>` to show one full session, or `--since` and `--until` to select a date range. A `since` or `until` set in a [configuration file](/guide/config-files) bounds the preview as well, so a saved window makes it report `scope` `range` by default instead of `today`. `--last` is only available for period reports. The command also supports `--timezone`, `--speed`, `--no-cost`, `--json`, `--jq`, and the [`pricingOverrides` setting](/guide/config-files#pricing-overrides). Use `--no-offline` to fetch current pricing. The JSON summary includes token totals such as `inputTokens`, `cacheReadTokens`, and `outputTokens`, plus `costUSD`, `scope` (`today`, `range`, or `session`), optional `sessionId`, and `unpricedModels` when applicable.

```bash
ccusage codex statusline
ccusage codex statusline --id <session-id>
ccusage codex statusline --since 2026-11-01 --until 2026-11-15 --timezone Europe/London
ccusage codex statusline --json --jq '.scope'
```

`--id` always includes the full session and overrides date filters, including filters in ccusage's config file. A thread UUID includes replacement rollouts created by backtracking; an explicit log ID selects that log. The native provider follows the displayed thread and shows both session and Today costs, like the Claude Code statusline.

## Data Source

The CLI reads Codex session JSONL files, both plain `.jsonl` and Zstandard-compressed `.jsonl.zst`, located under `CODEX_HOME` (defaults to `~/.codex`). `CODEX_HOME` can be one directory or a comma-separated list of directories. For each entry, ccusage discovers `sessions/` and `archived_sessions/` independently, so an entry with only `archived_sessions/` still contributes archived Codex logs. When neither directory exists, the entry is read directly as a JSONL directory, which lets saved `codex exec --json` output live beside normal Codex homes. Compression does not change a session ID. Within one directory, when a plain and a compressed copy of the same rollout both exist, the plain copy is read and the compressed one is skipped, matching Codex. If the same relative rollout path exists in both `sessions/` and `archived_sessions/` for one Codex home, the active `sessions/` copy wins regardless of encoding, so archived copies are not double counted.

```bash
CODEX_HOME="$HOME/.codex,$HOME/.codex-work,$HOME/codex-exec-logs" ccusage codex daily
```

## Report Views

| Focused view            | Description                  | See also                                |
| ----------------------- | ---------------------------- | --------------------------------------- |
| `ccusage codex daily`   | Aggregate usage by date      | [Daily Usage](/guide/daily-reports)     |
| `ccusage codex weekly`  | Aggregate usage by week      | [Weekly Usage](/guide/weekly-reports)   |
| `ccusage codex monthly` | Aggregate usage by month     | [Monthly Usage](/guide/monthly-reports) |
| `ccusage codex session` | Group usage by Codex session | [Session Usage](/guide/session-reports) |

These views support `--json`, `--compact`, `--offline`, and `--speed auto|standard|flex|fast`.

## Monthly Example

![ccusage monthly report focused on Codex usage](/codex-cli-monthly.jpeg)

## What Gets Calculated

- **Token deltas** – Reports include usage newly generated by each rollout,
  including subagent turns. Copied parent usage is counted once. ccusage finds
  copied history from the thread IDs that Codex records, or by matching the
  parent rollout. When a fork's parent rollout is missing and its thread IDs do
  not mark where copied history ends and its own usage begins, ccusage counts all
  of its usage and warns that replayed parent usage may be counted twice.
- **Automatic compaction** – Reports include recorded remote compaction usage
  when it can be matched to a compaction event and has not already been counted.
- **Per-model grouping** – Usage follows the model recorded for each turn.
  Fallback estimates are marked in JSON.

- **Cost modes** – Auto and Calculate price tokens. Codex logs contain no recorded USD cost, so Display reports $0 while retaining tokens. See [Cost Modes](/guide/cost-modes).
- **Pricing** – Rates come from LiteLLM's pricing dataset. Codex's internal review label uses the manually curated, date-based fallback timeline below and remains marked as approximate.
- **Scheduled pricing** – DeepSeek V4 Flash and Pro use each event's timestamp. Legacy rates apply before `2026-08-16T16:00:00Z`. From that instant, weekday peak windows run from 01:00 to 04:00 and 06:00 to 10:00 UTC, with the start included and the end excluded. Cache creation follows the scheduled input rate. From `2026-09-10T04:00:00Z`, the retired `deepseek-v4-flash` and `deepseek-v4-flash-vision-exp` IDs use the `deepseek-flash` rates and the same peak windows. `deepseek-v4-pro` keeps its existing rates across that cutoff. ccusage applies peak rates during these windows even on Chinese public holidays, so its estimates can exceed the vendor's charges. [DeepSeek pricing](https://api-docs.deepseek.com/quick_start/pricing/)
- **Speed pricing** uses `--speed auto` by default. For rollouts written by Codex CLI 0.144.0 and later, ccusage applies recorded `thread_settings_applied` tier changes chronologically. `priority` and legacy `fast` use Fast pricing, `ultrafast` uses Ultrafast pricing, `flex` uses Flex pricing, and `default` or `standard` uses Standard pricing. Unmarked usage falls back to `config.toml` detection. Pass `--speed standard`, `--speed flex`, or `--speed fast` to override recorded and configured tiers. Ultrafast uses the bundled model-specific rates.
- **Legacy fallback** – Early September 2025 logs that never recorded `turn_context` metadata are still included; the CLI assumes `gpt-5` for pricing so you can review the tokens even though the model tag is missing (the JSON output also marks these rows with `"isFallback": true`).
- **Cost formula** – Non-cached input uses the standard input price; cached input uses the cache-read price (falling back to the input price when missing); and output tokens are billed at the output price. All prices are per million tokens. Reasoning tokens may be shown for reference, but they are part of the output charge and are not billed separately.
- **Totals and reports** – Daily, weekly, monthly, and session views display per-model breakdowns, overall totals, and optional JSON for automation.

Reports are reconstructed from retained local logs. Missing compaction usage records cannot be recovered from their markers alone, and local totals can differ from account-wide Codex usage. Pricing aliases such as `gpt-reserve` affect cost estimates, without changing token totals or revealing an unrecorded backend model.

## Environment Variables

| Variable     | Description                                                                                                                  |
| ------------ | ---------------------------------------------------------------------------------------------------------------------------- |
| `CODEX_HOME` | Override the root directory, or comma-separated directories, containing Codex homes or saved `codex exec --json` JSONL files |
| `LOG_LEVEL`  | `0` hides aggregated warnings, progress, and table titles ([details](/guide/environment-variables#log-level))                |

If you often run reports over compressed archives, you can [enable a local index](/guide/environment-variables#ccusage-index-dir) with `CCUSAGE_INDEX_DIR`. The first run stores usage records in a private directory. Later runs can skip decompression and parsing for unchanged archives. When the parser or its model routing rules change, the next report rebuilds the affected index entries.

When Codex emits a model alias, the CLI automatically resolves it through the LiteLLM pricing data when possible. The built-in `gpt-reserve` alias is priced as `gpt-5.6-luna`. Codex logs retain `codex-auto-review` as a routing alias rather than recording its effective model, so ccusage applies a manually curated, best-effort timeline and marks the result with `"isFallback": true`. Based on OpenAI's [July 30, 2026 Auto-review migration announcement](https://community.openai.com/t/announcing-a-major-price-drop-for-5-6-terra-and-luna-and-fast-mode-for-5-6-sol/1388484), records from that date onward resolve to `gpt-5.6-luna`, while records from March 5 through July 29 resolve to `gpt-5.4`. Server-side routing or catalog overrides can still differ from this estimate.

## Speed Pricing

By default, `ccusage codex` uses `--speed auto`. Codex CLI 0.144.0 and later can persist `thread_settings_applied` events in session rollouts. ccusage associates each token event with the most recent recognized setting. `service_tier = "priority"` or legacy `"fast"` is Fast, `"ultrafast"` is Ultrafast, `"flex"` is Flex, and `"default"` or `"standard"` is Standard. This supports sessions that switch modes over time instead of applying one multiplier to the entire day or session.

Some usage remains unclassified, including older rollouts, saved headless `codex exec --json` output, startup usage before the first persisted settings event, and usage recorded with an unrecognized tier. In auto mode, each unclassified request uses the `service_tier` from the `config.toml` of the Codex home that supplied its rollout. Missing tiers and tiers without a model-specific rate use Standard pricing. Explicit `--speed standard`, `--speed flex`, and `--speed fast` override recorded and configured tiers.

When ccusage merges copies of the same request across Codex homes, a recorded tier takes precedence over the configured fallback. For unclassified copies, ccusage uses the highest pricing multiplier among the configured tiers for that model. A tier without a model-specific rate counts as Standard (1×).

Fallback detection reads the top-level `service_tier` and lets a named profile override it only when `profile = "name"` selects that profile in `config.toml`. Inactive profiles are ignored, and a selected profile without its own tier inherits the top-level setting. If Codex selected a profile through `--profile` or another configuration file, use an explicit `--speed` for unclassified usage because ccusage cannot infer that selection from `config.toml`.

Fast and Flex pricing use model-specific multipliers only when one is published. GPT-5.6 Sol, Terra, and Luna use the [documented 2× API Priority rate](https://learn.chatgpt.com/docs/agent-configuration/speed#fast-mode), and GPT-6 [Astra](https://developers.openai.com/api/docs/models/gpt-6-astra), [Sol](https://developers.openai.com/api/docs/models/gpt-6-sol), and [Luna](https://developers.openai.com/api/docs/models/gpt-6-luna), GPT-6.1 [Sol](https://developers.openai.com/api/docs/models/gpt-6.1-sol) and [Terra](https://developers.openai.com/api/docs/models/gpt-6.1-terra), GPT-6.2 [Sol](https://developers.openai.com/api/docs/models/gpt-6.2-sol) and [Astra](https://developers.openai.com/api/docs/models/gpt-6.2-astra), and GPT-6.3 [Astra](https://developers.openai.com/api/docs/models/gpt-6.3-astra) use their documented 2× Fast rates. The GPT-6.2 and GPT-6.3 rates also apply to their `-healthcare` configurations. Models listed in OpenAI's [Flex pricing table](https://developers.openai.com/api/docs/pricing) use 0.5× Standard pricing, including dated and provider-qualified names. For Ultrafast, ccusage currently covers GPT-6.1 Sol and GPT-6 Astra at the 6× Standard rates in OpenAI's Ultrafast pricing table; other models use Standard pricing for requests with a recorded Ultrafast tier. These are distinct from ChatGPT credit-consumption rates. ccusage's `costUSD` is an API-equivalent estimate, not a ChatGPT credit balance. If a recorded or explicitly forced tier lacks a model-specific rate, ccusage uses Standard pricing.

Use [`pricingOverrides`](/guide/config-files#pricing-overrides) to configure a model's `fastMultiplier` or `flexMultiplier`.

```bash
# Default: use recorded tiers, then config.toml for unmarked usage
ccusage codex daily --speed auto

# Force fast pricing
ccusage codex daily --speed fast

# Force Flex pricing
ccusage codex daily --speed flex

# Force standard pricing
ccusage codex daily --speed standard
```

## JSON Output

Codex focused views use the same JSON mode as the shared reports:

```bash
ccusage codex daily --json
ccusage codex weekly --json
ccusage codex monthly --json
ccusage codex session --json
```

Session JSON includes per-model breakdowns, cached token counts, `lastActivity`, and `isFallback` flags for events that required either the legacy `gpt-5` pricing fallback or the manually curated `codex-auto-review` timeline.

When Codex recorded a recognized service tier for at least one request, a model entry also carries `tierBreakdowns`, which splits its tokens by the recorded tier, named `standard`, `fast`, `flex`, or `ultrafast` (`default` maps to `standard` and `priority` to `fast`). In such an entry, usage without a recognized recorded tier is listed as `unknown`, even when [speed pricing](#speed-pricing) bills it at the `config.toml` tier. The breakdown never drives cost: speed pricing picks each request's tier on its own, and a tier recovered from a copy of the same request can appear in `tierBreakdowns` without changing cost. `--speed` and `--mode` change costs only, not `tierBreakdowns`. See [Codex service tiers](/guide/json-output#codex-service-tiers) for the field reference.

Have feedback or ideas? [Open an issue](https://github.com/ccusage/ccusage/issues/new) so we can improve Codex support.

## Troubleshooting

::: details Why are there no entries before September 2025?
OpenAI's Codex CLI started emitting `token_count` events in [commit 0269096](https://github.com/openai/codex/commit/0269096229e8c8bd95185173706807dc10838c7a) (2025-09-06). Earlier session logs simply don't contain token usage metrics, so `ccusage codex` has nothing to aggregate. Use later logs for reports.
:::
