use ccusage_adapter_common::billing::{ModelPriceCache, billing_route, host_provider};
use ccusage_adapter_common::{
    UnitError,
    jsonl::{self, Interruption, Line, ReadFailure, ReadPolicy},
};
use ccusage_core::cost::PriceTable;
use ccusage_core::pricing::{BillingRoute, MatchKind};
use std::{
    io,
    ops::ControlFlow,
    path::Path,
    sync::{Arc, OnceLock},
};

use jiff::tz::TimeZone as JiffTimeZone;
use serde::Deserialize;

use crate::{
    Diagnostics, LoadedEntry, Skip, SkipKind, TimestampMs, TokenUsageRaw, date_at,
    fast::LinePrefilter,
};

use super::paths::is_compressed;
const UNKNOWN_MODEL: &str = "unknown";
const MAX_RESPONSE_MODEL_LEN: usize = 256;

#[derive(Debug, Deserialize)]
struct HeaderLine {
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    r#type: Option<String>,
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    id: Option<String>,
    #[serde(rename = "createdAt", default, deserialize_with = "jsonl::lenient_i64")]
    created_at: Option<i64>,
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    cwd: Option<String>,
    #[serde(rename = "isSeeded", default)]
    is_seeded: bool,
}

#[derive(Deserialize)]
struct EventLine {
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    r#type: Option<String>,
    #[serde(default, deserialize_with = "jsonl::lenient_i64")]
    seq: Option<i64>,
    #[serde(default, deserialize_with = "jsonl::lenient_i64")]
    time: Option<i64>,
    #[serde(default, deserialize_with = "jsonl::lenient_object")]
    data: Option<EventData>,
}

#[derive(Default, Deserialize)]
struct EventData {
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    provider: Option<String>,
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    model: Option<String>,
    #[serde(default, deserialize_with = "jsonl::lenient_object")]
    header: Option<RequestHeader>,
    #[serde(default)]
    message: MessageResponseModel,
    #[serde(default, deserialize_with = "jsonl::lenient_object")]
    usage: Option<TokenUsage>,
    #[serde(default, deserialize_with = "jsonl::lenient_vec")]
    stream: Vec<StreamRecord>,
    #[serde(default)]
    inherited: bool,
}

impl EventData {
    // NOTE(2026-12-28, dsh 0.3.0-rc.4): DeepSeek Harness writes the concrete responding model at data.message.source.replayState.response.responseModel when a router such as `auto` delegates a request. Prefer it per message without overwriting the session route.
    fn take_response_model(&mut self) -> Option<String> {
        let model = self.message.0.take()?.0?.0?.0?.0?;
        if model.len() > MAX_RESPONSE_MODEL_LEN || model.chars().any(char::is_control) {
            return None;
        }
        let trimmed = model.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(if trimmed.len() == model.len() {
            model
        } else {
            trimmed.to_owned()
        })
    }

    // NOTE(2026-11-16, #2112): DeepSeek Harness's meter falls back to the last streamed usage chunk when an assistant event lacks settled usage. That chunk can include usage from a failed or aborted stream.
    fn settled_usage(self) -> Option<TokenUsage> {
        self.usage.or_else(|| {
            self.stream
                .into_iter()
                .rev()
                .filter(|record| record.r#type.as_deref() == Some("chunk"))
                .filter_map(|record| record.chunk)
                .find(|chunk| chunk.r#type.as_deref() == Some("usage"))
                .and_then(|chunk| chunk.usage)
        })
    }
}

#[derive(Debug, Deserialize)]
struct StreamRecord {
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    r#type: Option<String>,
    #[serde(default, deserialize_with = "jsonl::lenient_object")]
    chunk: Option<StreamChunk>,
}

#[derive(Debug, Deserialize)]
struct StreamChunk {
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    r#type: Option<String>,
    #[serde(default, deserialize_with = "jsonl::lenient_object")]
    usage: Option<TokenUsage>,
}

#[derive(Debug, Default, Deserialize)]
struct RequestHeader {
    #[serde(default, deserialize_with = "jsonl::lenient_object")]
    config: Option<Route>,
}

struct SourceField;
impl jsonl::FieldName for SourceField {
    const NAME: &'static str = "source";
}

struct ReplayStateField;
impl jsonl::FieldName for ReplayStateField {
    const NAME: &'static str = "replayState";
}

struct ResponseField;
impl jsonl::FieldName for ResponseField {
    const NAME: &'static str = "response";
}

struct ResponseModelField;
impl jsonl::FieldName for ResponseModelField {
    const NAME: &'static str = "responseModel";
}

type MessageResponseModel = jsonl::FirstField<
    SourceField,
    jsonl::FirstField<
        ReplayStateField,
        jsonl::FirstField<
            ResponseField,
            jsonl::FirstField<ResponseModelField, jsonl::LenientString>,
        >,
    >,
>;

#[derive(Debug, Default, Deserialize)]
struct Route {
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    provider: Option<String>,
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    model: Option<String>,
}

// NOTE(2026-11-16, #2112): DeepSeek Harness emits disjoint usage counters. Its inputTokens already excludes cache reads and writes.
#[derive(Debug, Default, Deserialize)]
struct TokenUsage {
    #[serde(
        rename = "inputTokens",
        default,
        deserialize_with = "jsonl::lenient_optional_u64"
    )]
    input_tokens: Option<u64>,
    #[serde(
        rename = "outputTokens",
        default,
        deserialize_with = "jsonl::lenient_optional_u64"
    )]
    output_tokens: Option<u64>,
    #[serde(
        rename = "totalTokens",
        default,
        deserialize_with = "jsonl::lenient_u64"
    )]
    total_tokens: u64,
    #[serde(
        rename = "cacheReadTokens",
        default,
        deserialize_with = "jsonl::lenient_u64"
    )]
    cache_read_tokens: u64,
    #[serde(
        rename = "cacheWriteTokens",
        default,
        deserialize_with = "jsonl::lenient_u64"
    )]
    cache_write_tokens: u64,
}

struct ParsedDshEntry {
    timestamp: TimestampMs,
    seq: Option<i64>,
    provider: Option<Arc<str>>,
    model: Arc<str>,
    usage: TokenUsageRaw,
    report_remainder: u64,
}

pub(super) struct DshDedupeMeta {
    seq: Option<i64>,
    provider: Option<Arc<str>>,
    cwd: Option<Arc<str>>,
}

#[derive(Default)]
pub(super) struct DshSessionFile {
    pub(super) session_id: Option<Arc<str>>,
    pub(super) strict_seq: bool,
    pub(super) entries: Vec<LoadedEntry>,
    pub(super) meta: Vec<DshDedupeMeta>,
}

