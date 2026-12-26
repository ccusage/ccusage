use std::{fmt, marker::PhantomData};

use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, MapAccess, SeqAccess, Visitor, value::MapDeserializer},
};
use serde_json::value::RawValue;

use super::{GuardedUsage, Text, WireCacheCreation};

mod field;
use field::Field;

#[derive(Default)]
pub(super) struct Iterations {
    pub(super) invalid_raw: bool,
    pub(super) message_cache_creation: Option<SummedCacheCreation>,
    pub(super) has_advisor_message: bool,
}

pub(super) struct SummedCacheCreation {
    pub(super) split: WireCacheCreation,
    pub(super) overflows: bool,
}

#[derive(Default)]
pub(super) struct Lenient<T>(pub(super) T);

trait LenientValue<'de>: Default {
    fn from_str(_value: &str) -> Self {
        Self::default()
    }

    fn from_seq<A: SeqAccess<'de>>(mut seq: A) -> Result<Self, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Self::default())
    }

    fn from_map<A: MapAccess<'de>>(mut map: A) -> Result<Self, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(Self::default())
    }
}

impl<'de, T: LenientValue<'de>> Deserialize<'de> for Lenient<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_any(LenientVisitor(PhantomData))
            .map(Lenient)
    }
}

struct LenientVisitor<T>(PhantomData<T>);

impl<'de, T: LenientValue<'de>> Visitor<'de> for LenientVisitor<T> {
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

impl<'de> LenientValue<'de> for Iterations {
    fn from_seq<A: SeqAccess<'de>>(mut seq: A) -> Result<Self, A::Error> {
        let mut total = WireCacheCreation::default();
        let mut overflows = false;
        let mut has_message = false;
        let mut every_message_has_split = true;
        let mut has_advisor_message = false;
        let mut invalid_raw = false;
        while let Some(Lenient(iteration)) = seq.next_element::<Lenient<Iteration<'_>>>()? {
            invalid_raw |= iteration.invalid_raw;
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
            invalid_raw,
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
struct Iteration<'a> {
    invalid_raw: bool,
    message: bool,
    advisor: bool,
    kind: Field<()>,
    cache_creation: Field<&'a RawValue>,
    model: Field<&'a RawValue>,
    input: Field<&'a RawValue>,
    output: Field<&'a RawValue>,
    created: Field<&'a RawValue>,
    read: Field<&'a RawValue>,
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
    Speed,
    Iterations,
    #[serde(other)]
    Other,
}

impl<'a, 'de: 'a> LenientValue<'de> for Iteration<'a> {
    fn from_map<A: MapAccess<'de>>(mut map: A) -> Result<Self, A::Error> {
        let mut iteration = Self::default();
        while let Some(key) = map.next_key::<IterationKey>()? {
            let slot = match key {
                IterationKey::Type => {
                    iteration.kind.record(());
                    let raw = raw_field(&mut map, &mut iteration.invalid_raw);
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
                IterationKey::CacheCreation => &mut iteration.cache_creation,
                IterationKey::Model => &mut iteration.model,
                IterationKey::InputTokens => &mut iteration.input,
                IterationKey::OutputTokens => &mut iteration.output,
                IterationKey::CacheCreationInputTokens => &mut iteration.created,
                IterationKey::CacheReadInputTokens => &mut iteration.read,
                IterationKey::Speed | IterationKey::Iterations | IterationKey::Other => {
                    map.next_value::<IgnoredAny>()?;
                    continue;
                }
            };
            slot.record(raw_field(&mut map, &mut iteration.invalid_raw));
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

impl<'de> LenientValue<'de> for IterationKind {
    fn from_str(value: &str) -> Self {
        match value {
            "message" => Self::Message,
            "advisor_message" => Self::AdvisorMessage,
            _ => Self::Other,
        }
    }
}

impl Iteration<'_> {
    fn split(&self) -> Option<WireCacheCreation> {
        let Field::Unique(raw) = self.cache_creation else {
            return None;
        };
        if self.kind.repeated() || !raw.get().starts_with('{') {
            return None;
        }
        serde_json::from_str(raw.get()).ok()
    }

    fn counters(&self) -> [&Field<&RawValue>; 4] {
        [&self.input, &self.output, &self.created, &self.read]
    }

    fn message_has_usage(&self) -> bool {
        if !self.message || self.kind.repeated() {
            return false;
        }
        if self
            .counters()
            .into_iter()
            .any(|field| positive_count(field) == Some(true))
        {
            return true;
        }
        let Field::Unique(raw) = self.cache_creation else {
            return false;
        };
        Lenient::<CacheEvidence<'_>>::deserialize(raw).is_ok_and(|Lenient(split)| split.has_usage())
    }
}

// NOTE(2026-12-26, #2795): A positive overflow can identify a copy without becoming a billable count. Compare the JSON digits directly because f64 rounds u64::MAX and its successor to the same value.
fn oversized(raw: &RawValue) -> bool {
    const LIMIT: &[u8] = b"18446744073709551615";
    let text = raw.get();
    if !text.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        return false;
    }
    let (mantissa, power) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    let Some(leading) = mantissa
        .bytes()
        .filter(u8::is_ascii_digit)
        .position(|digit| digit != b'0')
    else {
        return false;
    };
    let Ok(exponent) = power.parse::<i64>() else {
        return !power.starts_with('-');
    };
    let point = mantissa.find('.').unwrap_or(mantissa.len());
    let places = point as i128 - leading as i128 + i128::from(exponent);
    match places.cmp(&(LIMIT.len() as i128)) {
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Equal => mantissa
            .trim_end_matches(['0', '.'])
            .bytes()
            .filter(u8::is_ascii_digit)
            .skip(leading)
            .gt(LIMIT.iter().copied()),
    }
}

