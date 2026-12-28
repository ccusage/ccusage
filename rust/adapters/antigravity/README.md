# ccusage-adapter-antigravity

The Antigravity adapter turns local Antigravity SQLite conversation databases
into the usage entries the reports render. It is a separate source boundary
from the Gemini CLI adapter so unified reports preserve source attribution.

## Data source

The adapter reads `.db` files below these default roots:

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

The [environment variables guide](../../../docs/guide/environment-variables.md)
lists `ORCA_USER_DATA_PATH`, `T3CODE_HOME`, and `ANTIGRAVITY_DATA_DIR` with the
other data source settings.

On Windows, the Orca `~/.gemini/sessions/` and T3 Code `~/.t3/` roots are
under `%USERPROFILE%`, where both apps write, even when a shell such as Git
Bash sets a different `HOME`. `~/.config/antigravity/conversations/` is read
under both `HOME` and `%USERPROFILE%`, the latter being where T3 Code looks for
it. A `T3CODE_HOME` of `~`, or one starting with `~/` or `~\`, is resolved
against `%USERPROFILE%` too, as T3 Code does.

A conversation directory reached through several roots, for example through a
symbolic link, is read once. A non-empty `ANTIGRAVITY_DATA_DIR` replaces all
of these default roots.

`ANTIGRAVITY_DATA_DIR` accepts one or more comma-separated data roots. Each
root may contain a `conversations/` child or be the conversation directory
itself. Databases are opened read-only; a conversation database provides the
`gen_metadata` table. When present, the real `steps` schema contributes step
and retry usage, and `trajectory_metadata_blob` supplies the timestamp
fallback. Empty databases and databases with none of those tables (such as
`conversation_summaries.db`) are skipped silently (logged with `--debug`); a
database with `steps` or `trajectory_metadata_blob` but no `gen_metadata`, and
unreadable databases, are skipped with a filename warning. A database only contributes usage when its
full read succeeds. Other readable databases remain available to the report.

Usage rows use generation, step, linked-record, or trajectory timestamps. Rows
without any of these are skipped with an invalid-timestamp diagnostic; the
database's modification time does not date individual records.

[Estimated Gemini prices](../../../docs/guide/antigravity/index.md#estimated-gemini-prices)
keep the reported ID for grouping and exact price lookups. A numeric
placeholder such as 1533 (`model_placeholder_m533`) can supply a price
estimate without taking precedence over a resolved model on a duplicate row.
Verus checks [which IDs can use each base](src/parser/model/estimate.rs)
for every input string. Fixtures cover the catalogue prices, exact matches
and report totals.

## Build layer

Built in the `adapters` Crane artifact layer with the other per-source
adapters.
