# ccusage-core

Shared runtime for the binary and adapters. Keep binary-only code in its own
crate and pricing snapshot data in `ccusage-pricing-snapshots`.

models.dev can list one model in several catalogs. Maintain
[`models-dev-catalog-rules.json`](../ccusage-pricing-snapshots/src/models-dev-catalog-rules.json) for the author, reseller, tier, and billing-unit
facts missing from the live response.

## Pricing and I/O

An online `PricingMap` can refresh LiteLLM when it loads. It also carries a
function that can fetch models.dev after a miss. The first attempt is cached,
including failure. Embedded and offline maps have no such function. Applying
user overrides preserves that choice. Display mode and automatic mode with
a recorded cost skip lookup altogether.

After model, date, granularity and speed select the rates,
`calculate_cost_from_pricing` takes only those rates and the token counts.
It is a `const fn` so Rust rejects ordinary file, network, clock and terminal
calls in the arithmetic and its callees. A test evaluates a charge at compile
time to keep that restriction in place. This guarantee covers the calculation
itself. Rust still allows panics in constant functions, and the surrounding
resolver and reporting code can perform I/O.

## Build layer

Built in the `foundation` Crane layer. A change here recompiles every adapter.