pub(super) fn read_session_file(
    prices: &mut ModelPriceCache,
    path: &Path,
    tz: &JiffTimeZone,
    pricing: PriceTable<'_>,
    diagnostics: &Diagnostics,
    include_meta: bool,
) -> Result<DshSessionFile, UnitError> {
    let mut session = SessionFold::default();
    static PREFILTER: OnceLock<LinePrefilter> = OnceLock::new();
    let prefilter = PREFILTER.get_or_init(|| LinePrefilter::any(&EVENT_MARKERS));
    let policy = if is_compressed(path) {
        ReadPolicy {
            source: jsonl::ReadSource::Zstd,
            keep_interrupted_tail: |kind| kind != io::ErrorKind::UnexpectedEof,
            interrupted: compressed_interruption,
            ..ReadPolicy::PLAIN
        }
    } else {
        ReadPolicy::PLAIN
    };
    jsonl::read(
        path,
        Some(diagnostics),
        ReadPolicy {
            stage_diagnostics: true,
            ..policy
        },
        |line, _, local| {
            if let Some(local) = local {
                session.record(line, path, local, prefilter);
            }
            ControlFlow::<()>::Continue(())
        },
    )?;
    Ok(session.finish(path, prices, tz, pricing, diagnostics, include_meta))
}

fn compressed_interruption(failure: ReadFailure) -> Interruption {
    let has_content = failure.complete_lines != 0
        || (failure.tail_bytes != 0 && failure.error.kind() != io::ErrorKind::UnexpectedEof);
    let kind = failure.error.kind();
    // NOTE(2026-11-16, #2112): DeepSeek Harness appends one zstd frame per write batch. A partial line at the decoded end of a torn frame belongs to the interrupted write.
    let error = if kind == io::ErrorKind::UnexpectedEof {
        failure.incomplete(if has_content {
            "zstd stream ends inside a frame; earlier records were kept"
        } else {
            "zstd stream ends inside its first frame"
        })
    } else if kind == io::ErrorKind::Other {
        UnitError::new(
            SkipKind::InvalidData,
            if has_content {
                "zstd stream is corrupt; earlier records were kept"
            } else {
                "not a valid zstd stream"
            },
        )
    } else if has_content {
        UnitError::new(
            SkipKind::ReadInterrupted,
            "zstd stream read stopped early; earlier records were kept",
        )
    } else {
        UnitError::from(failure.error)
    };
    if has_content {
        Interruption::KeepUnit(error)
    } else {
        Interruption::Reject(error)
    }
}

const EVENT_MARKERS: [&[u8]; 6] = [
    b"request/header",
    b"request/context",
    b"session/end-seed",
    b"assistant/message",
    b"assistant/attempt",
    b"compaction/summary",
];

#[derive(Default)]
enum Header {
    #[default]
    Pending,
    Rejected,
    Accepted {
        session_id: Arc<str>,
        created_at: Option<TimestampMs>,
        cwd: Option<Arc<str>>,
    },
}

#[derive(Default)]
struct SessionFold {
    header: Header,
    awaiting_seed_end: bool,
    route_provider: Option<Arc<str>>,
    route_model: Option<Arc<str>>,
    entries: Vec<ParsedDshEntry>,
    undated: Vec<u32>,
    last_seq: Option<i64>,
    non_strict_seq: bool,
}

impl SessionFold {
    fn record(
        &mut self,
        line: Line<'_>,
        path: &Path,
        diagnostics: &Diagnostics,
        prefilter: &LinePrefilter,
    ) {
        if matches!(self.header, Header::Pending) {
            if !line.bytes().iter().all(u8::is_ascii_whitespace) {
                self.read_header(line, path, diagnostics);
            }
            return;
        }
        let Header::Accepted { created_at, .. } = &self.header else {
            return;
        };
        if !line.selected(Some(prefilter)) {
            return;
        }
        let Some(event) = line.record::<EventLine>(path, diagnostics, Some(is_usage_event)) else {
            return;
        };
        let number = line.number();
        let Self {
            route_provider,
            route_model,
            entries,
            undated,
            awaiting_seed_end,
            last_seq,
            non_strict_seq,
            ..
        } = self;
        let Some(mut data) = event.data else {
            return;
        };
        let usage = match event.r#type.as_deref() {
            Some("request/header") => {
                if let Some(config) = data.header.and_then(|header| header.config)
                    && let Some(model) = config.model
                {
                    *route_provider = config.provider.map(Arc::from);
                    *route_model = Some(Arc::from(model));
                }
                return;
            }
            Some("request/context") => {
                if let Some(model) = data.model {
                    *route_provider = data.provider.map(Arc::from);
                    *route_model = Some(Arc::from(model));
                }
                return;
            }
            // NOTE(2026-11-16, #2112): A DeepSeek Harness fork can carry more than one inherited marker from its ancestry. Only usage after the last marker belongs to the current session.
            Some("session/end-seed") => {
                if data.inherited {
                    entries.clear();
                    undated.clear();
                    *awaiting_seed_end = false;
                    *last_seq = None;
                    *non_strict_seq = false;
                }
                return;
            }
            Some("assistant/message" | "assistant/attempt") => {
                let response_model = data.take_response_model().map(Arc::from);
                data.settled_usage().map(|usage| {
                    (
                        usage,
                        route_provider.clone(),
                        response_model.or_else(|| route_model.clone()),
                    )
                })
            }
            Some("compaction/summary") => data.usage.map(|usage| {
                (
                    usage,
                    data.provider.map(Arc::from),
                    data.model.map(Arc::from),
                )
            }),
            _ => None,
        };
        let Some((usage, provider, model)) = usage else {
            return;
        };
        let mut raw_usage = TokenUsageRaw {
            input_tokens: usage.input_tokens.unwrap_or_default(),
            output_tokens: usage.output_tokens.unwrap_or_default(),
            cache_creation_input_tokens: usage.cache_write_tokens,
            cache_read_input_tokens: usage.cache_read_tokens,
            speed: None,
            cache_creation: None,
        };
        let mut report_remainder =
            ccusage_core::AdditionalTokens::from_total(raw_usage, 0, usage.total_tokens)
                .report_remainder;
        // NOTE(2026-11-21, #2168): DeepSeek Harness defines totalTokens as the exact sum of output and aggregate prompt tokens in docs/subsystems/llm-streaming.md. The output is recoverable when uncached input is present.
        if usage.output_tokens.is_none() && usage.input_tokens.is_some() {
            raw_usage.output_tokens = std::mem::take(&mut report_remainder);
        }
        if crate::total_usage_tokens(raw_usage).saturating_add(report_remainder) == 0 {
            return;
        }
        let Some(timestamp) = event
            .time
            .filter(|millis| *millis > 0)
            .map(TimestampMs::from_millis)
            .or(*created_at)
        else {
            undated.push(number);
            return;
        };
        match event.seq {
            Some(seq) if last_seq.is_none_or(|prev| seq > prev) => *last_seq = Some(seq),
            _ => *non_strict_seq = true,
        }
        entries.push(ParsedDshEntry {
            timestamp,
            seq: event.seq,
            provider,
            model: model.unwrap_or_else(|| Arc::from(UNKNOWN_MODEL)),
            usage: raw_usage,
            report_remainder,
        });
    }

    fn read_header(&mut self, line: Line<'_>, path: &Path, diagnostics: &Diagnostics) {
        self.header = Header::Rejected;
        let Some(header) = line.record::<HeaderLine>(path, diagnostics, Some(|_| true)) else {
            return;
        };
        if header.r#type.as_deref() != Some("session") {
            diagnostics.record(Skip::record(
                path,
                line.number(),
                SkipKind::InvalidData,
                "first record is not a session header",
            ));
            return;
        }
        // NOTE(2026-11-16, #2112): DeepSeek Harness seeds a fork by copying its parent up to the inherited marker. A seeded log without that marker contains only parent usage.
        self.awaiting_seed_end = header.is_seeded;
        self.header = Header::Accepted {
            session_id: Arc::from(header.id.unwrap_or_else(|| session_id_from_path(path))),
            created_at: header
                .created_at
                .filter(|millis| *millis > 0)
                .map(TimestampMs::from_millis),
            cwd: header.cwd.map(Arc::from),
        };
    }

    fn finish(
        self,
        path: &Path,
        prices: &mut ModelPriceCache,
        tz: &JiffTimeZone,
        pricing: PriceTable<'_>,
        diagnostics: &Diagnostics,
        include_meta: bool,
    ) -> DshSessionFile {
        let Self {
            header,
            awaiting_seed_end,
            entries,
            undated,
            non_strict_seq,
            ..
        } = self;
        if awaiting_seed_end {
            diagnostics.debug_note(
                path,
                format!(
                    "{}: {}: seeded log has no inherited end-seed marker; read as its parent's usage",
                    diagnostics.source(),
                    path.display()
                ),
            );
            return DshSessionFile {
                strict_seq: true,
                ..DshSessionFile::default()
            };
        }
        for number in undated {
            diagnostics.record(Skip::record(
                path,
                number,
                SkipKind::InvalidTimestamp,
                "request has no time and its session header no createdAt",
            ));
        }
        let Header::Accepted {
            session_id, cwd, ..
        } = header
        else {
            return DshSessionFile {
                strict_seq: true,
                ..DshSessionFile::default()
            };
        };
        let project = Arc::<str>::from("dsh");
        let project_path = cwd.clone().unwrap_or_else(|| Arc::from("DeepSeek Harness"));
        let mut loaded = Vec::with_capacity(entries.len());
        let mut meta = Vec::with_capacity(if include_meta { entries.len() } else { 0 });
        for parsed in entries {
            let entry = build_loaded_entry(
                prices,
                &parsed,
                (&project, &session_id, &project_path),
                tz,
                pricing,
            );
            loaded.push(entry);
            if include_meta {
                meta.push(DshDedupeMeta {
                    seq: parsed.seq,
                    provider: parsed.provider,
                    cwd: cwd.clone(),
                });
            }
        }
        DshSessionFile {
            session_id: Some(session_id),
            strict_seq: !non_strict_seq,
            entries: loaded,
            meta,
        }
    }
}

