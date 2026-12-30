use ccusage_core::cost::PriceTable;
use ccusage_core::{
    cost::{EntryPricing, UsageGranularity, price_entry, price_entry_on_route},
    pricing::{AgentModel, BillingRoute, MatchKind},
};
use std::{
    borrow::Cow,
    collections::HashMap,
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::Arc,
};

use jiff::tz::TimeZone as JiffTimeZone;
use serde::{
    Deserialize,
    de::value::{BorrowedStrDeserializer, MapAccessDeserializer, StringDeserializer},
};
use serde_json::{Value, value::RawValue};

use crate::{
    LoadedEntry, TokenUsageRaw, cli::CostMode, date_at, fast::LinePrefilter, stored_cost_for_mode,
};
use ccusage_adapter_common::{
    billing::{billing_route, host_provider},
    json, jsonl,
    units::UnitError,
};
use ccusage_core::{Diagnostics, Skip, SkipKind};

mod omp_fill;
mod provider_pricing;
mod replay;

use omp_fill::{
    OmpTokenCounts, RecordedTotalTokens, omp_fills_total, replay_effective_total,
    replay_total_tokens, reported_total_tokens,
};
use provider_pricing::{
    PiCostMode, PiPricingDecision, PiProviderRoute, ProviderCandidateAction, pricing_decision,
    provider_candidate_action, use_recorded_cost,
};
use replay::{copied_by_entry_id, copied_by_position, entry_links, replay_billed_cost_bits};

#[derive(Debug, Deserialize)]
struct PiLine<'a> {
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    r#type: Option<String>,
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    timestamp: Option<String>,
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    id: Option<String>,
    #[serde(borrow)]
    message: Option<WithUsage<'a, PiMessage>>,
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    provider: Option<String>,
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    model: Option<String>,
}

type PiRecord<'a> = WithUsage<'a, PiLine<'a>>;

#[derive(Debug, Deserialize)]
struct PiHeaderLine {
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    r#type: Option<String>,
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    id: Option<String>,
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    timestamp: Option<String>,
    #[serde(rename = "parentSession", default)]
    parent_session: ParentSession,
    #[serde(
        rename = "inheritedThroughEntryId",
        default,
        deserialize_with = "jsonl::non_empty_string"
    )]
    inherited_through_entry_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum ParentSession {
    #[default]
    Absent,
    Malformed,
    Path(PathBuf),
}

impl<'de> Deserialize<'de> for ParentSession {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Ok(ccusage_core::non_empty_json_string(Some(&value))
            .map_or(Self::Malformed, |path| Self::Path(PathBuf::from(path))))
    }
}

#[derive(Debug, Deserialize)]
struct PiEntryLink {
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    r#type: Option<String>,
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    id: Option<String>,
    #[serde(
        rename = "parentId",
        default,
        deserialize_with = "jsonl::non_empty_string"
    )]
    parent_id: Option<String>,
    #[serde(
        rename = "customType",
        default,
        deserialize_with = "jsonl::non_empty_string"
    )]
    custom_type: Option<String>,
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    purpose: Option<String>,
    #[serde(default, deserialize_with = "discarded_entry_branch")]
    details: Option<DiscardedEntryBranch>,
}

#[derive(Debug, Deserialize)]
struct DiscardedEntryBranch {
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    kind: Option<String>,
    #[serde(
        rename = "discardedEntryId",
        default,
        deserialize_with = "jsonl::non_empty_string"
    )]
    discarded_entry_id: Option<String>,
}

fn discarded_entry_branch<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<DiscardedEntryBranch>, D::Error> {
    Ok(Option::<Value>::deserialize(deserializer)?
        .and_then(|details| serde_json::from_value(details).ok()))
}

const DISCARDED_TURN_PURPOSE: &str = "discarded-turn";
const DISCARDED_ENTRY_BRANCH: &str = "discarded-entry-branch";

// NOTE(2026-12-17, omp 19.4.1, #2728): omp `discardEntryDurably` removes a discarded assistant turn from the journal and re-journals its billed usage as a `discarded-turn` `model_usage` entry with a new ID, followed at once by a `branch_summary` marker under the same parent that names the removed turn. A fork copied before the discard still holds the turn under its original ID.
fn discarded_turn_replacements(links: &[PiEntryLink]) -> HashMap<&str, &str> {
    links
        .windows(2)
        .filter_map(|pair| {
            let [replacement, marker] = pair else {
                return None;
            };
            let details = marker.details.as_ref()?;
            (replacement.r#type.as_deref() == Some(MODEL_USAGE)
                && replacement.purpose.as_deref() == Some(DISCARDED_TURN_PURPOSE)
                && marker.r#type.as_deref() == Some("branch_summary")
                && details.kind.as_deref() == Some(DISCARDED_ENTRY_BRANCH)
                && replacement.parent_id == marker.parent_id)
                .then_some((
                    replacement.id.as_deref()?,
                    details.discarded_entry_id.as_deref()?,
                ))
        })
        .collect()
}

#[derive(Debug, Deserialize)]
struct PiMessage {
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    role: Option<String>,
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    provider: Option<String>,
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    model: Option<String>,
}

#[derive(Debug, Default, Clone, Copy)]
enum UsageKey<'a> {
    #[default]
    Absent,
    Once(&'a RawValue),
    Repeated,
}

// NOTE(2026-12-17, pi 1.8, #2728): pi reads `usage` from one carrier per line, but serde rejects a repeated field before the carrier is known. Capturing `usage` apart from the derived fields keeps a repeated key on the other carrier from discarding the line.
#[derive(Debug)]
struct WithUsage<'a, T> {
    fields: T,
    usage: UsageKey<'a>,
}

impl<T> std::ops::Deref for WithUsage<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.fields
    }
}

impl<'de: 'a, 'a, T: Deserialize<'de>> Deserialize<'de> for WithUsage<'a, T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(WithUsageVisitor(std::marker::PhantomData))
    }
}

struct WithUsageVisitor<'a, T>(std::marker::PhantomData<(&'a (), T)>);

