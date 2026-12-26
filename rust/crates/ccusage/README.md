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
The lock also selects the state file. A save takes the held writer and
the new state, so it cannot publish to a different path.

A successful save binds the permit and the exact sender request into a
`ReservedPing`. The launcher consumes it after the reservation lock is
released. A failed launch leaves that day's reservation in place.

A detached sender needs both a dedicated argument and the parent marker.
It accepts at most 256 bytes, checks the installation ID and command
against the CLI definitions and rechecks opt-outs. Under the lock it
consumes a matching pending UTC day exactly once. Saving that change
produces the value accepted by the HTTP client. The client builds a
request for the compiled endpoint and follows no redirects.

Run `nix build --no-link .#verify-rust` from the repository root to check
the eligibility, routing, ID format, reservation and claim decisions.
These proofs assume the supplied settings, clock, identity comparison
and state. Tests cover argument matching, label validation, locking and
failed writes. A crash after reservation can lose that day's ping.
The proof does not cover file persistence, TLS or network delivery.

## HTTP pricing cache

Only a single quoted ASCII entity tag can identify a stored catalogue.
A wildcard tests whether a resource exists and a list can match a different
version. Neither can validate this file. A 304 requires a usable stored
entry. If that response supplies an ETag, it must match the stored tag
under [weak comparison](https://www.rfc-editor.org/rfc/rfc9110.html#section-8.8.3.2).

Verus checks [the tag grammar, response selection and cache decisions](src/http/policy.rs).
A 200 can replace the cache only after the loader accepts the body.
The publication request borrows that body and its ETag together. A
download with no usable ETag leaves the existing entry intact. A
conflicting 304 validator or a rejected cached body triggers removal of the
entry. If removal fails, the client makes one unconditional request. A
further 304 fails without passing the stale body to the loader. Local
servers exercise header parsing, transport, weak comparison and the
loader's acceptance and rejection paths.

## Build layer

The final binary builds outside the cached Crane layers.
