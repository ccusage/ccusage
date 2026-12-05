# ccusage-alloc-counter

Wraps a global allocator, forwards every call to it unchanged, and counts the
allocations of each thread in thread-local counters. The `ccusage` binary
installs it only with the `profiling` feature, so span allocations count only
the thread that recorded the span.

This and `ccusage-zstd` are the only crates allowed `unsafe` code. Keep the
`unsafe` in the `GlobalAlloc` impl in `src/lib.rs`, each block with a
`// SAFETY:` comment, and keep the invariants in the crate docs true: the hook
never allocates, panics, or holds state across the inner call.

## Miri

Miri is not in the dev shell. With a nightly that has the `miri` component:

```sh
cargo +nightly miri test --manifest-path rust/Cargo.toml -p ccusage-alloc-counter
```
