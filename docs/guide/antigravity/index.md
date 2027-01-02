# Antigravity Data Source

ccusage reads Antigravity's local SQLite conversation databases as a standalone
source. It uses the `antigravity` namespace, so Antigravity rows remain
separate from Gemini CLI rows in focused and unified reports.

## Focused Views

```bash
# Daily Antigravity usage
ccusage antigravity daily

# Weekly Antigravity usage
ccusage antigravity weekly

# Monthly Antigravity usage
ccusage antigravity monthly

# Antigravity sessions
ccusage antigravity session
```

These views support the shared report options, including `--json`,
`--breakdown`, `--mode`, `--offline`, `--since`, and `--until`.

## Data Source

By default, ccusage scans these local conversation roots:

- `~/.gemini/antigravity/conversations/`
- `~/.gemini/antigravity-cli/conversations/`
- `~/.gemini/antigravity-ide/conversations/`
- `~/.gemini/antigravity-backup/conversations/`
- `~/.gemini/antigravity-acp/conversations/`
- `~/.config/antigravity/conversations/`, plus
  `$XDG_CONFIG_HOME/antigravity/conversations/` when `XDG_CONFIG_HOME` is non-empty

ccusage also scans the Antigravity conversation directories that other apps
keep for each agent they run, where `*` matches every subdirectory:

- Orca: `agy-sessions/*/conversations/` in `~/Library/Application Support/orca/`
  (macOS), `${XDG_CONFIG_HOME:-~/.config}/orca/` (Linux), `%APPDATA%\orca\`
  (Windows), and `$ORCA_USER_DATA_PATH` when set, plus
  `~/.gemini/sessions/*/conversations/`, where Orca on Windows keeps agents
  when its data folder is on another drive.
- T3 Code: `userdata/providers/antigravity/*/antigravity-acp/conversations/`
  and `dev/providers/antigravity/*/antigravity-acp/conversations/` in `~/.t3/`
  and `$T3CODE_HOME` when set.

On Windows, the Orca `~/.gemini/sessions/` and T3 Code `~/.t3/` roots are
under `%USERPROFILE%`, where both apps write, even when a shell such as Git
Bash sets a different `HOME`. `~/.config/antigravity/conversations/` is read
under both `HOME` and `%USERPROFILE%`, the latter being where T3 Code looks for
it. A `T3CODE_HOME` of `~`, or one starting with `~/` or `~\`, is resolved
against `%USERPROFILE%` too, as T3 Code does.

A conversation directory reached through several roots, for example through a
symbolic link, is read once. A non-empty `ANTIGRAVITY_DATA_DIR` replaces all
of these default roots.

Each root is independent from Gemini CLI discovery. To use one or more custom
roots, set `ANTIGRAVITY_DATA_DIR` to comma-separated directories. A configured
directory can be either an Antigravity data root containing `conversations/` or
the conversation directory itself:

```bash
ANTIGRAVITY_DATA_DIR="$HOME/.gemini/antigravity-cli,/backup/antigravity" \
  ccusage antigravity daily
```

ccusage opens `.db` files read-only. Empty databases are listed with
`--debug`. Unreadable databases produce a filename warning while other readable
databases still contribute usage.

## What Gets Calculated

- **Input tokens** - The fresh-input bucket is reported independently.
- **Cache writes and reads** - Both cache buckets remain separate from uncached input.
- **Output and reasoning** - Total output is split into visible output and
  thinking/reasoning tokens.
- **Model names** - Antigravity display names and known internal aliases are
  normalized to stable model IDs. Effort variants remain visible; for example,
  Gemini 3.8 Flash High is reported as `gemini-3.8-flash-high`.
- **Costs** - `calculate` and `auto` use the pricing catalog when a
  matching model is available. Effort variants use their base model's pricing
  when the catalog does not list a separate variant. When a Gemini 3.6, 3.7, or
  3.8 Flash effort variant falls back this way, direct Gemini API requests use
  Google's price on the date of the request. Requests recorded as Vertex AI
  still prefer a Vertex AI listing when one is available. A `-thinking` ID that the
  catalog does not list uses its base model's rate. For families that bill
  thinking at the base rate, such as Gemini and Claude, that is a regular
  match; for any other family the base rate is an
  [estimate](/guide/json-output#estimated-prices).
  Use `--offline` to avoid a pricing refresh.

Continuation rows without a model inherit the most recently observed model in the same database. Reports include recorded retry usage and match duplicates by response ID, provider-assigned message ID, or message ID.

### Estimated Gemini prices

Some Antigravity IDs have no separate price in the catalogue. When no
specific rate is available, ccusage keeps the reported ID and estimates the
cost using the following base rates.

| Reported ID                                                                                                         | Base rate           |
| ------------------------------------------------------------------------------------------------------------------- | ------------------- |
| `gemini-4-hydrogen-tiered-high`, `gemini-4-hydrogen-tiered-xhigh`, `gemini-4-hydrogen-r`, `gemini-flash-worker-agy` | `gemini-4-hydrogen` |
| `gemini-4-neon-c`, `gemini-neon`, `gemini-pro-orchestrator-neon`, `model_placeholder_m533`                          | `gemini-4-neon`     |

These estimates count towards `totals.totalCost`. In JSON, check
[`totals.estimatedModels`](/guide/json-output#estimated-prices) for the IDs
involved. An unlisted variant outside this table, such as another tiered ID,
does not inherit a rate just because its name looks similar.

## Configuration

Use the `antigravity` namespace for source-specific defaults and command
overrides in `ccusage.json`:

```json
{
	"antigravity": {
		"defaults": {
			"offline": true
		},
		"commands": {
			"daily": {
				"timezone": "UTC"
			}
		}
	}
}
```

## Troubleshooting

::: details No Antigravity usage data found
Check that the conversation databases exist below one of the default roots, or
set `ANTIGRAVITY_DATA_DIR` to the directory containing `conversations/`. The
databases must contain the `gen_metadata` table.
:::

::: details A database warning is shown
ccusage skips unreadable databases and excludes all usage from that file.
Check the filename in the warning and ensure the database is readable and has
the expected `gen_metadata (idx, data)` schema. Other readable databases remain
in the report. Set `LOG_LEVEL=0` to silence these warnings.
:::

::: details Costs show as zero
Run `ccusage antigravity daily --mode calculate --json` and check
`totals.unpricedModels`. If neither a listed price nor an estimate covers a
model, set a rate for that ID in `pricingOverrides`.
:::
