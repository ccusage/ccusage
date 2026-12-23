# Grok Build CLI

The Grok Build CLI adapter turns session `updates.jsonl` files under
`~/.grok` into the usage entries the reports render.

## Data source

Only completed turns:

```text
$GROK_HOME/   # or ~/.grok
└── sessions/
    └── <url-encoded-cwd>/
        └── <session-uuid>/
            ├── updates.jsonl  # PRIMARY (turn_completed + usage)
            └── summary.json   # optional metadata
```

Runtime root priority: a non-empty `GROK_HOME` → `~/.grok`.
Path discovery stays inside the adapter, matching Grok Build CLI's official
environment variable and default home.

In-progress turns are not counted until `turn_completed` is written. A session
killed mid-turn never gets that row, so its usage is invisible here even though
`logs/unified.jsonl` recorded the underlying requests. That log is not used as a
source: it carries no per-request model id, so its tokens cannot be priced or
attributed.

Completed turns use `agentTimestampMs` in milliseconds, then the envelope
`timestamp` in seconds. Turns with neither valid timestamp are skipped with a diagnostic.

## Token mapping

Grok records OpenAI-style usage where `inputTokens` includes cache reads and cache writes:

| Grok field                                             | ccusage field                 | Rule                                                                                          |
| ------------------------------------------------------ | ----------------------------- | --------------------------------------------------------------------------------------------- |
| `inputTokens − cachedReadTokens − cacheCreationTokens` | `input_tokens`                | cache clamped ≤ input                                                                         |
| `cachedReadTokens`                                     | `cache_read_input_tokens`     |                                                                                               |
| `outputTokens`                                         | `output_tokens`               | as recorded                                                                                   |
| `reasoningTokens`                                      | dropped                       | already inside `outputTokens`; counting it again would inflate the total                      |
| `cacheCreationTokens`                                  | `cache_creation_input_tokens` | carved out of the uncached remainder; only requests sent through Anthropic Messages report it |
| `costUsdTicks`                                         | `cost_usd`                    | fixed-point USD, one tick is 1e-10 USD                                                        |

`costUsdTicks` is the invoice cost, so `display` and the default `auto` report what
Grok billed. `calculate`, and `auto` for turns that recorded no ticks, fall back to
token × LiteLLM pricing. That fallback only approximates the invoice: a
`turn_completed` row aggregates several API requests, so it cannot reproduce Grok's
per-request long-context tiering and is priced at the base rates.

## Model display and pricing

- Display label: raw `modelUsage` key (e.g. `grok-4.5-build`)
- Pricing candidates strip trailing `-build` and try `xai/` / `x-ai/` forms
