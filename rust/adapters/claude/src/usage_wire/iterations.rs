use std::{fmt, marker::PhantomData};

use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use serde_json::value::RawValue;

use super::WireCacheCreation;

mod field;
use field::Field;

#[derive(Default)]
pub(super) struct Iterations {
    pub(super) message_cache_creation: Option<SummedCacheCreation>,
    pub(super) has_advisor_message: bool,
}

pub(super) struct SummedCacheCreation {
    pub(super) split: WireCacheCreation,
    pub(super) overflows: bool,
}

#[derive(Default)]
pub(super) struct Lenient<T>(pub(super) T);

trait LenientValue: Default {
    fn from_str(_value: &str) -> Self {
        Self::default()
    }

    fn from_seq<'de, A: SeqAccess<'de>>(mut seq: A) -> Result<Self, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Self::default())
    }

    fn from_map<'de, A: MapAccess<'de>>(mut map: A) -> Result<Self, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(Self::default())
    }
}

impl<'de, T: LenientValue> Deserialize<'de> for Lenient<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_any(LenientVisitor(PhantomData))
            .map(Lenient)
    }
}

struct LenientVisitor<T>(PhantomData<T>);

impl<'de, T: LenientValue> Visitor<'de> for LenientVisitor<T> {
    type Value = T;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_bool<E>(self, _value: bool) -> Result<T, E> {
        Ok(T::default())
    }

    fn visit_i64<E>(self, _value: i64) -> Result<T, E> {
        Ok(T::default())
    }

    fn visit_u64<E>(self, _value: u64) -> Result<T, E> {
        Ok(T::default())
    }

    fn visit_f64<E>(self, _value: f64) -> Result<T, E> {
        Ok(T::default())
    }

    fn visit_str<E>(self, value: &str) -> Result<T, E> {
        Ok(T::from_str(value))
    }

    fn visit_bytes<E>(self, _value: &[u8]) -> Result<T, E> {
        Ok(T::default())
    }

    fn visit_unit<E>(self) -> Result<T, E> {
        Ok(T::default())
    }