impl<'de: 'a, 'a, T: Deserialize<'de>> serde::de::Visitor<'de> for WithUsageVisitor<'a, T> {
    type Value = WithUsage<'a, T>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a JSON object")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        let mut usage = UsageKey::Absent;
        let fields = T::deserialize(MapAccessDeserializer::new(UsageCapture {
            map,
            usage: &mut usage,
        }))?;
        Ok(WithUsage { fields, usage })
    }
}

struct UsageCapture<'u, 'a, A> {
    map: A,
    usage: &'u mut UsageKey<'a>,
}

impl<'de: 'a, 'a, A: serde::de::MapAccess<'de>> serde::de::MapAccess<'de>
    for UsageCapture<'_, 'a, A>
{
    type Error = A::Error;

    fn next_key_seed<K: serde::de::DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, A::Error> {
        while let Some(key) = self.map.next_key::<MapKey<'de>>()? {
            if key.0 != "usage" {
                return match key.0 {
                    Cow::Borrowed(key) => seed.deserialize(BorrowedStrDeserializer::new(key)),
                    Cow::Owned(key) => seed.deserialize(StringDeserializer::new(key)),
                }
                .map(Some);
            }
            let raw = self.map.next_value::<&'a RawValue>()?;
            *self.usage = match self.usage {
                UsageKey::Absent => UsageKey::Once(raw),
                UsageKey::Once(_) | UsageKey::Repeated => UsageKey::Repeated,
            };
        }
        Ok(None)
    }

    fn next_value_seed<V: serde::de::DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> Result<V::Value, A::Error> {
        self.map.next_value_seed(seed)
    }
}

struct MapKey<'de>(Cow<'de, str>);

impl<'de> Deserialize<'de> for MapKey<'de> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(MapKeyVisitor)
    }
}

struct MapKeyVisitor;

impl<'de> serde::de::Visitor<'de> for MapKeyVisitor {
    type Value = MapKey<'de>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("an object key")
    }

    fn visit_borrowed_str<E>(self, key: &'de str) -> Result<Self::Value, E> {
        Ok(MapKey(Cow::Borrowed(key)))
    }

    fn visit_str<E>(self, key: &str) -> Result<Self::Value, E> {
        Ok(MapKey(Cow::Owned(key.to_owned())))
    }
}

#[derive(Debug)]
enum PiUsageField {
    Object(Box<PiUsage>),
    Malformed,
}

impl<'de> Deserialize<'de> for PiUsageField {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(PiUsageFieldVisitor)
    }
}

struct PiUsageFieldVisitor;

impl<'de> serde::de::Visitor<'de> for PiUsageFieldVisitor {
    type Value = PiUsageField;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        PiUsage::deserialize(serde::de::value::MapAccessDeserializer::new(map))
            .map(|usage| PiUsageField::Object(Box::new(usage)))
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
        Ok(PiUsageField::Malformed)
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(PiUsageField::Malformed)
    }

    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(PiUsageField::Malformed)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(PiUsageField::Malformed)
    }

    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(PiUsageField::Malformed)
    }

    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(PiUsageField::Malformed)
    }
}

#[derive(Debug, Default)]
enum JsNumericField {
    #[default]
    Missing,
    Null,
    Uint(u64),
    Float(f64),
    Bool(bool),
    NonNumeric,
}

impl JsNumericField {
    fn is_defined(&self) -> bool {
        !matches!(self, Self::Missing)
    }

    fn as_u64_or_zero(&self) -> u64 {
        match *self {
            Self::Uint(v) => v,
            Self::Missing | Self::Null | Self::Float(_) | Self::Bool(_) | Self::NonNumeric => 0,
        }
    }

    fn as_js_number(&self) -> Option<f64> {
        match *self {
            Self::Missing | Self::Null => Some(0.0),
            Self::Uint(v) => Some(v as f64),
            Self::Float(v) => Some(v),
            Self::Bool(b) => Some(if b { 1.0 } else { 0.0 }),
            Self::NonNumeric => None,
        }
    }

    fn is_exact_u64_or_null(&self) -> bool {
        matches!(self, Self::Missing | Self::Null | Self::Uint(_))
    }
}

fn js_numeric_field<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<JsNumericField, D::Error> {
    Ok(match Option::<Value>::deserialize(deserializer)? {
        None => JsNumericField::Null,
        Some(Value::Number(number)) => {
            if let Some(u) = number.as_u64() {
                JsNumericField::Uint(u)
            } else if let Some(f) = number.as_f64() {
                JsNumericField::Float(f)
            } else {
                JsNumericField::NonNumeric
            }
        }
        Some(Value::Bool(b)) => JsNumericField::Bool(b),
        Some(_) => JsNumericField::NonNumeric,
    })
}

#[derive(Debug, Default, Deserialize)]
struct PiUsage {
    #[serde(default, deserialize_with = "js_numeric_field")]
    input: JsNumericField,
    #[serde(default, deserialize_with = "js_numeric_field")]
    output: JsNumericField,
    #[serde(rename = "cacheRead", default, deserialize_with = "js_numeric_field")]
    cache_read: JsNumericField,
    #[serde(rename = "cacheWrite", default, deserialize_with = "js_numeric_field")]
    cache_write: JsNumericField,
    #[serde(
        rename = "totalTokens",
        default,
        deserialize_with = "recorded_total_tokens"
    )]
    total_tokens: RecordedTotalTokens,
    #[serde(default, deserialize_with = "cost_object")]
    cost: Option<PiCost>,
    #[serde(default, deserialize_with = "jsonl::lenient_object")]
    orchestration: Option<PiOrchestrationUsage>,
}

impl PiUsage {
    fn is_complete_for_omp(&self) -> bool {
        self.input.is_defined()
            && self.output.is_defined()
            && self.cache_read.is_defined()
            && self.cache_write.is_defined()
            && self.total_tokens != RecordedTotalTokens::Missing
            && self.cost.as_ref().is_some_and(PiCost::is_complete_for_omp)
    }