fn positive_count(field: &Field<&RawValue>) -> Option<bool> {
    let Field::Unique(raw) = field else {
        return Some(false);
    };
    match raw.get().parse::<u64>() {
        Ok(n) => Some(n != 0),
        Err(_) => oversized(raw).then_some(true),
    }
}

// NOTE(2026-12-26, #2795): A repeated duration supplies no evidence of its own, but the other duration can identify a copy. An explicit invalid value such as null still invalidates the split.
#[derive(Default)]
struct CacheEvidence<'a> {
    five_minutes: Field<&'a RawValue>,
    one_hour: Field<&'a RawValue>,
}

impl CacheEvidence<'_> {
    fn has_usage(&self) -> bool {
        positive_count(&self.five_minutes)
            .zip(positive_count(&self.one_hour))
            .is_some_and(|(five, hour)| five || hour)
    }
}

impl<'a, 'de: 'a> LenientValue<'de> for CacheEvidence<'a> {
    fn from_map<A: MapAccess<'de>>(mut map: A) -> Result<Self, A::Error> {
        let mut markers = Self::default();
        while let Some(key) = map.next_key::<Text<'de>>()? {
            let slot = match key.0.as_ref() {
                "ephemeral_5m_input_tokens" => &mut markers.five_minutes,
                "ephemeral_1h_input_tokens" => &mut markers.one_hour,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                    continue;
                }
            };
            slot.record(map.next_value()?);
        }
        Ok(markers)
    }
}

// NOTE(2026-12-26, #2795): serde_json can reject a complete object as a raw value when it contains a reserved key. Preserve the field's position for duplicate detection and require a separate syntax check before accepting the line.
fn raw_field<'de, A: MapAccess<'de>>(map: &mut A, invalid: &mut bool) -> &'de RawValue {
    map.next_value::<&RawValue>().unwrap_or_else(|_| {
        *invalid = true;
        RawValue::NULL
    })
}

#[derive(Default)]
pub(crate) struct AdvisorFields<'a> {
    fields: Vec<(Text<'a>, &'a RawValue)>,
    invalid_scalar: bool,
    pub(crate) invalid_raw: bool,
}

impl<'a, 'de: 'a> Deserialize<'de> for AdvisorFields<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Lenient::<Self>::deserialize(deserializer).map(|row| row.0)
    }
}

// NOTE(2026-12-26, #2795): A raw token preserves the decimal digits but can hide a decoding error. Check each scalar even when a duplicate makes it unusable as evidence of a copy.
impl LenientValue<'_> for () {}

impl<'a, 'de: 'a> LenientValue<'de> for AdvisorFields<'a> {
    fn from_map<A: MapAccess<'de>>(mut map: A) -> Result<Self, A::Error> {
        let mut row = Self::default();
        while let Some(key) = map.next_key::<Text<'a>>()? {
            let name = serde::de::value::StrDeserializer::<A::Error>::new(&key.0);
            let field = IterationKey::deserialize(name)?;
            if matches!(field, IterationKey::Other) {
                map.next_value::<IgnoredAny>()?;
                continue;
            }
            let value = raw_field(&mut map, &mut row.invalid_raw);
            row.invalid_scalar |= match field {
                IterationKey::Model => Lenient::<()>::deserialize(value).is_err(),
                IterationKey::InputTokens
                | IterationKey::OutputTokens
                | IterationKey::CacheCreationInputTokens
                | IterationKey::CacheReadInputTokens => {
                    oversized(value) || Lenient::<()>::deserialize(value).is_err()
                }
                IterationKey::CacheCreation
                | IterationKey::Type
                | IterationKey::Iterations
                | IterationKey::Speed
                | IterationKey::Other => false,
            };
            row.fields.push((key, value));
        }
        Ok(row)
    }
}

impl AdvisorFields<'_> {
    fn replay(&self) -> impl Deserializer<'_, Error = serde_json::Error> {
        MapDeserializer::new(self.fields.iter().map(|(key, raw)| (key.0.as_ref(), *raw)))
    }

    pub(crate) fn usage(&self) -> serde_json::Result<GuardedUsage> {
        GuardedUsage::deserialize(self.replay())
    }
}

pub(crate) enum IterationRole {
    Advisor(String),
    Malformed { message_has_usage: bool },
    MessageWithUsage,
    Other,
}

impl IterationRole {
    pub(crate) fn decode(row: &AdvisorFields<'_>) -> serde_json::Result<Self> {
        let Lenient(it) = Lenient::<Iteration<'_>>::deserialize(row.replay())?;
        let message_has_usage = it.message_has_usage();
        if row.invalid_raw || row.invalid_scalar {
            return Ok(Self::Malformed { message_has_usage });
        }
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
        if message_has_usage {
            return Ok(Self::MessageWithUsage);
        }
        // NOTE(2026-09-16, Claude Code 2.1.268, #1719): Claude Code 2.1.266 onward can write a null model on Fable 5.1 main-model iterations. Require a model only for advisor usage.
        if it.advisor
            && let Field::Unique(raw) = it.model
        {
            return Ok(match Option::<String>::deserialize(raw) {
                Ok(Some(model)) if !model.is_empty() => Self::Advisor(model),
                Ok(_) => Self::Other,
                Err(_) => Self::Malformed { message_has_usage },
            });
        }
        Ok(Self::Other)
    }
}