    fn visit_none<E>(self) -> Result<T, E> {
        Ok(T::default())
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<T, D::Error> {
        deserializer.deserialize_any(self)
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, deserializer: D) -> Result<T, D::Error> {
        deserializer.deserialize_any(self)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<T, A::Error> {
        T::from_seq(seq)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
        T::from_map(map)
    }
}

impl LenientValue for Iterations {
    fn from_seq<'de, A: SeqAccess<'de>>(mut seq: A) -> Result<Self, A::Error> {
        let mut total = WireCacheCreation::default();
        let mut overflows = false;
        let mut has_message = false;
        let mut every_message_has_split = true;
        let mut has_advisor_message = false;
        while let Some(Lenient(iteration)) = seq.next_element::<Lenient<Iteration>>()? {
            has_advisor_message |= iteration.advisor;
            if !iteration.message {
                continue;
            }
            has_message = true;
            match iteration.split() {
                Some(split) => {
                    overflows |= add_saturating(
                        &mut total.ephemeral_5m_input_tokens,
                        split.ephemeral_5m_input_tokens,
                    );
                    overflows |= add_saturating(
                        &mut total.ephemeral_1h_input_tokens,
                        split.ephemeral_1h_input_tokens,
                    );
                }
                None => every_message_has_split = false,
            }
        }
        Ok(Self {
            message_cache_creation: (has_message && every_message_has_split).then_some(
                SummedCacheCreation {
                    split: total,
                    overflows,
                },
            ),
            has_advisor_message,
        })
    }
}

fn add_saturating(total: &mut u64, tokens: u64) -> bool {
    let (sum, overflows) = total.overflowing_add(tokens);
    *total = if overflows { u64::MAX } else { sum };
    overflows
}

// NOTE(2026-12-26, #2795): A repeated key invalidates just that field. A different counter can still identify a compaction copy, and message metadata cannot invalidate a complete cache split.
#[derive(Default)]
struct Iteration<V = IgnoredAny> {
    message: bool,
    advisor: bool,
    kind: Field<()>,
    cache_creation: Field<Option<WireCacheCreation>>,
    model: Field<V>,
    input: Field<V>,
    output: Field<V>,
    created: Field<V>,
    read: Field<V>,
}

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum IterationKey {
    Type,
    CacheCreation,
    Model,
    InputTokens,
    OutputTokens,
    CacheCreationInputTokens,
    CacheReadInputTokens,
    #[serde(other)]
    Other,
}

impl<V: Default + DeserializeOwned> LenientValue for Iteration<V> {
    fn from_map<'de, A: MapAccess<'de>>(mut map: A) -> Result<Self, A::Error> {
        let mut iteration = Self::default();
        while let Some(key) = map.next_key::<IterationKey>()? {
            let slot = match key {
                IterationKey::Type => {
                    iteration.kind.record(());
                    let raw = map.next_value::<&RawValue>()?;
                    match serde_json::from_str::<Lenient<IterationKind>>(raw.get())
                        .unwrap_or_default()
                        .0
                    {
                        IterationKind::Message => iteration.message = true,
                        IterationKind::AdvisorMessage => iteration.advisor = true,
                        IterationKind::Other => {}
                    }
                    continue;
                }
                IterationKey::CacheCreation => {
                    let raw = map.next_value::<&RawValue>()?;
                    let split = if raw.get().starts_with('{') {
                        serde_json::from_str::<WireCacheCreation>(raw.get()).ok()
                    } else {
                        None
                    };
                    iteration.cache_creation.record(split);
                    continue;
                }
                IterationKey::Model => &mut iteration.model,
                IterationKey::InputTokens => &mut iteration.input,
                IterationKey::OutputTokens => &mut iteration.output,
                IterationKey::CacheCreationInputTokens => &mut iteration.created,
                IterationKey::CacheReadInputTokens => &mut iteration.read,
                IterationKey::Other => {
                    map.next_value::<IgnoredAny>()?;
                    continue;
                }
            };
            slot.record(map.next_value()?);
        }
        Ok(iteration)
    }
}

#[derive(Default)]
enum IterationKind {
    Message,
    AdvisorMessage,
    #[default]
    Other,
}

impl LenientValue for IterationKind {
    fn from_str(value: &str) -> Self {
        match value {
            "message" => Self::Message,
            "advisor_message" => Self::AdvisorMessage,
            _ => Self::Other,
        }
    }
}

impl<V> Iteration<V> {
    fn split(&self) -> Option<WireCacheCreation> {
        let Field::Unique(split) = self.cache_creation else {
            return None;
        };
        split.filter(|_| !self.kind.repeated())
    }

    fn counters(&self) -> [&Field<V>; 4] {
        [&self.input, &self.output, &self.created, &self.read]
    }

    fn message_has_usage(&self, nonzero: impl Fn(&V) -> bool) -> bool {
        self.message
            && !self.kind.repeated()
            && (self
                .counters()
                .into_iter()
                .any(|field| matches!(field, Field::Unique(v) if nonzero(v)))
                || self.split().is_some_and(|split| {
                    split.ephemeral_5m_input_tokens > 0 || split.ephemeral_1h_input_tokens > 0
                }))
    }
}

pub(crate) enum IterationRole {
    Advisor(String),
    Malformed { message_has_usage: bool },
    MessageWithUsage,
    Other,
}

impl IterationRole {
    pub(crate) fn decode(raw: &str) -> serde_json::Result<Self> {
        let Lenient(it) = match serde_json::from_str::<Lenient<Iteration<serde_json::Value>>>(raw) {
            Ok(iteration) => iteration,
            Err(_) => {
                // NOTE(2026-12-26, #2795): A number such as 1e400 cannot become a JSON value. Only a positive message counter can indicate a compaction copy, even if the invalid number was in the model field.
                let Lenient(marker) =
                    serde_json::from_str::<Lenient<Iteration<Box<RawValue>>>>(raw)?;
                return Ok(Self::Malformed {
                    message_has_usage: marker.message_has_usage(|value| {
                        let raw = value.get();
                        raw.parse::<u64>().is_ok_and(|n| n > 0)
                            || raw.parse::<f64>().is_ok_and(|n| n == f64::INFINITY)
                    }),
                });
            }
        };
        if it.advisor
            && (it.kind.repeated()
                || it.cache_creation.repeated()
                || it.model.repeated()
                || it.counters().into_iter().any(Field::repeated))
        {
            return Ok(Self::Malformed {
                message_has_usage: false,
            });
        }
        if it.message_has_usage(|value| value.as_u64().is_some_and(|n| n > 0)) {
            return Ok(Self::MessageWithUsage);
        }
        // NOTE(2026-09-16, Claude Code 2.1.268, #1719): Claude Code 2.1.266 onward can write a null model on Fable 5.1 main-model iterations. Require a model only for advisor usage.
        if it.advisor
            && let Field::Unique(serde_json::Value::String(model)) = it.model
            && !model.is_empty()
        {
            return Ok(Self::Advisor(model));
        }
        Ok(Self::Other)
    }
}