    fn omp_token_counts(&self) -> OmpTokenCounts {
        let orchestration = self.orchestration.as_ref();
        OmpTokenCounts {
            input: self.input.as_u64_or_zero(),
            output: self.output.as_u64_or_zero(),
            cache_read: self.cache_read.as_u64_or_zero(),
            cache_write: self.cache_write.as_u64_or_zero(),
            orchestration_input: orchestration.map_or(0, |o| o.input.as_u64_or_zero()),
            orchestration_cache_read: orchestration.map_or(0, |o| o.cache_read.as_u64_or_zero()),
            orchestration_output: orchestration.map_or(0, |o| o.output.as_u64_or_zero()),
        }
    }

    fn all_sum_components_are_exact_u64(&self) -> bool {
        let orchestration = self.orchestration.as_ref();
        self.input.is_exact_u64_or_null()
            && self.output.is_exact_u64_or_null()
            && self.cache_read.is_exact_u64_or_null()
            && self.cache_write.is_exact_u64_or_null()
            && orchestration.is_none_or(|o| {
                o.input.is_exact_u64_or_null()
                    && o.cache_read.is_exact_u64_or_null()
                    && o.output.is_exact_u64_or_null()
            })
    }

    fn js_filled_total_tokens(&self) -> u64 {
        let orchestration = self.orchestration.as_ref();
        let terms = [
            self.input.as_js_number(),
            self.output.as_js_number(),
            self.cache_read.as_js_number(),
            self.cache_write.as_js_number(),
            orchestration.map_or(Some(0.0), |o| o.input.as_js_number()),
            orchestration.map_or(Some(0.0), |o| o.cache_read.as_js_number()),
            orchestration.map_or(Some(0.0), |o| o.output.as_js_number()),
        ];
        let mut sum = 0.0_f64;
        for term in terms {
            let Some(value) = term else {
                return 0;
            };
            sum += value;
        }
        if !sum.is_finite()
            || sum < 0.0
            || sum.fract() != 0.0
            || sum >= 18_446_744_073_709_551_616.0
        {
            return 0;
        }
        sum as u64
    }
}

#[derive(Debug, Default, Deserialize)]
struct PiOrchestrationUsage {
    #[serde(default, deserialize_with = "js_numeric_field")]
    input: JsNumericField,
    #[serde(default, deserialize_with = "js_numeric_field")]
    output: JsNumericField,
    #[serde(rename = "cacheRead", default, deserialize_with = "js_numeric_field")]
    cache_read: JsNumericField,
}

fn recorded_total_tokens<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<RecordedTotalTokens, D::Error> {
    Ok(match Option::<Value>::deserialize(deserializer)? {
        None => RecordedTotalTokens::Null,
        Some(value) => value
            .as_u64()
            .map_or(RecordedTotalTokens::Invalid, RecordedTotalTokens::Value),
    })
}

#[derive(Debug, Default)]
enum PiCostField {
    #[default]
    Missing,
    Null,
    Invalid,
    Value(f64),
}

impl PiCostField {
    fn is_defined(&self) -> bool {
        !matches!(self, Self::Missing)
    }

    fn is_present_non_null(&self) -> bool {
        matches!(self, Self::Invalid | Self::Value(_))
    }