fn is_usage_event(value: &serde_json::Value) -> bool {
    matches!(
        value.get("type").and_then(serde_json::Value::as_str),
        Some("assistant/message" | "assistant/attempt" | "compaction/summary")
    ) && value
        .get("data")
        .is_some_and(|data| data.get("usage").is_some() || data.get("stream").is_some())
}

fn session_id_from_path(path: &Path) -> String {
    path.parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(UNKNOWN_MODEL)
        .to_string()
}

#[derive(Hash, PartialEq, Eq)]
pub(super) enum DshEntryKey {
    Seq(Arc<str>, i64),
    Fallback(Arc<str>, TimestampMs, String, [u64; 4]),
}

pub(super) fn dsh_record_key((entry, meta): &(LoadedEntry, DshDedupeMeta)) -> DshEntryKey {
    let usage = entry.usage;
    match meta.seq {
        Some(seq) => DshEntryKey::Seq(Arc::clone(&entry.session_id), seq),
        None => DshEntryKey::Fallback(
            Arc::clone(&entry.session_id),
            entry.timestamp,
            entry.model.clone().unwrap_or_default(),
            [
                usage.input_tokens,
                ccusage_core::AdditionalTokens {
                    reasoning: 0,
                    report_remainder: entry.extra_total_tokens,
                }
                .replay_counts(usage.output_tokens)
                .0,
                usage.cache_creation_input_tokens,
                usage.cache_read_input_tokens,
            ],
        ),
    }
}

pub(super) fn dsh_record_preferred_over(
    (entry, meta): &(LoadedEntry, DshDedupeMeta),
    (other, other_meta): &(LoadedEntry, DshDedupeMeta),
) -> bool {
    billable_token_rank(entry.usage)
        .cmp(&billable_token_rank(other.usage))
        .then_with(|| entry.extra_total_tokens.cmp(&other.extra_total_tokens))
        .then_with(|| other.timestamp.cmp(&entry.timestamp))
        .then_with(|| {
            (entry.model.as_deref(), &meta.provider, &meta.cwd).cmp(&(
                other.model.as_deref(),
                &other_meta.provider,
                &other_meta.cwd,
            ))
        })
        .is_gt()
}

fn billable_token_rank(usage: TokenUsageRaw) -> (u128, u64, u64, u64) {
    let cache_write = usage.cache_creation_token_count();
    let total = u128::from(usage.input_tokens)
        + u128::from(usage.output_tokens)
        + u128::from(cache_write)
        + u128::from(usage.cache_read_input_tokens);
    (total, usage.output_tokens, usage.input_tokens, cache_write)
}

