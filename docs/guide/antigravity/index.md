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
- `~/.config/antigravity/conversations/`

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
  when the catalog does not list a separate variant. A `-thinking` ID that the
  catalog does not list uses its base model's rate. For families that bill
  thinking at the base rate, such as Gemini and Claude, that is a regular
  match; for any other family the base rate is an
  [estimate](/guide/json-output#estimated-prices).
  `gemini-4-hydrogen-tiered-high` and `gemini-4-hydrogen-tiered-xhigh`, which
  no provider prices, use the `gemini-4-hydrogen` rate and are also marked as
  estimates; any other `tiered` ID reports missing pricing unless the catalog
  lists it. Use `--offline` to avoid a pricing refresh.

Continuation rows without a model inherit the most recently observed model in the same database. Reports include recorded retry usage and match duplicates by response ID, provider-assigned message ID, or message ID.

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
Use `ccusage antigravity daily --mode calculate` and check the model name in
`--json` output. A model that is not in the embedded pricing catalog is reported
without an estimate; you can provide a pricing override through the normal
`pricingOverrides` configuration.
:::