    fn as_f64(&self) -> Option<f64> {
        match *self {
            Self::Value(v) => Some(v),
            Self::Missing | Self::Null | Self::Invalid => None,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct PiCost {
    #[serde(default, deserialize_with = "cost_field")]
    total: PiCostField,
    #[serde(default, deserialize_with = "cost_field")]
    input: PiCostField,
    #[serde(default, deserialize_with = "cost_field")]
    output: PiCostField,
    #[serde(rename = "cacheRead", default, deserialize_with = "cost_field")]
    cache_read: PiCostField,
    #[serde(rename = "cacheWrite", default, deserialize_with = "cost_field")]
    cache_write: PiCostField,
}

impl PiCost {
    fn total(&self) -> Option<f64> {
        self.total.as_f64()
    }

    fn is_complete_for_omp(&self) -> bool {
        self.input.is_defined()
            && self.output.is_defined()
            && self.cache_read.is_defined()
            && self.cache_write.is_defined()
            && self.total.is_defined()
    }
}

fn cost_object<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<PiCost>, D::Error> {
    deserializer.deserialize_any(PiCostVisitor)
}

struct PiCostVisitor;

impl<'de> serde::de::Visitor<'de> for PiCostVisitor {
    type Value = Option<PiCost>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        PiCost::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Some)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
        Ok(None)
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(None)
    }
}

fn cost_field<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<PiCostField, D::Error> {
    match Option::<&RawValue>::deserialize(deserializer)? {
        None => Ok(PiCostField::Null),
        Some(raw) => Ok(match json_number(raw)? {
            Some(value) => PiCostField::Value(value),
            None => PiCostField::Invalid,
        }),
    }
}

// NOTE(2026-12-14, omp 19.4.1, #2728): serde_json's default float parser reads some decimals one ULP off, such as the 0.00019500000000000002 omp writes for 0.000125 + 0.00007000000000000001, and fork matching compares that total with the sum of the parsed components bit for bit. std parses correctly rounded, as JSON.parse does; serde_json's `float_roundtrip` would too, but adds 231 KB to the binary.
fn json_number<E: serde::de::Error>(raw: &RawValue) -> Result<Option<f64>, E> {
    match raw.get().parse::<f64>() {
        Ok(number) if !number.is_finite() => Err(E::custom("cost number out of f64 range")),
        number => Ok(number.ok()),
    }
}

// NOTE(2026-12-14, omp 19.4.1, #2728): omp `normalizeAssistantUsage` fills a missing or null cost `total` of an assistant message with the JavaScript sum `input + output + cacheRead + cacheWrite` (missing ones as 0) when it loads a session, and its forks are written from that loaded history. Only fork matching reads the filled total, so a copy still matches its original while reports keep the recorded total.
fn omp_filled_cost_total(cost: Option<&PiCost>, complete_for_omp: bool) -> Option<f64> {
    if complete_for_omp {
        return cost.and_then(PiCost::total);
    }
    let Some(cost) = cost else {
        return Some(0.0);
    };
    if cost.total.is_present_non_null() {
        return cost.total();
    }
    Some(
        [
            cost.input.as_f64(),
            cost.output.as_f64(),
            cost.cache_read.as_f64(),
            cost.cache_write.as_f64(),
        ]
        .into_iter()
        .flatten()
        .sum(),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PiSessionHeader {
    pub(crate) session_id: Option<String>,
    pub(crate) parent_session: ParentSession,
    pub(crate) timestamp: Option<crate::TimestampMs>,
    inherited_through_entry_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PiUsageSignature {
    timestamp: crate::TimestampMs,
    model: Option<String>,
    input_tokens: u64,
    output_tokens: u64,
    cache_creation_input_tokens: u64,
    cache_read_input_tokens: u64,
    effective_total_tokens: u64,
    billed_cost_bits: Option<u64>,
    carrier: UsageCarrier,
}

impl PiUsageSignature {
    fn matches_ignoring_carrier_and_billed_cost(&self, other: &Self) -> bool {
        let Self {
            timestamp,
            model,
            input_tokens,
            output_tokens,
            cache_creation_input_tokens,
            cache_read_input_tokens,
            effective_total_tokens,
            billed_cost_bits: _,
            carrier: _,
        } = self;
        *timestamp == other.timestamp
            && *model == other.model
            && *input_tokens == other.input_tokens
            && *output_tokens == other.output_tokens
            && *cache_creation_input_tokens == other.cache_creation_input_tokens
            && *cache_read_input_tokens == other.cache_read_input_tokens
            && *effective_total_tokens == other.effective_total_tokens
    }
}

struct PiUsageRecord {
    signature: PiUsageSignature,
    entry_id: Option<String>,
    replaces_entry_id: Option<String>,
    line_index: usize,
    reported: bool,
}

enum PiEntryLinks {
    Absent,
    Linked(HashMap<String, Option<String>>),
    Invalid,
}

pub(crate) struct PiLoadedEntry {
    pub(crate) entry: LoadedEntry,
    source_timestamp: String,
    source_entry_id: Option<String>,
    carrier: UsageCarrier,
}

impl std::ops::Deref for PiLoadedEntry {
    type Target = LoadedEntry;

    fn deref(&self) -> &Self::Target {
        &self.entry
    }
}

pub(crate) struct PiSessionData {
    pub(crate) header: Option<PiSessionHeader>,
    usage: Vec<PiUsageRecord>,
    usage_complete: bool,
    inherited_usage: usize,
    entry_links: PiEntryLinks,
    pub(crate) entries: Vec<PiLoadedEntry>,
}

pub(crate) struct ReplayPrefix {
    pub(crate) reported: usize,
    pub(crate) complete: bool,
}

impl PiSessionData {
    pub(crate) fn has_replay_history(&self) -> bool {
        !self.usage.is_empty()
    }

    pub(crate) fn matching_replay_prefix(
        &self,
        child: &Self,
        fork_timestamp: crate::TimestampMs,
    ) -> Option<ReplayPrefix> {
        let copied = match (&self.entry_links, &child.entry_links) {
            (PiEntryLinks::Invalid, _) | (_, PiEntryLinks::Invalid) => return None,
            // NOTE(2026-12-14, pi 1.8.0, #2728): pi `createBranchedSession` copies the path to any entry into a fork and keeps the copied entry IDs. Matching by ID finds those copies however the parent branched afterwards, and never takes a new child entry for an uncopied parent entry that has the same usage.
            // NOTE(2026-12-14, omp 19.4.1, #2728): omp forks copy the whole parent file with its entry IDs. The same ID match finds those copies.
            // NOTE(2026-12-17, omp 19.4.1, #2728): omp's short random entry IDs are unique only within one journal, so separately migrated files can reuse an ID for a different entry. A real copy keeps its whole ancestor chain, so only a shared root entry proves shared history.
            (PiEntryLinks::Linked(parent_links), PiEntryLinks::Linked(child_links))
                if child_links.iter().any(|(id, parent)| {
                    parent.is_none() && parent_links.get(id).is_some_and(Option::is_none)
                }) =>
            {
                copied_by_entry_id
            }
            // NOTE(2026-12-14, omp 19.4.1, #2728): omp gives a version 1 session random entry IDs both when it forks it and when it resumes and saves the original, so the two files share no ID. Their copies then line up only by file order, as in sessions without IDs.
            _ => copied_by_position,
        };
        let copied = copied(
            &child.usage,
            child.inherited_usage,
            &self.usage,
            fork_timestamp,
        );
        Some(ReplayPrefix {
            reported: child.usage[..copied]
                .iter()
                .filter(|usage| usage.reported)
                .count(),
            complete: child.usage_complete
                && child.has_replay_history()
                && copied == child.usage.len(),
        })
    }
}

pub(crate) fn read_session_file_data_for_store_with_diagnostics(
    path: &Path,
    store_root: &Path,
    tz: &JiffTimeZone,
    mode: CostMode,
    pricing: PriceTable<'_>,
    store_name: &str,
    diagnostics: &Diagnostics,
) -> std::result::Result<PiSessionData, UnitError> {
    read_session_file_data_with_context(
        path,
        tz,
        mode,
        pricing,
        PiStoreContext {
            root: store_root,
            name: store_name,
        },
        diagnostics,
    )
}

pub(crate) fn read_session_header(
    path: &Path,
    diagnostics: &Diagnostics,
) -> std::result::Result<PiSessionData, UnitError> {
    // NOTE(2026-12-03, #2629): omp writes a fixed-width title line before the session header. Reading only the first line would miss the header.
    let header = jsonl::read(
        path,
        Some(diagnostics),
        jsonl::ReadPolicy {
            probe: true,
            ..jsonl::ReadPolicy::PLAIN
        },
        |line, _, _| match parse_session_header(line.bytes()) {
            Some(header) => ControlFlow::Break(Some(header)),
            None if is_title_line(line.bytes()) => ControlFlow::Continue(()),
            None => ControlFlow::Break(None),
        },
    )?;
    Ok(PiSessionData {
        header: header.flatten(),
        usage: Vec::new(),
        usage_complete: false,
        inherited_usage: 0,
        entry_links: PiEntryLinks::Absent,
        entries: Vec::new(),
    })
}

#[derive(Clone, Copy)]
struct PiStoreContext<'a> {
    root: &'a Path,
    name: &'a str,
}

fn read_session_file_data_with_context(
    path: &Path,
    tz: &JiffTimeZone,
    mode: CostMode,
    pricing: PriceTable<'_>,
    context: PiStoreContext<'_>,
    diagnostics: &Diagnostics,
) -> std::result::Result<PiSessionData, UnitError> {
    let project: Arc<str> = extract_project_for_store(path, context.root).into();
    let session_id: Arc<str> = extract_session_id(path).into();
    let mut header = None;
    let mut leading = true;
    let mut links = Vec::new();
    let mut inherited_marker_end = None;
    let mut tan_boundary_line = None;
    let prefilter = LinePrefilter::any(&[br#""usage""#, br#""assistant""#]);
    let mut entries = Vec::new();
    let mut usage_records = Vec::new();
    let mut usage_complete = true;

    jsonl::read_file(path, diagnostics, |line, diagnostics| {
        // NOTE(2026-12-03, #2629): omp writes a fixed-width title line before the session header, so the header is not line 0. Skip leading title lines to find it, and keep the title slot out of the entry links.
        if leading {
            match parse_session_header(line.bytes()) {
                Some(parsed) => {
                    header = Some(parsed);
                    leading = false;
                }
                None if is_title_line(line.bytes()) => {}
                None => leading = false,
            }
        }
        let link = header
            .as_ref()
            .and_then(|_| line.decode::<PiEntryLink>().ok());
        let unchecked = header.is_some() && link.is_none();
        if let Some(link) = link
            && !matches!(link.r#type.as_deref(), Some("session" | "title"))
        {
            if link.r#type.as_deref() == Some("custom")
                && link.custom_type.as_deref() == Some(TAN_FORK_BOUNDARY)
            {
                tan_boundary_line = Some(line.index);
            }
            if inherited_marker_end.is_none()
                && let Some(id) = link.id.as_deref()
                && header
                    .as_ref()
                    .and_then(|header| header.inherited_through_entry_id.as_deref())
                    == Some(id)
            {
                inherited_marker_end = Some(line.index + 1);
            }
            links.push(link);
        }
        if !line.selected(Some(&prefilter)) {
            // NOTE(2026-12-26, #2635): A partial write can end before either usage marker appears. Successful link decoding already checked the syntax of ordinary journal lines.
            if unchecked && line.selected(None) && line.decode::<serde::de::IgnoredAny>().is_err() {
                usage_complete = false;
            }
            return;
        }
        let Some(mut record) =
            line.record::<PiRecord<'_>>(path, diagnostics, Some(is_pi_usage_envelope))
        else {
            usage_complete = usage_complete && rejected_non_usage(line);
            return;
        };
        let number = line.number();
        let timestamp_text = record.fields.timestamp.take();
        let Some(call) = pi_call_usage(&record) else {
            return;
        };
        let mut reject_usage = |detail: &'static str| {
            usage_complete = false;
            diagnostics.record(Skip::record(path, number, SkipKind::InvalidData, detail));
        };
        let carrier = call.carrier;
        let usage_value = match call.usage {
            UsageKey::Once(raw) => serde_json::from_str::<PiUsageField>(raw.get()).map(Some),
            UsageKey::Repeated => {
                reject_usage("pi usage appears more than once");
                return;
            }
            UsageKey::Absent => Ok(None),
        };
        let usage_value = match usage_value {
            Ok(Some(PiUsageField::Object(usage))) => *usage,
            Ok(Some(PiUsageField::Malformed)) => {
                reject_usage("pi usage is not an object");
                return;
            }
            Err(_) => {
                reject_usage("pi usage fields do not decode");
                return;
            }
            // NOTE(2026-12-14, omp 19.4.1, #2728): omp `normalizeAssistantUsage` also gives an assistant message without `usage` zero usage when it loads a session, so a fork copies it as a zero-token record. Reading the original as the same zero record keeps the copied history aligned.
            Ok(None) if call.omp_fills_usage => PiUsage::default(),
            Ok(None) => return,
        };
        let raw_model = call.model;
        let input = usage_value.input.as_u64_or_zero();
        let output = usage_value.output.as_u64_or_zero();
        let cache_read = usage_value.cache_read.as_u64_or_zero();
        let cache_create = usage_value.cache_write.as_u64_or_zero();
        let counts = usage_value.omp_token_counts();
        let complete_for_omp = usage_value.is_complete_for_omp();
        let total = reported_total_tokens(usage_value.total_tokens);
        let usage = TokenUsageRaw {
            input_tokens: input,
            output_tokens: output,
            cache_creation_input_tokens: cache_create,
            cache_read_input_tokens: cache_read,
            speed: None,
            cache_creation: None,
        };
        let additional = ccusage_core::AdditionalTokens::from_total(usage, 0, total);
        let Some(counted_tokens) =
            ccusage_core::checked_total_usage_tokens(usage, additional.report_remainder)
        else {
            reject_usage("Pi token counts exceed the u64 range");
            return;
        };
        let parsed_timestamp = timestamp_text
            .as_deref()
            .and_then(crate::parse_ts_timestamp);
        let display_cost = usage_value.cost.as_ref().and_then(PiCost::total);
        let identity = raw_model.map(|model| AgentModel::new(context.name, model));
        let override_candidate = identity
            .as_ref()
            .and_then(|model| model.overriding_candidate(pricing.as_map()));
        let mut route_state: Option<PiRouteState> = None;
        let has_provider_override = override_candidate.is_none()
            && pricing
                .as_map()
                .filter(|map| map.has_user_overrides())
                .is_some_and(|map| {
                    route_state
                        .get_or_insert_with(|| PiRouteState::resolve(call.provider, raw_model))
                        .provider_model
                        .as_deref()
                        .is_some_and(|model| map.has_user_override(model))
                });
        let has_override = override_candidate.is_some() || has_provider_override;
        let source_cost = source_cost_for_mode(display_cost, mode, has_override);
        let needs_route_pricing = |recorded_cost: Option<f64>| {
            !use_recorded_cost(
                pi_cost_mode(mode),
                is_valid_recorded_cost(recorded_cost),
                has_override,
            )
        };
        let mut price = |recorded_cost: Option<f64>| {
            let valid_recorded = is_valid_recorded_cost(recorded_cost);
            if !needs_route_pricing(recorded_cost) {
                let priced = price_entry(
                    EntryPricing {
                        granularity: UsageGranularity::Request,
                        usage,
                        reasoning_tokens: 0,
                        reported_model: identity.as_ref().map(AgentModel::display),
                        candidates: &[],
                        stored_cost: recorded_cost,
                        timestamp: parsed_timestamp,
                    },
                    pricing,
                );
                return (priced.cost, priced.missing_pricing, priced.estimated);
            }
            let PiRouteState {
                route,
                provider_route,
                provider_model,
            } = route_state.get_or_insert_with(|| PiRouteState::resolve(call.provider, raw_model));
            let decision = pricing_decision(
                pi_cost_mode(mode),
                valid_recorded,
                has_override,
                *provider_route,
            );
            let mut candidates = Vec::with_capacity(4);
            if let Some(candidate) = override_candidate {
                candidates.push(candidate);
            }
            if let Some(model) = identity.as_ref() {
                let [display, raw] = model.candidates();
                candidates.push(display);
                if let Some(qualified) = provider_model.as_deref() {
                    candidates.push((qualified, MatchKind::Exact));
                }
                candidates.push(raw);
            }
            let entry_pricing = EntryPricing {
                granularity: UsageGranularity::Request,
                usage,
                reasoning_tokens: 0,
                reported_model: identity.as_ref().map(AgentModel::display),
                candidates: &candidates,
                stored_cost: None,
                timestamp: parsed_timestamp,
            };
            let priced = match (decision, *route) {
                (
                    PiPricingDecision::CalculateDirect
                    | PiPricingDecision::CalculateHost
                    | PiPricingDecision::CalculateForeign,
                    Some(route),
                ) => price_entry_on_route(entry_pricing, route, pricing),
                _ => price_entry(entry_pricing, pricing),
            };
            (priced.cost, priced.missing_pricing, priced.estimated)
        };
        let (cost, missing_pricing, estimated_pricing) = price(display_cost);
        let reported = counted_tokens > 0 || cost > 0.0;
        let Some((timestamp_text, timestamp)) = timestamp_text.zip(parsed_timestamp) else {
            usage_complete = false;
            if reported {
                diagnostics.record(Skip::record(
                    path,
                    number,
                    SkipKind::InvalidTimestamp,
                    "pi usage has no valid timestamp",
                ));
            }
            return;
        };
        let extra_total_tokens = additional.report_remainder;
        if header.is_some() {
            let (replay_total, effective_total_tokens) = if omp_fills_total(
                usage_value.total_tokens,
                call.omp_fills_usage,
                complete_for_omp,
            ) && !usage_value
                .all_sum_components_are_exact_u64()
            {
                let js_total = usage_value.js_filled_total_tokens();
                (
                    js_total,
                    replay_effective_total(
                        RecordedTotalTokens::Value(js_total),
                        counts,
                        false,
                        true,
                    ),
                )
            } else {
                (
                    replay_total_tokens(
                        usage_value.total_tokens,
                        counts,
                        call.omp_fills_usage,
                        complete_for_omp,
                    ),
                    replay_effective_total(
                        usage_value.total_tokens,
                        counts,
                        call.omp_fills_usage,
                        complete_for_omp,
                    ),
                )
            };
            let replay_additional =
                ccusage_core::AdditionalTokens::from_total(usage, 0, replay_total);
            let replay_cost = match call
                .omp_fills_usage
                .then(|| omp_filled_cost_total(usage_value.cost.as_ref(), complete_for_omp))
            {
                Some(filled) if filled != display_cost => price(filled).0,
                _ => cost,
            };
            usage_records.push(PiUsageRecord {
                signature: PiUsageSignature {
                    timestamp,
                    model: raw_model.map(str::to_owned),
                    input_tokens: usage.input_tokens,
                    output_tokens: replay_additional.replay_counts(usage.output_tokens).0,
                    cache_creation_input_tokens: usage.cache_creation_input_tokens,
                    cache_read_input_tokens: usage.cache_read_input_tokens,
                    effective_total_tokens,
                    billed_cost_bits: replay_billed_cost_bits(mode, replay_cost),
                    carrier,
                },
                entry_id: record.id.clone(),
                replaces_entry_id: None,
                line_index: line.index,
                reported,
            });
        }
        // NOTE(2026-12-14, omp 19.4.1, #2728): omp `/tan` zeroes the cost of a zero-token copy whose original has a positive cost, so only the parent reports that record. Fork matching keeps unreported records so the copied history still lines up.
        if !reported {
            return;
        }
        let missing_pricing_model = missing_pricing
            .then(|| {
                raw_model.map(|model| crate::model_aliases::resolve_model_name(model).into_owned())
            })
            .flatten();
        let stored_cost = stored_cost_for_mode(source_cost, mode);
        let model = identity.map(AgentModel::into_display);
        entries.push(PiLoadedEntry {
            source_timestamp: timestamp_text,
            source_entry_id: record.fields.id,
            carrier,
            entry: LoadedEntry {
                date: date_at(timestamp, tz),
                timestamp,
                project: Arc::clone(&project),
                session_id: Arc::clone(&session_id),
                project_path: Arc::clone(&project),
                cost,
                extra_total_tokens,
                credits: None,
                message_count: None,
                model,
                usage,
                message_id: None,
                version: None,
                recorded_cost: display_cost,
                usage_limit_reset_time: None,
                missing_pricing_model,
                estimated_pricing,
                stored_cost,
            },
        });
    })?;
    // NOTE(2026-12-03, omp 19.4.1, #2629): omp ignores a header marker that names no entry in the file and does not fall back to the legacy `/tan` boundary. Doing the same keeps those copies counted instead of suppressing calls the marker does not cover.
    let inherited_end = match header
        .as_ref()
        .and_then(|header| header.inherited_through_entry_id.as_ref())
    {
        Some(_) => inherited_marker_end,
        None => tan_boundary_line,
    };
    let replacements = discarded_turn_replacements(&links);
    if !replacements.is_empty() {
        for usage in &mut usage_records {
            usage.replaces_entry_id = usage
                .entry_id
                .as_deref()
                .and_then(|id| replacements.get(id))
                .map(|&id| id.to_owned());
        }
    }
    let inherited_usage = inherited_end.map_or(0, |end| {
        usage_records.partition_point(|usage| usage.line_index < end)
    });
    Ok(PiSessionData {
        header,
        entry_links: entry_links(links),
        usage: usage_records,
        usage_complete,
        inherited_usage,
        entries,
    })
}

fn parse_session_header(line: &[u8]) -> Option<PiSessionHeader> {
    let header = json::parse::<PiHeaderLine>(line).ok()?;
    (header.r#type.as_deref() == Some("session")).then(|| PiSessionHeader {
        session_id: header.id,
        parent_session: header.parent_session,
        inherited_through_entry_id: header.inherited_through_entry_id,
        timestamp: header
            .timestamp
            .as_deref()
            .and_then(crate::parse_ts_timestamp),
    })
}

const TAN_FORK_BOUNDARY: &str = "tan-fork-boundary";

fn is_title_line(line: &[u8]) -> bool {
    json::JsonText::new(line)
        .parse::<PiLine<'_>>()
        .is_ok_and(|parsed| parsed.r#type.as_deref() == Some("title"))
}

const MODEL_USAGE: &str = "model_usage";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum UsageCarrier {
    Assistant,
    ToolResult,
    ModelUsage,
    UsageEntry,
    Compaction,
    BranchSummary,
}

impl UsageCarrier {
    fn is_message(self) -> bool {
        matches!(self, Self::Assistant | Self::ToolResult)
    }
}

fn usage_carrier(record_type: Option<&str>, role: Option<&str>) -> Option<UsageCarrier> {
    match record_type {
        // NOTE(2026-12-14, pi 1.8, #2711): pi's own totals (`getUsageCostBreakdown`) also count nested model work that a tool reports on its `toolResult` message. That message names no model.
        None | Some("message") => match role {
            Some("assistant") => Some(UsageCarrier::Assistant),
            Some("toolResult") => Some(UsageCarrier::ToolResult),
            _ => None,
        },
        // NOTE(2026-12-05, omp 19.4.1, #2636): omp journals off-transcript calls such as title generation and judges as `model_usage` entries with top-level `model` and `usage`, and its stats count them as assistant calls. A `/tan` clone zeroes their cost like assistant messages, so they join the same fork-replay matching.
        // NOTE(2026-12-14, pi 1.8, #2711): pi records side calls such as cache warming and extension calls through `pi.appendUsage()` as `usage` entries shaped the same way. Its session totals also count the model-less `usage` of `compaction` and `branch_summary` summaries.
        Some(MODEL_USAGE) => Some(UsageCarrier::ModelUsage),
        Some("usage") => Some(UsageCarrier::UsageEntry),
        Some("compaction") => Some(UsageCarrier::Compaction),
        Some("branch_summary") => Some(UsageCarrier::BranchSummary),
        Some(_) => None,
    }
}

struct PiCall<'a> {
    carrier: UsageCarrier,
    provider: Option<&'a str>,
    model: Option<&'a str>,
    usage: UsageKey<'a>,
    omp_fills_usage: bool,
}

fn pi_call_usage<'a>(record: &'a PiRecord<'a>) -> Option<PiCall<'a>> {
    let role = record
        .message
        .as_ref()
        .and_then(|message| message.role.as_deref());
    let carrier = usage_carrier(record.r#type.as_deref(), role)?;
    if carrier.is_message() {
        let message = record.message.as_ref()?;
        Some(PiCall {
            carrier,
            provider: message.provider.as_deref(),
            model: message.model.as_deref(),
            usage: message.usage,
            omp_fills_usage: carrier == UsageCarrier::Assistant,
        })
    } else {
        Some(PiCall {
            carrier,
            provider: record.provider.as_deref(),
            model: record.model.as_deref(),
            usage: record.usage,
            omp_fills_usage: false,
        })
    }
}

#[cold]
fn rejected_non_usage(line: jsonl::Line<'_>) -> bool {
    #[derive(Deserialize)]
    struct Kind {
        #[serde(default, deserialize_with = "jsonl::non_empty_string")]
        r#type: Option<String>,
    }

    #[derive(Deserialize)]
    struct Envelope {
        message: Role,
    }

    #[derive(Deserialize)]
    struct Role {
        role: String,
    }

    // NOTE(2026-12-26, #2635): The prefilter also selects custom records containing the string "assistant". Only a unique type and, for messages, a unique role can rule out usage after decoding fails.
    let Ok(kind) = line.decode::<Kind>() else {
        return false;
    };
    let kind = kind.r#type.as_deref();
    match kind {
        None | Some("message") => line
            .decode::<Envelope>()
            .is_ok_and(|row| usage_carrier(kind, Some(row.message.role.trim())).is_none()),
        Some(_) => usage_carrier(kind, None).is_none(),
    }
}

fn is_pi_usage_envelope(value: &Value) -> bool {
    let message = value.get("message");
    let role = message
        .and_then(|message| message.get("role"))
        .and_then(Value::as_str);
    match usage_carrier(value.get("type").and_then(Value::as_str), role) {
        Some(carrier) if carrier.is_message() => {
            message.is_some_and(|message| message.get("usage").is_some())
        }
        Some(_) => value.get("usage").is_some(),
        None => false,
    }
}

fn extract_session_id(path: &Path) -> String {
    let filename = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("unknown");
    filename
        .split_once('_')
        .map_or(filename, |(_, session)| session)
        .to_string()
}

fn extract_project_for_store(path: &Path, store_root: &Path) -> String {
    path.parent()
        .and_then(|parent| parent.strip_prefix(store_root).ok())
        .and_then(|relative| relative.components().next())
        .map_or_else(
            || "unknown".to_string(),
            |project| project.as_os_str().to_string_lossy().into_owned(),
        )
}

const fn pi_cost_mode(mode: CostMode) -> PiCostMode {
    match mode {
        CostMode::Display => PiCostMode::Display,
        CostMode::Auto => PiCostMode::Auto,
        CostMode::Calculate => PiCostMode::Calculate,
    }
}

fn is_valid_recorded_cost(cost: Option<f64>) -> bool {
    cost.is_some_and(|cost| cost.is_finite() && cost >= 0.0)
}

struct PiRouteState {
    route: Option<BillingRoute>,
    provider_route: PiProviderRoute,
    provider_model: Option<String>,
}

impl PiRouteState {
    fn resolve(provider: Option<&str>, raw_model: Option<&str>) -> Self {
        let route = billing_route(provider);
        let provider_route = classify_provider_route(route);
        let provider_model = provider_qualified_model(provider, raw_model, route, provider_route);
        Self {
            route,
            provider_route,
            provider_model,
        }
    }
}

const fn classify_provider_route(route: Option<BillingRoute>) -> PiProviderRoute {
    match route {
        None => PiProviderRoute::Unrouted,
        Some(BillingRoute::Direct(_)) => PiProviderRoute::DirectVendor,
        Some(BillingRoute::Host(_)) => PiProviderRoute::FollowingHost,
        Some(BillingRoute::Foreign) => PiProviderRoute::ForeignHost,
    }
}

fn same_provider_spelling(left: &str, right: &str) -> bool {
    left.len() == right.len()
        && left.bytes().zip(right.bytes()).all(|(left, right)| {
            left.eq_ignore_ascii_case(&right)
                || matches!((left, right), (b'-', b'_') | (b'_', b'-'))
        })
}

fn provider_qualified_model(
    provider: Option<&str>,
    raw_model: Option<&str>,
    route: Option<BillingRoute>,
    provider_route: PiProviderRoute,
) -> Option<String> {
    let raw_provider = provider?.trim();
    let prefix: Cow<'static, str> = match route? {
        BillingRoute::Direct(vendor) => {
            Cow::Borrowed(if raw_provider.eq_ignore_ascii_case("gemini") {
                "gemini"
            } else {
                vendor
            })
        }
        BillingRoute::Host(_) | BillingRoute::Foreign => host_provider(raw_provider)
            .map(Cow::Borrowed)
            .unwrap_or_else(|| Cow::Owned(raw_provider.to_ascii_lowercase().replace('-', "_"))),
    };
    let existing_suffix = raw_model.and_then(|model| {
        let (segment, rest) = model.split_once('/')?;
        ((same_provider_spelling(segment, prefix.as_ref())
            || same_provider_spelling(segment, raw_provider))
            && !rest.is_empty())
        .then_some(rest)
    });
    match provider_candidate_action(
        raw_model.is_some(),
        provider_route,
        existing_suffix.is_some(),
    ) {
        ProviderCandidateAction::None => None,
        ProviderCandidateAction::CanonicalizeExistingPrefix => {
            Some(format!("{prefix}/{}", existing_suffix?))
        }
        ProviderCandidateAction::PrependPrefix => Some(format!("{prefix}/{}", raw_model?)),
    }
}

fn source_cost_for_mode(
    display_cost: Option<f64>,
    mode: CostMode,
    has_override: bool,
) -> Option<f64> {
    if use_recorded_cost(
        pi_cost_mode(mode),
        is_valid_recorded_cost(display_cost),
        has_override,
    ) {
        display_cost
    } else {
        match mode {
            CostMode::Auto => None,
            CostMode::Calculate | CostMode::Display => display_cost,
        }
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PiEntryId<'a> {
    pub(crate) usage: PiUsageKey<'a>,
    pub(crate) source_entry_id: Option<&'a str>,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PiUsageKey<'a> {
    project: &'a str,
    session_id: &'a str,
    timestamp: &'a str,
    model: Option<&'a str>,
    tokens: [u64; 5],
    cost_bits: u64,
    carrier: UsageCarrier,
}

pub(crate) fn entry_id(entry: &PiLoadedEntry) -> PiEntryId<'_> {
    let usage = entry.usage;
    let (output_tokens, remainder) = ccusage_core::AdditionalTokens {
        reasoning: 0,
        report_remainder: entry.extra_total_tokens,
    }
    .replay_counts(usage.output_tokens);
    PiEntryId {
        usage: PiUsageKey {
            project: &entry.project,
            session_id: &entry.session_id,
            timestamp: &entry.source_timestamp,
            model: entry.model.as_deref(),
            tokens: [
                usage.input_tokens,
                output_tokens,
                usage.cache_creation_input_tokens,
                usage.cache_read_input_tokens,
                remainder,
            ],
            cost_bits: entry.cost.to_bits(),
            carrier: entry.carrier,
        },
        source_entry_id: entry.source_entry_id.as_deref(),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod pricing_identity_tests {
    use super::*;

    #[test]
    fn adapter_pricing_identity() {
        let fixture = ccusage_test_support::fs_fixture!({
            "sessions/p/s.jsonl": r#"{"type":"message","timestamp":"2026-11-17T10:00:00Z","message":{"role":"assistant","model":"gpt-5.2","usage":{"input":1000,"output":0}}}"#
        });
        ccusage_test_support::install_pricing_snapshots();
        let pricing = ccusage_core::PricingMap::load_embedded();
        let rows = read_session_file_data_for_store_with_diagnostics(
            &fixture.path("sessions/p/s.jsonl"),
            &fixture.path("sessions"),
            &JiffTimeZone::UTC,
            CostMode::Calculate,
            PriceTable::Calculate(&pricing),
            "pi",
            &Diagnostics::new("pi"),
        )
        .unwrap()
        .entries;
        assert_eq!(rows[0].model.as_deref(), Some("[pi] gpt-5.2"));
        assert!((rows[0].cost - 0.00175).abs() < 1e-12);
    }
}