fn build_loaded_entry(
    prices: &mut ModelPriceCache,
    parsed: &ParsedDshEntry,
    (project, session_id, project_path): (&Arc<str>, &Arc<str>, &Arc<str>),
    tz: &JiffTimeZone,
    pricing: PriceTable<'_>,
) -> LoadedEntry {
    let provider = parsed.provider.as_deref();
    let model = parsed.model.as_ref();
    let (cost, missing_pricing_model, estimated_pricing) = prices.price_request(
        (model, provider, None),
        parsed.usage,
        0,
        parsed.timestamp,
        pricing,
        &mut |map| {
            let candidates = model_candidates(provider, model);
            let candidates: Vec<_> = candidates
                .iter()
                .map(|name| {
                    let kind = if name == model {
                        MatchKind::Fuzzy
                    } else {
                        MatchKind::Exact
                    };
                    (name.as_str(), kind)
                })
                .collect();
            match billing_route(provider) {
                Some(route) => map.resolve_handle_on_route(Some(model), &candidates, route),
                None => map.resolve_handle(Some(model), &candidates),
            }
            .map(|(_, handle)| handle)
        },
    );
    LoadedEntry {
        date: date_at(parsed.timestamp, tz),
        timestamp: parsed.timestamp,
        project: Arc::clone(project),
        session_id: Arc::clone(session_id),
        project_path: Arc::clone(project_path),
        cost,
        extra_total_tokens: parsed.report_remainder,
        credits: None,
        message_count: None,
        model: Some(model.to_string()),
        usage_limit_reset_time: None,
        missing_pricing_model,
        estimated_pricing,
        usage: parsed.usage,
        message_id: None,
        version: None,
        recorded_cost: None,
        stored_cost: None,
    }
}

