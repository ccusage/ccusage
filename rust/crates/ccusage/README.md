# ccusage

Keep the binary focused on startup and dispatch. Leave the pricing HTTP client
here to keep its TLS dependencies outside the adapter graph. Release builds set
`CCUSAGE_VERSION`.

## Telemetry

The [policy](src/telemetry/policy.rs) checks command and environment
eligibility before opening the state file. With the lock held, it chooses
whether to skip, preview, notify or grant a single-use send permit. Only
the last case can advance the recorded UTC day. If the clock moves
backwards, the previous day stays reserved until a later day arrives.

Run `nix build --no-link .#verify-rust` from the repository root to check
the decisions and the changes to the two timestamps. These checks assume
the supplied settings and state. Tests cover the CLI flags, the state lock
and failed writes. The caller needs the permit to start the sender and
receives it only after saving the reservation. The proofs do not cover
file persistence or network delivery.

## HTTP pricing cache

Only a single quoted ASCII entity tag can identify a stored catalogue.
A wildcard tests whether a resource exists and a list can match a different
version. Neither can validate this file. A 304 requires a usable stored
entry. If that response supplies an ETag, it must match the stored tag
under [weak comparison](https://www.rfc-editor.org/rfc/rfc9110.html#section-8.8.3.2).

Verus checks [the tag grammar, response selection and cache decisions](src/http/policy.rs).
A 200 can replace the cache only after the loader accepts the body. A
conflicting 304 validator or a rejected cached body triggers removal of the
entry. If removal fails, the client makes one unconditional request. A
further 304 fails without passing the stale body to the loader. Local
servers exercise header parsing, transport, weak comparison and the
loader's acceptance and rejection paths.

## Build layer

The final binary builds outside the cached Crane layers.
