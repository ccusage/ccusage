# ccusage-json-array

Select entries from a JSON array and keep their original zero-based positions.
The input stays in memory. Only the current value and the matches so far need
to be live at once. This helps when most of a chat export is user text that
the report will discard. An array where every entry matches still needs space
for every entry.

```rust
use ccusage_json_array::select;

let rows = select(r#"["first","second","third"]"#, |word: &&str| *word != "second")
    .expect("valid array");
assert_eq!(rows, vec![(0, "first"), (2, "third")]);
```

Each element goes through the chosen Serde deserialiser, including values
that fail the predicate. Keep the predicate free of side effects. A malformed
tail or trailing input invalidates the entire result, even after a match.
Callers can safely derive diagnostics and report entries from the returned
positions once the read succeeds.

## Checks

Run these commands from the repository root.

```sh
cargo test --manifest-path rust/Cargo.toml -p ccusage-json-array
nix build .#verify-rust --no-link
cargo bench --manifest-path rust/Cargo.toml -p ccusage-json-array --bench filter
```

Verus checks the accumulator. It starts empty, advances the source position
once per value, appends exactly the selected pair, preserves strict order and
returns the accumulated rows unchanged. Each step assumes the next position
fits in `usize`. Every element consumes at least one byte of the input string.
Tests exercise the Serde visitor, the predicate and error handling outside
the proof.

The benchmark checks equality against collecting the whole array and then
filtering it. It alternates the two orders and reports the median time per
parse across 15 samples of four parses each. Input generation and the
equality check are outside the timed region.