fn model_candidates(provider: Option<&str>, model: &str) -> Vec<String> {
    if billing_route(provider) == Some(BillingRoute::Direct("deepseek")) {
        return vec![model.to_string(), format!("deepseek/{model}")];
    }
    let mut candidates = Vec::new();
    if let Some(provider) = provider.map(|provider| host_provider(provider).unwrap_or(provider))
        && !model.starts_with(&format!("{provider}/"))
    {
        candidates.push(format!("{provider}/{model}"));
    }
    candidates.push(model.to_string());
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone)]
    pub(super) struct DshUsageEntry {
        pub(super) timestamp: TimestampMs,
        pub(super) session_id: String,
        pub(super) cwd: Option<Arc<str>>,
        pub(super) seq: Option<i64>,
        pub(super) provider: Option<String>,
        pub(super) model: String,
        pub(super) usage: TokenUsageRaw,
        pub(super) report_remainder: u64,
    }

    pub(super) fn dsh_entry_to_loaded(
        entry: DshUsageEntry,
        tz: &JiffTimeZone,
        pricing: PriceTable<'_>,
    ) -> LoadedEntry {
        let parsed = ParsedDshEntry {
            timestamp: entry.timestamp,
            seq: entry.seq,
            provider: entry.provider.map(Arc::from),
            model: Arc::from(entry.model),
            usage: entry.usage,
            report_remainder: entry.report_remainder,
        };
        let project = Arc::<str>::from("dsh");
        let session_id = Arc::<str>::from(entry.session_id);
        let project_path = entry.cwd.unwrap_or_else(|| Arc::from("DeepSeek Harness"));
        build_loaded_entry(
            &mut ModelPriceCache::default(),
            &parsed,
            (&project, &session_id, &project_path),
            tz,
            pricing,
        )
    }

    fn lines(lines: &[&str]) -> Vec<u8> {
        lines.join("\n").into_bytes()
    }

    fn parse(content: &[u8]) -> Vec<DshUsageEntry> {
        parse_diagnosed(content).0
    }

    fn parse_diagnosed(content: &[u8]) -> (Vec<DshUsageEntry>, Diagnostics) {
        let diagnostics = Diagnostics::new("dsh");
        let fixture = ccusage_test_support::Fixture::new();
        let path = fixture.path("sessions/--p--/fallback/session.v4.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        let file = read_session_file(
            &mut ModelPriceCache::default(),
            &path,
            &JiffTimeZone::UTC,
            PriceTable::Display,
            &diagnostics,
            true,
        )
        .unwrap();
        let entries = file
            .entries
            .into_iter()
            .zip(file.meta)
            .map(|(entry, meta)| DshUsageEntry {
                timestamp: entry.timestamp,
                session_id: entry.session_id.to_string(),
                cwd: meta.cwd,
                seq: meta.seq,
                provider: meta.provider.map(|p| p.to_string()),
                model: entry.model.unwrap_or_default(),
                usage: entry.usage,
                report_remainder: entry.extra_total_tokens,
            })
            .collect();
        (entries, diagnostics)
    }

    fn debug_warnings(diagnostics: &Diagnostics) -> String {
        diagnostics
            .warnings(&crate::cli::SharedArgs {
                debug: true,
                ..crate::cli::SharedArgs::default()
            })
            .join("\n")
    }

    #[test]
    fn maps_disjoint_usage_and_tracks_the_request_route() {
        let entries = parse(&lines(&[
            r#"{"type":"session","version":4,"id":"sid","createdAt":1785015039278,"cwd":"/home/u/proj","isSeeded":false,"delegationDepth":0}"#,
            r#"{"type":"request/header","seq":3,"time":1785015040000,"data":{"header":{"config":{"provider":"deepseek-official","model":"deepseek-v4-pro"},"tools":[]},"reason":"initial"}}"#,
            r#"{"type":"assistant/message","seq":5,"time":1785015045000,"data":{"turn":1,"step":1,"message":{"role":"assistant","content":[]},"stream":[{"type":"chunk","chunk":{"type":"usage","usage":{"inputTokens":999}}}],"usage":{"inputTokens":1200,"outputTokens":300,"cacheReadTokens":8000,"totalTokens":9500}}}"#,
            r#"{"type":"request/context","seq":6,"time":1785015046000,"data":{"provider":"openrouter","model":"anthropic/claude-sonnet-4.5","contextWindow":200000}}"#,
            r#"{"type":"assistant/message","seq":7,"time":1785015047000,"data":{"turn":1,"step":2,"message":{},"stream":[],"usage":{"inputTokens":10,"outputTokens":5,"cacheWriteTokens":20}}}"#,
        ]));

        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].session_id, "sid");
        assert_eq!(entries[0].seq, Some(5));
        assert_eq!(entries[0].timestamp.as_millis(), 1_785_015_045_000);
        assert_eq!(entries[0].provider.as_deref(), Some("deepseek-official"));
        assert_eq!(entries[0].model, "deepseek-v4-pro");
        assert_eq!(entries[0].usage.input_tokens, 1200);
        assert_eq!(entries[0].usage.output_tokens, 300);
        assert_eq!(entries[0].usage.cache_read_input_tokens, 8000);
        assert_eq!(entries[0].usage.cache_creation_input_tokens, 0);
        assert_eq!(entries[0].report_remainder, 0);
        assert_eq!(entries[1].provider.as_deref(), Some("openrouter"));
        assert_eq!(entries[1].model, "anthropic/claude-sonnet-4.5");
        assert_eq!(entries[1].usage.cache_creation_input_tokens, 20);
    }

    #[test]
    fn prefers_response_model_over_router_model_without_mutating_the_route() {
        let entries = parse(&lines(&[
            r#"{"type":"session","version":4,"id":"sid","createdAt":1}"#,
            r#"{"type":"request/context","seq":1,"time":2,"data":{"provider":"boundless","model":"auto"}}"#,
            r#"{"type":"assistant/message","seq":2,"time":3,"data":{"message":{"role":"assistant","source":{"kind":"model","provider":"boundless","model":"auto","replayState":{"response":{"provider":"boundless","model":"auto","responseModel":"deepseek/deepseek-v4.1-flash-1214"}}}},"usage":{"inputTokens":100,"outputTokens":20}}}"#,
            r#"{"type":"assistant/message","seq":3,"time":4,"data":{"interrupted":true,"message":{"role":"assistant","source":{"replayState":{"response":{"responseModel":"  z-ai/glm-5.3  "}}}},"stream":[{"type":"chunk","chunk":{"type":"usage","usage":{"inputTokens":50,"outputTokens":10}}}]}}"#,
            r#"{"type":"assistant/message","seq":4,"time":5,"data":{"message":{"role":"assistant","content":[]},"usage":{"inputTokens":30,"outputTokens":5}}}"#,
        ]));

        let resolved = entries
            .iter()
            .map(|entry| (entry.seq, entry.provider.as_deref(), entry.model.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            resolved,
            [
                (
                    Some(2),
                    Some("boundless"),
                    "deepseek/deepseek-v4.1-flash-1214"
                ),
                (Some(3), Some("boundless"), "z-ai/glm-5.3"),
                (Some(4), Some("boundless"), "auto"),
            ]
        );
    }

    #[test]
    fn falls_back_to_route_model_when_response_model_is_blank_or_malformed() {
        let oversized = "a".repeat(MAX_RESPONSE_MODEL_LEN + 1);
        let oversized_line = format!(
            r#"{{"type":"assistant/message","seq":11,"time":12,"data":{{"message":{{"source":{{"replayState":{{"response":{{"responseModel":"{oversized}"}}}}}}}},"usage":{{"inputTokens":10,"outputTokens":1}}}}}}"#
        );
        let padded_oversized = format!("{}x", " ".repeat(MAX_RESPONSE_MODEL_LEN));
        let padded_oversized_line = format!(
            r#"{{"type":"assistant/message","seq":13,"time":14,"data":{{"message":{{"source":{{"replayState":{{"response":{{"responseModel":"{padded_oversized}"}}}}}}}},"usage":{{"inputTokens":10,"outputTokens":1}}}}}}"#
        );
        let entries = parse(&lines(&[
            r#"{"type":"session","version":4,"id":"sid","createdAt":1}"#,
            r#"{"type":"request/context","seq":1,"time":2,"data":{"provider":"boundless","model":"auto"}}"#,
            r#"{"type":"assistant/message","seq":2,"time":3,"data":{"message":{"source":{"replayState":{"response":{"responseModel":""}}}},"usage":{"inputTokens":10,"outputTokens":1}}}"#,
            r#"{"type":"assistant/message","seq":3,"time":4,"data":{"message":{"source":{"replayState":{"response":{"responseModel":"   "}}}},"usage":{"inputTokens":10,"outputTokens":1}}}"#,
            r#"{"type":"assistant/message","seq":4,"time":5,"data":{"message":{"source":{"replayState":{"response":{"responseModel":123}}}},"usage":{"inputTokens":10,"outputTokens":1}}}"#,
            r#"{"type":"assistant/message","seq":5,"time":6,"data":{"message":{"source":{"replayState":{"response":"bad"}}},"usage":{"inputTokens":10,"outputTokens":1}}}"#,
            r#"{"type":"assistant/message","seq":6,"time":7,"data":{"message":{"source":{"replayState":[]}},"usage":{"inputTokens":10,"outputTokens":1}}}"#,
            r#"{"type":"assistant/message","seq":7,"time":8,"data":{"message":{"source":42},"usage":{"inputTokens":10,"outputTokens":1}}}"#,
            r#"{"type":"assistant/message","seq":8,"time":9,"data":{"message":"bad","usage":{"inputTokens":10,"outputTokens":1}}}"#,
            r#"{"type":"assistant/message","seq":9,"time":10,"data":{"message":{"source":{"replayState":{"response":{"responseModel":"bad\u001b[31mmodel"}}}},"usage":{"inputTokens":10,"outputTokens":1}}}"#,
            r#"{"type":"assistant/message","seq":10,"time":11,"data":{"message":{"source":{"replayState":{"response":{"responseModel":"line1\nline2"}}}},"usage":{"inputTokens":10,"outputTokens":1}}}"#,
            &oversized_line,
            r#"{"type":"assistant/message","seq":12,"time":13,"data":{"message":{"source":{"replayState":{"response":{"responseModel":"deepseek/deepseek-v4.1-flash-1214\n"}}}},"usage":{"inputTokens":10,"outputTokens":1}}}"#,
            &padded_oversized_line,
        ]));

        assert_eq!(entries.len(), 12);
        assert!(entries.iter().all(|entry| entry.model == "auto"));
    }

    #[test]
    fn uses_response_model_when_no_request_route_preceded_the_message() {
        let entries = parse(&lines(&[
            r#"{"type":"session","version":4,"id":"sid","createdAt":1}"#,
            r#"{"type":"assistant/message","seq":1,"time":2,"data":{"message":{"source":{"replayState":{"response":{"responseModel":"deepseek/deepseek-v4.1-flash-1214"}}}},"usage":{"inputTokens":10,"outputTokens":2}}}"#,
        ]));

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].provider, None);
        assert_eq!(entries[0].model, "deepseek/deepseek-v4.1-flash-1214");
    }

    #[test]
    fn prices_routed_message_by_response_model_instead_of_auto() {
        ccusage_test_support::install_pricing_snapshots();
        let mut pricing = ccusage_core::PricingMap::default();
        pricing.load_json(
            r#"{
                "auto": {"input_cost_per_token": 0.85e-6, "output_cost_per_token": 1.55e-6},
                "deepseek/deepseek-v4.1-flash-1214": {
                    "litellm_provider": "deepseek",
                    "input_cost_per_token": 0.12e-6,
                    "output_cost_per_token": 0.48e-6
                }
            }"#,
        );
        let entries = parse(&lines(&[
            r#"{"type":"session","version":4,"id":"sid","createdAt":1794880800000}"#,
            r#"{"type":"request/context","seq":1,"time":1794880800000,"data":{"provider":"boundless","model":"auto"}}"#,
            r#"{"type":"assistant/message","seq":2,"time":1794880800000,"data":{"message":{"source":{"replayState":{"response":{"responseModel":"deepseek/deepseek-v4.1-flash-1214"}}}},"usage":{"inputTokens":1000000,"outputTokens":1000000}}}"#,
        ]));

        let loaded = dsh_entry_to_loaded(
            entries.into_iter().next().unwrap(),
            &JiffTimeZone::UTC,
            PriceTable::Calculate(&pricing),
        );
        assert_eq!(
            loaded.model.as_deref(),
            Some("deepseek/deepseek-v4.1-flash-1214")
        );
        assert!((loaded.cost - 0.60).abs() < 1e-12, "{}", loaded.cost);
        assert_eq!(loaded.missing_pricing_model, None);
    }

    #[test]
    fn falls_back_to_the_last_stream_usage_chunk_for_attempts_and_interrupted_messages() {
        let entries = parse(&lines(&[
            r#"{"type":"session","version":4,"id":"sid","createdAt":1}"#,
            r#"{"type":"request/context","seq":1,"time":2,"data":{"provider":"deepseek-official","model":"deepseek-v4-pro"}}"#,
            r#"{"type":"assistant/attempt","seq":2,"time":3,"data":{"stream":[{"type":"chunk","chunk":{"type":"usage","usage":{"inputTokens":5,"outputTokens":0}}},{"type":"chunk","chunk":{"type":"text","text":"x"}},{"type":"chunk","chunk":{"type":"usage","usage":{"inputTokens":50,"outputTokens":3}}}]}}"#,
            r#"{"type":"assistant/message","seq":3,"time":4,"data":{"interrupted":true,"stream":[{"type":"chunk","chunk":{"type":"usage","usage":{"inputTokens":40,"outputTokens":2}}}]}}"#,
            r#"{"type":"assistant/attempt","seq":4,"time":5,"data":{"stream":[]}}"#,
        ]));
        let usage = entries
            .iter()
            .map(|entry| {
                (
                    entry.seq,
                    entry.usage.input_tokens,
                    entry.usage.output_tokens,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(usage, [(Some(2), 50, 3), (Some(3), 40, 2)]);
    }

    #[test]
    fn drops_a_seeded_log_torn_before_its_inherited_marker() {
        let (entries, diagnostics) = parse_diagnosed(&lines(&[
            r#"{"type":"session","version":4,"id":"fork","isSeeded":true}"#,
            r#"{"type":"request/context","seq":1,"time":2,"data":{"provider":"deepseek-official","model":"deepseek-v4-pro"}}"#,
            r#"{"type":"assistant/message","seq":2,"time":3,"data":{"usage":{"inputTokens":10,"outputTokens":1}}}"#,
            r#"{"type":"assistant/message","seq":3,"data":{"usage":{"inputTokens":10,"outputTokens":1}}}"#,
        ]));

        assert!(entries.is_empty());
        assert_eq!(diagnostics.skipped(SkipKind::InvalidTimestamp), 0);
        assert!(
            debug_warnings(&diagnostics).contains("seeded log has no inherited end-seed marker"),
            "{}",
            debug_warnings(&diagnostics)
        );
    }

    #[test]
    fn counts_compaction_summaries_under_their_own_route() {
        let entries = parse(&lines(&[
            r#"{"type":"session","version":4,"id":"sid","createdAt":1}"#,
            r#"{"type":"request/context","seq":1,"time":2,"data":{"provider":"deepseek-official","model":"deepseek-v4-pro"}}"#,
            r#"{"type":"compaction/summary","seq":2,"time":3,"data":{"provider":"deepseek-account","model":"deepseek-flash","usage":{"inputTokens":40,"outputTokens":4}}}"#,
        ]));

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].provider.as_deref(), Some("deepseek-account"));
        assert_eq!(entries[0].model, "deepseek-flash");
    }

    #[test]
    fn skips_usage_inherited_by_a_fork_but_keeps_its_route() {
        let entries = parse(&lines(&[
            r#"{"type":"session","version":4,"id":"child","createdAt":1,"isSeeded":true}"#,
            r#"{"type":"request/header","seq":1,"time":2,"data":{"header":{"config":{"provider":"deepseek-official","model":"deepseek-flash"}}}}"#,
            r#"{"type":"assistant/message","seq":2,"time":3,"data":{"usage":{"inputTokens":100,"outputTokens":1}}}"#,
            r#"{"type":"session/end-seed","seq":3,"time":4,"data":{}}"#,
            r#"{"type":"assistant/message","seq":4,"time":5,"data":{"usage":{"inputTokens":200,"outputTokens":2}}}"#,
            r#"{"type":"session/end-seed","seq":5,"time":6,"data":{"inherited":true}}"#,
            r#"{"type":"assistant/message","seq":6,"time":7,"data":{"usage":{"inputTokens":300,"outputTokens":3}}}"#,
        ]));

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].seq, Some(6));
        assert_eq!(entries[0].model, "deepseek-flash");
    }

    #[test]
    fn reads_event_types_written_with_escaped_slashes() {
        let entries = parse(&lines(&[
            r#"{"type":"session","version":4,"id":"child","createdAt":1,"isSeeded":true}"#,
            r#"{"type":"request\/context","seq":1,"time":2,"data":{"provider":"deepseek-official","model":"deepseek-flash"}}"#,
            r#"{"type":"assistant/message","seq":2,"time":3,"data":{"usage":{"inputTokens":100,"outputTokens":1}}}"#,
            r#"{"type":"session\/end-seed","seq":3,"time":4,"data":{"inherited":true}}"#,
            r#"{"type":"assistant\/message","seq":4,"time":5,"data":{"usage":{"inputTokens":200,"outputTokens":2}}}"#,
        ]));

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].seq, Some(4));
        assert_eq!(entries[0].model, "deepseek-flash");
    }

    #[test]
    fn reports_a_log_without_a_session_header() {
        let (entries, diagnostics) = parse_diagnosed(
            br#"{"type":"assistant/message","seq":1,"data":{"usage":{"inputTokens":1}}}"#,
        );

        assert!(entries.is_empty());
        assert_eq!(diagnostics.skipped(SkipKind::InvalidData), 1);
        assert!(
            debug_warnings(&diagnostics).contains("first record is not a session header"),
            "{}",
            debug_warnings(&diagnostics)
        );
    }

    #[test]
    fn reports_a_session_header_that_does_not_decode() {
        let (entries, diagnostics) = parse_diagnosed(&lines(&[
            r#"{"type":"session","id":"sid","isSeeded":"yes"}"#,
            r#"{"type":"assistant/message","seq":1,"time":2,"data":{"usage":{"inputTokens":1}}}"#,
        ]));

        assert!(entries.is_empty());
        assert_eq!(diagnostics.skipped(SkipKind::InvalidData), 1);
    }

    #[test]
    fn reports_requests_that_do_not_decode_and_keeps_the_rest() {
        let (entries, diagnostics) = parse_diagnosed(&lines(&[
            r#"{"type":"session","id":"sid","createdAt":1}"#,
            "not json",
            r#"{"type":"assistant/message","seq":1,"seq":1,"time":2,"data":{"usage":{"inputTokens":5}}}"#,
            r#"{"type":"assistant/message","seq":2,"time":3,"data":{"usage":{"inputTok"#,
            r#"{"type":"request/context","seq":3,"seq":3,"data":{"model":"deepseek-v4-pro"}}"#,
            r#"{"type":"assistant/message","seq":4,"time":4,"data":{"usage":{"inputTokens":7}}}"#,
        ]));

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].seq, Some(4));
        assert_eq!(diagnostics.skipped(SkipKind::InvalidData), 2);
        assert_eq!(diagnostics.skipped(SkipKind::UndecodedUsage), 1);
    }

    #[test]
    fn reports_requests_dated_by_neither_their_time_nor_the_header() {
        let (entries, diagnostics) = parse_diagnosed(&lines(&[
            r#"{"type":"session","id":"sid","createdAt":0}"#,
            r#"{"type":"assistant/message","seq":1,"data":{"usage":{"inputTokens":5}}}"#,
            r#"{"type":"assistant/message","seq":2,"time":-1,"data":{"usage":{"inputTokens":5}}}"#,
            r#"{"type":"assistant/message","seq":3,"time":7,"data":{"usage":{"inputTokens":5}}}"#,
        ]));

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].timestamp.as_millis(), 7);
        assert_eq!(diagnostics.skipped(SkipKind::InvalidTimestamp), 2);
    }

    #[test]
    fn ignores_zero_usage_and_dates_requests_by_the_header() {
        ccusage_test_support::install_pricing_snapshots();
        let mut pricing = ccusage_core::PricingMap::default();
        pricing.load_json(r#"{"unknown":{"input_cost_per_token":1,"output_cost_per_token":2}}"#);
        let entries = parse(&lines(&[
            r#"{"type":"session","createdAt":1700000000000}"#,
            "not json",
            r#"{"type":"assistant/message","seq":1,"data":{"usage":{"inputTokens":0,"outputTokens":0}}}"#,
            r#"{"type":"assistant/message","seq":2,"data":{"usage":{"totalTokens":7}}}"#,
        ]));

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].session_id, "fallback");
        assert_eq!(entries[0].model, UNKNOWN_MODEL);
        assert_eq!(entries[0].timestamp.as_millis(), 1_700_000_000_000);
        let entry = dsh_entry_to_loaded(
            entries.into_iter().next().unwrap(),
            &JiffTimeZone::UTC,
            PriceTable::Calculate(&pricing),
        );
        assert_eq!(entry.usage.output_tokens, 0);
        assert_eq!(entry.extra_total_tokens, 7);
        assert_eq!(entry.cost, 0.0);
    }

    #[test]
    fn derives_missing_output_from_exact_total_and_recorded_input() {
        let entries = parse(&lines(&[
            r#"{"type":"session","createdAt":1700000000000}"#,
            r#"{"type":"assistant/message","seq":1,"data":{"usage":{"inputTokens":100,"cacheReadTokens":20,"cacheWriteTokens":10,"totalTokens":180}}}"#,
            r#"{"type":"assistant/message","seq":2,"data":{"usage":{"inputTokens":100,"outputTokens":0,"totalTokens":150}}}"#,
        ]));
        assert_eq!(entries[0].usage.output_tokens, 50);
        assert_eq!(entries[0].report_remainder, 0);
        assert_eq!(entries[1].usage.output_tokens, 0);
        assert_eq!(entries[1].report_remainder, 50);
    }

    #[test]
    fn orders_pricing_candidates_by_route() {
        assert_eq!(
            model_candidates(Some("deepseek-official"), "deepseek-v4-pro"),
            ["deepseek-v4-pro", "deepseek/deepseek-v4-pro"]
        );
        assert_eq!(
            model_candidates(Some("openrouter"), "deepseek/deepseek-v4-flash"),
            [
                "openrouter/deepseek/deepseek-v4-flash",
                "deepseek/deepseek-v4-flash"
            ]
        );
        assert_eq!(
            model_candidates(Some("openrouter"), "openrouter/auto"),
            ["openrouter/auto"]
        );
        assert_eq!(model_candidates(None, "deepseek-flash"), ["deepseek-flash"]);
    }

    #[test]
    fn prices_default_deepseek_models_offline() {
        ccusage_test_support::install_pricing_snapshots();
        let pricing = ccusage_core::PricingMap::load_embedded();
        for model in ["deepseek-v4-pro", "deepseek-flash"] {
            let entry = DshUsageEntry {
                timestamp: TimestampMs::from_millis(1_785_015_045_000),
                session_id: "sid".to_string(),
                cwd: None,
                seq: Some(1),
                provider: Some("deepseek-official".to_string()),
                model: model.to_string(),
                usage: TokenUsageRaw {
                    input_tokens: 1_000_000,
                    output_tokens: 0,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                    speed: None,
                    cache_creation: None,
                },
                report_remainder: 0,
            };
            let loaded = dsh_entry_to_loaded(entry, &JiffTimeZone::UTC, PriceTable::Auto(&pricing));
            assert!(loaded.cost > 0.0, "{model} should be priced");
            assert_eq!(loaded.missing_pricing_model, None);
        }
    }

    #[test]
    fn prices_flash_tokens_by_request_time_on_api_key_and_account_routes() {
        ccusage_test_support::install_pricing_snapshots();
        let pricing = ccusage_core::PricingMap::load_embedded();
        for provider in ["deepseek-official", "deepseek-account"] {
            for timezone in [JiffTimeZone::UTC, JiffTimeZone::get("Asia/Tokyo").unwrap()] {
                for (instant, expected) in [
                    ("2026-11-18T03:00:00Z", 1.506),
                    ("2026-11-18T10:00:00Z", 0.753),
                ] {
                    let entry = DshUsageEntry {
                        timestamp: ccusage_core::parse_ts_timestamp(instant).unwrap(),
                        session_id: "sid".to_string(),
                        cwd: None,
                        seq: Some(1),
                        provider: Some(provider.to_string()),
                        model: "deepseek-flash".to_string(),
                        usage: TokenUsageRaw {
                            input_tokens: 1_000_000,
                            output_tokens: 1_000_000,
                            cache_read_input_tokens: 1_000_000,
                            ..Default::default()
                        },
                        report_remainder: 0,
                    };
                    for mode in [PriceTable::Auto(&pricing), PriceTable::Calculate(&pricing)] {
                        let loaded = dsh_entry_to_loaded(entry.clone(), &timezone, mode);
                        assert!(
                            (loaded.cost - expected).abs() < 1e-12,
                            "{provider} at {instant}: {}",
                            loaded.cost
                        );
                        assert_eq!(loaded.missing_pricing_model, None);
                    }
                }
            }
        }
    }

    #[test]
    fn applies_the_deepseek_time_of_day_schedule_to_first_party_routes() {
        ccusage_test_support::install_pricing_snapshots();
        let pricing = ccusage_core::PricingMap::load_embedded();
        let cost_at = |provider: &str, millis: i64| {
            let entry = DshUsageEntry {
                timestamp: TimestampMs::from_millis(millis),
                session_id: "sid".to_string(),
                cwd: None,
                seq: Some(1),
                provider: Some(provider.to_string()),
                model: "deepseek-v4-pro".to_string(),
                usage: TokenUsageRaw {
                    input_tokens: 1_000_000,
                    output_tokens: 0,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                    speed: None,
                    cache_creation: None,
                },
                report_remainder: 0,
            };
            dsh_entry_to_loaded(entry, &JiffTimeZone::UTC, PriceTable::Auto(&pricing)).cost
        };
        for provider in ["deepseek-official", "deepseek-account"] {
            let peak = cost_at(provider, 1_794_880_800_000);
            let off_peak = cost_at(provider, 1_794_916_800_000);
            assert!(
                (peak - off_peak * 2.0).abs() < 1e-9,
                "{provider}: peak {peak} should be twice off-peak {off_peak}"
            );
        }
    }

    #[test]
    fn cleared_and_unclosed_seeded_entries_never_reach_price_lookup() {
        ccusage_test_support::install_pricing_snapshots();
        let mut pricing = ccusage_core::PricingMap::default();
        pricing.load_json(r#"{"kept-model":{"input_cost_per_token":1,"output_cost_per_token":2}}"#);

        let fixture = ccusage_test_support::Fixture::new();
        let forked = fixture.path("sessions/--p--/forked/session.v4.jsonl");
        std::fs::create_dir_all(forked.parent().unwrap()).unwrap();
        std::fs::write(
            &forked,
            lines(&[
                r#"{"type":"session","id":"forked","createdAt":1785015039278,"isSeeded":true}"#,
                r#"{"type":"request/header","seq":1,"time":1785015040000,"data":{"header":{"config":{"model":"cleared-before-end-seed"}}}}"#,
                r#"{"type":"assistant/message","seq":2,"time":1785015041000,"data":{"usage":{"inputTokens":10,"outputTokens":5}}}"#,
                r#"{"type":"session/end-seed","seq":3,"time":1785015042000,"data":{"inherited":true}}"#,
                r#"{"type":"request/header","seq":4,"time":1785015043000,"data":{"header":{"config":{"model":"kept-model"}}}}"#,
                r#"{"type":"assistant/message","seq":5,"time":1785015044000,"data":{"usage":{"inputTokens":10,"outputTokens":5}}}"#,
            ]),
        )
        .unwrap();

        let mut prices = ModelPriceCache::default();
        let file = read_session_file(
            &mut prices,
            &forked,
            &JiffTimeZone::UTC,
            PriceTable::Calculate(&pricing),
            &Diagnostics::new("dsh"),
            false,
        )
        .unwrap();
        assert_eq!(file.entries.len(), 1);
        assert_eq!(file.entries[0].model.as_deref(), Some("kept-model"));
        assert_eq!(prices.cached_models(), vec!["kept-model"]);

        let unclosed = fixture.path("sessions/--p--/unclosed/session.v4.jsonl");
        std::fs::create_dir_all(unclosed.parent().unwrap()).unwrap();
        std::fs::write(
            &unclosed,
            lines(&[
                r#"{"type":"session","id":"unclosed","createdAt":1785015039278,"isSeeded":true}"#,
                r#"{"type":"request/header","seq":1,"time":1785015040000,"data":{"header":{"config":{"model":"never-seeded-model"}}}}"#,
                r#"{"type":"assistant/message","seq":2,"time":1785015041000,"data":{"usage":{"inputTokens":10,"outputTokens":5}}}"#,
            ]),
        )
        .unwrap();

        let mut unclosed_prices = ModelPriceCache::default();
        let file = read_session_file(
            &mut unclosed_prices,
            &unclosed,
            &JiffTimeZone::UTC,
            PriceTable::Calculate(&pricing),
            &Diagnostics::new("dsh"),
            false,
        )
        .unwrap();
        assert!(file.entries.is_empty());
        assert!(unclosed_prices.cached_models().is_empty());
    }
}

