//! Select entries from a JSON array without retaining discarded values.

use std::fmt;

use serde::{
    Deserialize, Deserializer,
    de::{SeqAccess, Visitor},
};

mod selection;

/// Decode a complete array, keeping matching values and their zero-based positions.
///
/// The predicate runs as each value is decoded, so it should have no side
/// effects. The result is available only after the whole input is valid.
/// Discarded values use the same deserialiser as retained values.
pub fn select<'de, T: Deserialize<'de>>(
    input: &'de str,
    keep: impl Fn(&T) -> bool,
) -> serde_json::Result<Vec<(usize, T)>> {
    let mut de = serde_json::Deserializer::from_str(input);
    let rows = de.deserialize_seq(Rows(&keep))?;
    de.end()?;
    Ok(rows)
}

struct Rows<'a, T>(&'a dyn Fn(&T) -> bool);

impl<'de, T: Deserialize<'de>> Visitor<'de> for Rows<'_, T> {
    type Value = Vec<(usize, T)>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a sequence")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut rows = selection::empty();
        while let Some(value) = seq.next_element()? {
            let keep = (self.0)(&value);
            rows.record(value, keep);
        }
        Ok(rows.into_rows())
    }
}
