use std::{borrow::Cow, sync::Arc};

use ccusage_adapter_common::json::JsonText;
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
};

use crate::{
    GuardedUsage, IteratedTokenUsage, Nullable, Rejection, TimestampMs, TokenUsageRaw,
    advisor::AdvisorLookup,
    cli::IsoDate,
    dedupe::{DedupEntry, DedupKey, Request},
    non_null,
    usage_wire::{Text, deserialize_borrowed_usage_line},
};

mod links;

pub(super) use links::{parse_block_links, parse_line_links};

#[derive(Debug, PartialEq)]
pub(super) struct ClaudeEntry<P = Arc<str>> {
    pub(super) repeats: u8,
    pub(super) key: DedupKey,
    pub(super) is_sidechain: bool,
    pub(super) date: IsoDate,
    pub(super) project: P,
    pub(super) usage: TokenUsageRaw,
    pub(super) cost: f64,
    pub(super) model: Option<Arc<str>>,
    pub(super) missing_pricing: bool,
    pub(super) estimated_pricing: bool,
    pub(super) recorded_cost: RecordedCost,
}

const _: () = assert!(size_of::<ClaudeEntry>() == 192);

impl<P: PartialEq> ClaudeEntry<P> {
    pub(super) fn append_to(mut self, entries: &mut Vec<Self>) {
        if let Some(last) = entries.last_mut()
            && last.repeats < u8::MAX
            && !self.is_sidechain
            && self.key.request.id().is_some()
            && self.key.message_id.is_some()
        {
            self.repeats = last.repeats;
            if *last == self {
                last.repeats += 1;
                return;
            }
            self.repeats = 0;
        }
        entries.push(self);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum RecordedCost {
    Absent,
    Unbilled,
    Billed(f64),
}

impl RecordedCost {
    pub(super) fn new(cost_usd: Option<f64>, billed: Option<f64>) -> Self {
        match (cost_usd, billed) {
            (None, _) => Self::Absent,
            (Some(_), None) => Self::Unbilled,
            (Some(_), Some(cost)) => Self::Billed(cost),
        }
    }

    pub(super) fn billed(self) -> Option<f64> {
        match self {
            Self::Billed(cost) => Some(cost),
            Self::Absent | Self::Unbilled => None,
        }
    }
}

impl<P> DedupEntry for ClaudeEntry<P> {
    fn occurrences(&self) -> usize {
        usize::from(self.repeats) + 1
    }

    fn timestamp(&self) -> TimestampMs {
        self.key.timestamp
    }

    fn session_id(&self) -> &str {
        &self.key.session_id
    }

    fn owned_session_id(&self) -> Arc<str> {
        Arc::clone(&self.key.session_id)
    }

    fn message_id(&self) -> Option<&str> {
        self.key.message_id.as_deref()
    }

    fn request(&self) -> &Request {
        &self.key.request
    }

    fn is_sidechain(&self) -> bool {
        self.is_sidechain
    }

    fn usage(&self) -> &TokenUsageRaw {
        &self.usage
    }

    fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    fn records_cost(&self) -> bool {
        !matches!(self.recorded_cost, RecordedCost::Absent)
    }
}

#[derive(Debug)]
pub(crate) struct ClaudeUsageRecord<'a> {
    pub(super) timestamp: Cow<'a, str>,
    pub(crate) message: ClaudeUsageMessage,
    pub(super) version: Option<Cow<'a, str>>,
    pub(super) session_id: Option<Cow<'a, str>>,
    forked_from: Option<Cow<'a, str>>,
    pub(super) cost_usd: Option<f64>,
    pub(super) request_id: Option<String>,
    pub(super) is_sidechain: Option<bool>,
    pub(super) is_api_error_message: Option<bool>,
}

impl ClaudeUsageRecord<'_> {
    pub(super) fn is_fork_copy(&self, path_session_id: &str) -> bool {
        let Some(parent_session_id) = self.forked_from.as_deref() else {
            return false;
        };
        if parent_session_id.is_empty() {
            return false;
        }
        let session_id = self.session_id.as_deref().unwrap_or(path_session_id);
        parent_session_id != session_id
    }
}

