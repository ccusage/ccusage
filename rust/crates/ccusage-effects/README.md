# ccusage-effects

A private Rust library for synchronous I/O. The [entire crate](src/lib.rs)
uses `no_std` and has no Cargo dependencies. The default `alloc` feature
adds bounded reads into a caller-owned `Vec<u8>`. Use
`default-features = false` when the caller has no allocator.

## Inspiration

The idea came from [rewriting ccusage in Blood](https://github.com/ccusage/ccusage/pull/2786).
A [report declares `needs { Prices }`](https://github.com/ccusage/ccusage/blob/63a3dd78fe6de286aece4ffe71d5d8548b708f1b/blood/report.blood#L358)
and the caller [supplies a price service](https://github.com/ccusage/ccusage/blob/63a3dd78fe6de286aece4ffe71d5d8548b708f1b/blood/pricing.blood#L282-L312).
The same report can use an offline catalogue or fixed rates in a test.

In Rust, the caller passes a handler for a specific request. A private
constructor controls who can issue that request. Rust checks the types
and borrows at this boundary. It does not track every effect of a function.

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

Use a protocol when several operations must happen in order.

| Driver                | Handler obligations                                                                 | Driver guarantees                                                                            |
| --------------------- | ----------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------- |
| `bounded::read`       | Fill a prefix up to the cap or the end of one frame.                                | Retain a complete frame within the limit. Clear the buffer on rejection or error.            |
| `publication::commit` | Stage privately and replace atomically. Leave the destination unchanged on failure. | Publish only after a full write. Attempt cleanup on failure and preserve the original error. |
| `pipe::deliver`       | Close input even if writing fails. Reap the child when asked to wait.               | Always wait after the write returns. Prefer the child's error if both operations fail.       |

## How ccusage uses it

- [Configuration](../ccusage-config/src/config/discovery.rs) takes one
  explicit path or a search list. The selected path carries its origin,
  so the statusline can distinguish a discovery failure from a bad `--config`.
- A [catalogue request](../ccusage-core/src/pricing/fetch.rs) borrows its
  loader. [Cache publication](../ccusage/src/http/accepted.rs) uses the
  same bytes that the loader accepted and checks the ETag before writing.
- The [report writer](../ccusage-core/src/output/json.rs) accepts prepared
  JSON. Preparation applies the cost policy and selects stdout or jq.
- A [state writer](../ccusage-core/src/state_file.rs) owns the locked
  path. A replacement supplies bytes and cannot redirect the write.
- [Reservation](../ccusage/src/telemetry/reservation.rs) gives the launcher
  a ping only after saving the day. The [sender](../ccusage/src/telemetry/sender.rs)
  validates the claim before passing an approved ping to HTTP.

Some operations need only an owned value. Each background reader consumes a
[slot](../../adapters/common/src/parallel/readers.rs). Opening a
[log](../ccusage-core/src/state_file.rs) returns a handle that must pass
inspection before the reader can access the bytes. Neither needs another
handler trait.

## Guarantees and limits

Only the drivers create a `Step`. Each step holds an exclusive borrow of
one handler and the arguments for one operation. While the step is intact,
callers cannot change the borrowed handler or pass a write step to
`publish`. Calling `into_parts` consumes the step and gives the handler
access to those arguments. This reader uses the default `alloc` feature.

```rust
use ccusage_effects::{Step, bounded::{Prefix, Source, read}};
use std::io::{self, Read};

struct Body<'a>(&'a [u8]);

impl Source for Body<'_> {
    type Error = io::Error;

    fn read_prefix(step: Step<'_, Self, Prefix<'_>>) -> io::Result<()> {
        let (body, Prefix { cap, bytes }) = step.into_parts();
        body.0.by_ref().take(cap).read_to_end(bytes)?;
        Ok(())
    }
}

let mut bytes = Vec::new();
assert!(read(&mut Body(b"abc"), 3, &mut bytes).unwrap());
assert_eq!(bytes, b"abc");
assert!(!read(&mut Body(b"abcd"), 3, &mut bytes).unwrap());
assert!(bytes.is_empty());
```

The driver takes ownership of a stage or pipe. Safe Rust prevents reusing
the same non-copyable value after moving it. A private constructor can
restrict who gets one. The caller must avoid granting multiple handles to
the same resource if that would violate the protocol.

Verus checks how the step unpacks and how the drivers order operations
and propagate errors under the handler contracts. For example, if both
closing the input and waiting fail, the driver returns the wait error.
Integration tests check that the public entry points run those drivers.

Handlers are trusted to meet their contracts once they receive the
borrow and arguments. They can perform arbitrary I/O. The proofs do not
cover panics, process termination, the OS or the network. Consuming a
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

To build the file on its own, run this in the crate directory. Omit
`--cfg 'feature="alloc"'` to leave out the reader.

```sh
rustc --edition=2024 --crate-name ccusage_effects --crate-type=lib --cfg 'feature="alloc"' src/lib.rs
```

## Build layer

The `foundation` Crane layer builds this crate alongside `ccusage-core`.