#[cfg(test)]
mod pricing_identity_tests {
    use super::tests::{DshUsageEntry, dsh_entry_to_loaded};
    use super::*;

    #[test]
    fn adapter_pricing_identity() {
        assert_eq!(
            model_candidates(Some("deepseek-official"), "deepseek.v4.flash"),
            ["deepseek.v4.flash", "deepseek/deepseek.v4.flash"]
        );
        assert_eq!(
            model_candidates(Some("openai"), "gpt-5.2"),
            ["openai/gpt-5.2", "gpt-5.2"]
        );
    }

    #[test]
    fn shared_route_treats_deepseek_as_direct_and_unrecorded_providers_as_inferred() {
        assert_eq!(
            billing_route(Some("deepseek")),
            Some(BillingRoute::Direct("deepseek"))
        );
        for provider in [None, Some(""), Some("unknown")] {
            assert_eq!(billing_route(provider), None, "{provider:?}");
        }
    }

    #[test]
    fn prices_direct_identity_and_reported_override_through_foreign_routes() {
        ccusage_test_support::install_pricing_snapshots();
        let pricing = ccusage_core::PricingMap::load_embedded();
        let id = "deepseek-v4-flash".to_owned();
        let patch = ccusage_core::cli::PricingOverride {
            input_cost_per_token: Some(50e-6),
            output_cost_per_token: Some(50e-6),
            ..Default::default()
        };
        let with_override = pricing.with_user_overrides([(&id, &patch)]);
        for (case, provider, model, map, expected) in [
            (
                "36_foreign_route_missing_its_qualified_price_is_static",
                "openrouter",
                "deepseek-v4-flash",
                &pricing,
                0.0015,
            ),
            (
                "81_qualified_override",
                "anthropic",
                "deepseek/deepseek-v4-flash",
                &with_override,
                0.10,
            ),
        ] {
            let entry = DshUsageEntry {
                timestamp: TimestampMs::from_millis(1_794_909_600_000),
                session_id: "s".into(),
                cwd: None,
                seq: Some(1),
                provider: Some(provider.into()),
                model: model.into(),
                usage: TokenUsageRaw {
                    input_tokens: 1_000,
                    output_tokens: 1_000,
                    ..Default::default()
                },
                report_remainder: 0,
            };
            let loaded = dsh_entry_to_loaded(entry, &JiffTimeZone::UTC, PriceTable::Calculate(map));
            assert!(
                (loaded.cost - expected).abs() < 1e-12,
                "{case}: {}",
                loaded.cost
            );
            assert_eq!(loaded.missing_pricing_model, None, "{case}");
        }
    }
}
