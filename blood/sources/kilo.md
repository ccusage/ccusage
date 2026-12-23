# Kilo Code

The Kilo Code adapter turns the Kilo SQLite database
into the usage entries the reports render.

## Data source

- `${KILO_DATA_DIR:-~/.local/share/kilo}/kilo.db`

Message creation times are epoch milliseconds. Usage records without a valid
creation time are skipped with an invalid-timestamp diagnostic.