#[derive(Debug)]
pub(crate) struct ClaudeUsageMessage {
    pub(crate) usage: IteratedTokenUsage,
    pub(super) model: Option<String>,
    pub(super) id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawUsageRecord<'a> {
    #[serde(borrow)]
    timestamp: Text<'a>,
    message: RawUsageMessage,
    #[serde(borrow, default, deserialize_with = "crate::nullable")]
    version: Nullable<Text<'a>>,
    #[serde(borrow, default, deserialize_with = "crate::nullable")]
    session_id: Nullable<Text<'a>>,
    #[serde(borrow, default)]
    forked_from: ForkedFrom<'a>,
    #[serde(rename = "costUSD")]
    #[serde(default, deserialize_with = "crate::nullable")]
    cost_usd: Nullable<f64>,
    #[serde(default, deserialize_with = "crate::nullable")]
    request_id: Nullable<String>,
    is_sidechain: Option<bool>,
    #[serde(default, deserialize_with = "crate::nullable")]
    is_api_error_message: Nullable<bool>,
}

// NOTE(2026-12-17, #2744): `forkedFrom` only marks fork copies. Read any shape other than an object with a string `sessionId` as absent so malformed metadata never rejects the usage line.
#[derive(Default)]
struct ForkedFrom<'a>(Option<Cow<'a, str>>);

impl<'de: 'a, 'a> Deserialize<'de> for ForkedFrom<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        deserializer
            .deserialize_any(ForkedFromVisitor { in_object: false })
            .map(ForkedFrom)
    }
}

struct ForkedFromVisitor {
    in_object: bool,
}

impl<'de> Visitor<'de> for ForkedFromVisitor {
    type Value = Option<Cow<'de, str>>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_map<A: MapAccess<'de>>(
        self,
        mut map: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut session_id = None;
        while let Some(key) = map.next_key::<Text<'de>>()? {
            if !self.in_object && key.0 == "sessionId" {
                session_id = map.next_value_seed(ForkedFromVisitor { in_object: true })?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(session_id)
    }

    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(None)
    }

    fn visit_borrowed_str<E>(self, value: &'de str) -> std::result::Result<Self::Value, E> {
        Ok(self.in_object.then_some(Cow::Borrowed(value)))
    }

    fn visit_str<E>(self, value: &str) -> std::result::Result<Self::Value, E> {
        Ok(self.in_object.then(|| Cow::Owned(value.to_owned())))
    }

    fn visit_bool<E>(self, _: bool) -> std::result::Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_i64<E>(self, _: i64) -> std::result::Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_u64<E>(self, _: u64) -> std::result::Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_f64<E>(self, _: f64) -> std::result::Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
        Ok(None)
    }
}

impl<'de> DeserializeSeed<'de> for ForkedFromVisitor {
    type Value = Option<Cow<'de, str>>;

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<Self::Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'a> RawUsageRecord<'a> {
    fn decode(self) -> std::result::Result<ClaudeUsageRecord<'a>, Rejection> {
        Ok(ClaudeUsageRecord {
            timestamp: self.timestamp.0,
            message: self.message.decode()?,
            version: non_null(self.version)?.map(|version| version.0),
            session_id: non_null(self.session_id)?.map(|session_id| session_id.0),
            forked_from: self.forked_from.0,
            cost_usd: non_null(self.cost_usd)?,
            request_id: non_null(self.request_id)?,
            is_sidechain: self.is_sidechain,
            is_api_error_message: non_null(self.is_api_error_message)?,
        })
    }
}

#[derive(Debug, Deserialize)]
struct RawUsageMessage {
    usage: GuardedUsage,
    #[serde(default, deserialize_with = "crate::nullable")]
    model: Nullable<String>,
    #[serde(default, deserialize_with = "crate::nullable")]
    id: Nullable<String>,
}

impl RawUsageMessage {
    fn decode(self) -> std::result::Result<ClaudeUsageMessage, Rejection> {
        if self.usage.has_null {
            return Err(Rejection::NullContract);
        }
        Ok(ClaudeUsageMessage {
            usage: self.usage.usage,
            model: non_null(self.model)?,
            id: non_null(self.id)?,
        })
    }
}

