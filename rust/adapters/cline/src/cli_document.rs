use std::fmt;

use serde::{
    Deserialize, Deserializer,
    de::{DeserializeSeed, MapAccess, SeqAccess, Visitor},
};
use serde_json::Value;

/// The assistant rows of a CLI transcript without their `content`, with their positions.
pub(super) struct CliMessages(pub(super) Vec<(usize, Value)>);

impl<'de> Deserialize<'de> for CliMessages {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Level::Document.deserialize(deserializer).map(Self)
    }
}

// NOTE(2027-01-02): Message content is most of a transcript. Decoding one row at a time keeps a single row's content alive, and every discarded value is still decoded as a `Value` so the same documents are rejected.
#[derive(Clone, Copy)]
enum Level {
    Document,
    Messages,
}

impl<'de> DeserializeSeed<'de> for Level {
    type Value = Vec<(usize, Value)>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Level {
    type Value = Vec<(usize, Value)>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any valid JSON value")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut rows = Vec::new();
        while let Some(key) = map.next_key::<String>()? {
            if matches!(self, Self::Document) && key == "messages" {
                rows = map.next_value_seed(Self::Messages)?;
            } else {
                map.next_value::<Value>()?;
            }
        }
        Ok(rows)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut rows = Vec::new();
        let mut ordinal = 0;
        while let Some(mut message) = seq.next_element::<Value>()? {
            if matches!(self, Self::Messages)
                && message.get("role").and_then(Value::as_str).map(str::trim) == Some("assistant")
                && let Some(fields) = message.as_object_mut()
            {
                fields.remove("content");
                rows.push((ordinal, message));
            }
            ordinal += 1;
        }
        Ok(rows)
    }

    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(Vec::new())
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(Vec::new())
    }

    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(Vec::new())
    }

    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(Vec::new())
    }

    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(Vec::new())
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(Vec::new())
    }
}
