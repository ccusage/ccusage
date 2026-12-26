use std::{fmt, marker::PhantomData};

use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, IgnoredAny, MapAccess, SeqAccess, Visitor},
};

use super::WireCacheCreation;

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

    fn from_u64(_value: u64) -> Self {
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

    fn visit_u64<E>(self, value: u64) -> Result<T, E> {
        Ok(T::from_u64(value))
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
            match iteration.cache_creation.filter(|_| !iteration.repeated) {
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

// NOTE(2026-12-24, #2795): The first pass needs only the cache split and the advisor marker. Skip allocating field values there while using the same duplicate checks for both passes.
#[derive(Default)]
struct Iteration<V = IgnoredAny> {
    message: bool,
    advisor: bool,
    repeated: bool,
    cache_creation: Option<WireCacheCreation>,
    model: Option<V>,
    input: Option<V>,
    output: Option<V>,
    created: Option<V>,
    read: Option<V>,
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
        let mut saw_type = false;
        let mut saw_split = false;
        while let Some(key) = map.next_key::<IterationKey>()? {
            let slot = match key {
                IterationKey::Type => {
                    iteration.repeated |= saw_type;
                    saw_type = true;
                    match map.next_value::<Lenient<IterationKind>>()?.0 {
                        IterationKind::Message => iteration.message = true,
                        IterationKind::AdvisorMessage => iteration.advisor = true,
                        IterationKind::Other => {}
                    }
                    continue;
                }
                IterationKey::CacheCreation => {
                    iteration.repeated |= saw_split;
                    saw_split = true;
                    iteration.cache_creation = map.next_value::<Lenient<CacheCreationSplit>>()?.0.0;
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
            iteration.repeated |= slot.replace(map.next_value()?).is_some();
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

#[derive(Default)]
struct CacheCreationSplit(Option<WireCacheCreation>);

pub(crate) enum IterationRole {
    Advisor(String),
    MalformedAdvisor,
    MessageWithUsage,
    Other,
}

impl IterationRole {
    pub(crate) fn decode(raw: &str) -> serde_json::Result<Self> {
        let Lenient(it) = match serde_json::from_str::<Lenient<Iteration<serde_json::Value>>>(raw) {
            Ok(iteration) => iteration,
            Err(error) => {
                // NOTE(2026-12-26, #2795): A counter such as 1e400 can be skipped but cannot become a JSON number. The first pass can still identify the malformed advisor without losing its siblings.
                let Lenient(marker) = serde_json::from_str::<Lenient<Iteration>>(raw)?;
                return if marker.advisor {
                    Ok(Self::MalformedAdvisor)
                } else {
                    Err(error)
                };
            }
        };
        if it.repeated {
            return Ok(if it.advisor {
                Self::MalformedAdvisor
            } else {
                Self::Other
            });
        }
        // NOTE(2026-09-16, Claude Code 2.1.268, #1719): Claude Code 2.1.266 onward can write a null model on Fable 5.1 main-model iterations. Require a model only for advisor usage.
        if it.advisor
            && let Some(serde_json::Value::String(model)) = it.model
            && !model.is_empty()
        {
            return Ok(Self::Advisor(model));
        }
        if it.message
            && ([it.input, it.output, it.created, it.read]
                .iter()
                .flatten()
                .any(|v| v.as_u64().is_some_and(|n| n > 0))
                || it.cache_creation.is_some_and(|s| {
                    s.ephemeral_5m_input_tokens > 0 || s.ephemeral_1h_input_tokens > 0
                }))
        {
            return Ok(Self::MessageWithUsage);
        }
        Ok(Self::Other)
    }
}

#[derive(Deserialize)]
#[serde(field_identifier)]
enum CacheCreationKey {
    #[serde(rename = "ephemeral_5m_input_tokens")]
    FiveMinutes,
    #[serde(rename = "ephemeral_1h_input_tokens")]
    OneHour,
    #[serde(other)]
    Other,
}

impl LenientValue for CacheCreationSplit {
    fn from_map<'de, A: MapAccess<'de>>(mut map: A) -> Result<Self, A::Error> {
        let mut five_minutes = None;
        let mut one_hour = None;
        let mut valid = true;
        while let Some(key) = map.next_key::<CacheCreationKey>()? {
            let field = match key {
                CacheCreationKey::FiveMinutes => &mut five_minutes,
                CacheCreationKey::OneHour => &mut one_hour,
                CacheCreationKey::Other => {
                    map.next_value::<IgnoredAny>()?;
                    continue;
                }
            };
            let Some(tokens) = map.next_value::<Lenient<TokenCount>>()?.0.0 else {
                valid = false;
                continue;
            };
            if field.replace(tokens).is_some() {
                valid = false;
            }
        }
        Ok(Self(valid.then_some(WireCacheCreation {
            ephemeral_5m_input_tokens: five_minutes.unwrap_or_default(),
            ephemeral_1h_input_tokens: one_hour.unwrap_or_default(),
        })))
    }
}

#[derive(Default)]
struct TokenCount(Option<u64>);

impl LenientValue for TokenCount {
    fn from_u64(value: u64) -> Self {
        Self(Some(value))
    }
}