pub(crate) fn parse_usage_line<'a>(
    line: &'a JsonText<'a>,
) -> std::result::Result<(ClaudeUsageRecord<'a>, AdvisorLookup), Rejection> {
    let (entry, lookup) = match deserialize_borrowed_usage_line::<RawUsageRecord<'a>>(line) {
        Ok(raw) => {
            let entry = raw.decode()?;
            let lookup = AdvisorLookup::for_line(&entry.message.usage);
            Ok((entry, lookup))
        }
        Err(_) => deserialize_borrowed_usage_line::<AgentProgressEntry<'a>>(line)
            .and_then(AgentProgressEntry::decode)
            .map(|entry| {
                let lookup = AdvisorLookup::for_progress(&entry.message.usage);
                (entry, lookup)
            }),
    }?;
    if entry.message.usage.invalid_raw {
        deserialize_borrowed_usage_line::<serde::de::IgnoredAny>(line)?;
    }
    Ok((entry, lookup))
}

// NOTE(2026-05-19, #977): Claude Code also writes assistant usage under `data.message.message` in AgentProgress records. Read that envelope for subagent usage.
#[derive(Deserialize)]
struct AgentProgressEntry<'a> {
    #[serde(rename = "sessionId")]
    #[serde(borrow, default, deserialize_with = "crate::nullable")]
    session_id: Nullable<Text<'a>>,
    #[serde(rename = "forkedFrom", borrow, default)]
    forked_from: ForkedFrom<'a>,
    #[serde(borrow)]
    data: AgentProgressData<'a>,
}

impl<'a> AgentProgressEntry<'a> {
    fn decode(self) -> std::result::Result<ClaudeUsageRecord<'a>, Rejection> {
        let message = self.data.message;
        Ok(ClaudeUsageRecord {
            timestamp: message.timestamp.0,
            message: message.message.decode()?,
            version: None,
            is_api_error_message: non_null(message.is_api_error_message)?,
            session_id: non_null(self.session_id)?.map(|session_id| session_id.0),
            forked_from: self.forked_from.0,
            cost_usd: non_null(message.cost_usd)?,
            request_id: non_null(message.request_id)?,
            is_sidechain: message.is_sidechain,
        })
    }
}

#[derive(Deserialize)]
struct AgentProgressData<'a> {
    #[serde(borrow)]
    message: AgentProgressMessage<'a>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentProgressMessage<'a> {
    #[serde(default, deserialize_with = "crate::nullable")]
    is_api_error_message: Nullable<bool>,
    #[serde(borrow)]
    timestamp: Text<'a>,
    message: RawUsageMessage,
    #[serde(rename = "costUSD")]
    #[serde(default, deserialize_with = "crate::nullable")]
    cost_usd: Nullable<f64>,
    #[serde(default, deserialize_with = "crate::nullable")]
    request_id: Nullable<String>,
    is_sidechain: Option<bool>,
}

pub(super) fn is_valid_usage_record(data: &ClaudeUsageRecord<'_>) -> bool {
    if data
        .version
        .as_deref()
        .is_some_and(|version| !is_semver_prefix(version))
    {
        return false;
    }
    if data
        .session_id
        .as_deref()
        .is_some_and(|session_id| session_id.is_empty())
    {
        return false;
    }
    if data
        .request_id
        .as_deref()
        .is_some_and(|request_id| request_id.is_empty())
    {
        return false;
    }
    if data
        .message
        .id
        .as_deref()
        .is_some_and(|message_id| message_id.is_empty())
    {
        return false;
    }
    if data
        .message
        .model
        .as_deref()
        .is_some_and(|model| model.is_empty())
    {
        return false;
    }
    true
}

fn is_semver_prefix(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut index = 0;
    if !consume_ascii_digits(bytes, &mut index) || bytes.get(index) != Some(&b'.') {
        return false;
    }
    index += 1;
    if !consume_ascii_digits(bytes, &mut index) || bytes.get(index) != Some(&b'.') {
        return false;
    }
    index += 1;
    bytes.get(index).is_some_and(u8::is_ascii_digit)
}

fn consume_ascii_digits(bytes: &[u8], index: &mut usize) -> bool {
    let start = *index;
    while bytes.get(*index).is_some_and(u8::is_ascii_digit) {
        *index += 1;
    }
    *index > start
}
