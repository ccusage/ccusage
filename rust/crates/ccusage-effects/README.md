# ccusage-effects

A private Rust library for synchronous I/O. It uses `no_std` and has no
dependencies. The default `alloc` feature adds bounded reads into a
caller-owned `Vec<u8>`. Use `default-features = false` when the caller has
no allocator.

## Choosing an interface

Use `Effect` and `Handler<E>` for a single request with a typed response.
The caller controls who can construct the request. A closure works as a
test double. For example, a lookup can borrow its key from the caller.

```rust
use ccusage_effects::{Effect, Handler};

struct Lookup<'a>(&'a str);

impl Effect for Lookup<'_> {
    type Output = Option<u64>;
}

fn price(prices: &dyn for<'a> Handler<Lookup<'a>>, name: &str) -> Option<u64> {
    prices.handle(Lookup(name))
}

let prices = |Lookup(name): Lookup<'_>| (name == "example").then_some(12);
assert_eq!(price(&prices, "example"), Some(12));
```

In this workspace the CLI has separate handlers for
[catalogue requests](../ccusage-core/src/pricing/fetch.rs) and
[reserved telemetry pings](../ccusage/src/telemetry/sender.rs).
The [core crate](../ccusage-core/README.md) supplies the readers, files and child processes.

Use a protocol when several operations must happen in order.

| Driver                | Handler obligations                                                                 | Driver behavior                                                                              |
| --------------------- | ----------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------- |
| `bounded::read`       | Fill a prefix up to the cap or the end of one frame.                                | Retain a complete frame within the limit. Clear the buffer on rejection or error.            |
| `publication::commit` | Stage privately and replace atomically. Leave the destination unchanged on failure. | Publish only after a full write. Attempt cleanup on failure and preserve the original error. |
| `pipe::deliver`       | Close input even if writing fails. Reap the child when asked to wait.               | Always wait after the write returns. Prefer the child's error if both operations fail.       |

## Guarantees and limits

Calling a stage or pipe method requires a `Permit` for the specific handler
type. Only the driver can construct it. Implementers must supply a fresh
handle, keep its underlying operations private and consume each permit
without storing or exposing it.

The driver takes ownership of a stage or pipe. Safe Rust prevents reusing
the same non-copyable value after moving it. A private constructor can
restrict who gets one. The caller must avoid granting multiple handles to
the same resource if that would violate the protocol.

Verus checks driver control flow and outcomes against the handler contracts.
The implementer is responsible for those contracts, including predictable
behavior on errors. The proofs do not cover panics, process termination,
the OS or the network. A handler may perform arbitrary I/O. Consuming a
request does not imply exactly-once delivery.

## Testing

Run these commands from the Rust workspace.

```sh
cargo test --locked -p ccusage-effects
cargo test --locked -p ccusage-effects --no-default-features
```

The examples exercise successful calls and invalid uses. Integration tests
supply handlers that fail after partial progress. Run
`nix build .#verify-rust` from the repository root to check the production drivers.

## Build layer

The `foundation` Crane layer builds this crate alongside `ccusage-core`.
