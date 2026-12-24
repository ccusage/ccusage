use std::sync::LazyLock;

use ccusage_adapter_common::json::JsonText;
use ccusage_core::{TokenUsageRaw, fast::LinePrefilter};
use serde::Deserialize;
use serde_json::value::RawValue;

use super::usage_wire::{
    GuardedUsage, IteratedTokenUsage, Rejection, cache_creation_split_reports_usage,
    deserialize_borrowed_usage_line,
};

#[derive(Debug, Deserialize)]
struct UsageIterationsEnvelope<'a> {
    #[serde(borrow, default)]
    message: Option<UsageIterationsMessage<'a>>,
}

#[derive(Debug, Deserialize)]
struct ProgressIterationsEnvelope<'a> {
    #[serde(borrow)]
    data: ProgressIterationsData<'a>,
}

#[derive(Debug, Deserialize)]
struct ProgressIterationsData<'a> {
    #[serde(borrow)]
    message: UsageIterationsEnvelope<'a>,
}

#[derive(Debug, Deserialize)]
struct UsageIterationsMessage<'a> {
    #[serde(borrow, default)]
    usage: Option<UsageIterations<'a>>,
}

#[derive(Debug, Deserialize)]
struct UsageIterations<'a> {
    #[serde(borrow, default)]
    iterations: Vec<&'a RawValue>,
}

pub(crate) struct AdvisorUsage {
    pub(super) model: String,
    pub(super) usage: TokenUsageRaw,
}

#[derive(Default)]
pub(crate) struct AdvisorUsages {
    pub(super) usages: Vec<AdvisorUsage>,
    pub(super) malformed: usize,
}

pub(crate) fn advisor_usages_from_line(
    line: &[u8],
    parent: ParentUsage,
) -> std::result::Result<AdvisorUsages, Rejection> {
    static ADVISOR_MARKER: LazyLock<LinePrefilter> =
        LazyLock::new(|| LinePrefilter::all(&[br#""advisor_message""#]));
    if !ADVISOR_MARKER.matches(line) {
        return Ok(AdvisorUsages::default());
    }
    let text = JsonText::new(line);
    let envelope = deserialize_borrowed_usage_line::<UsageIterationsEnvelope<'_>>(&text)?;
    advisor_usages_from_envelope(envelope, parent)
}

#[cold]
fn advisor_usages_from_progress_line(
    line: &[u8],
    parent: ParentUsage,
) -> std::result::Result<AdvisorUsages, Rejection> {
    let text = JsonText::new(line);
    let envelope = deserialize_borrowed_usage_line::<ProgressIterationsEnvelope<'_>>(&text)?;
    advisor_usages_from_envelope(envelope.data.message, parent)
}

fn advisor_usages_from_envelope(
    envelope: UsageIterationsEnvelope<'_>,
    parent: ParentUsage,
) -> std::result::Result<AdvisorUsages, Rejection> {
    let iterations = envelope
        .message
        .and_then(|message| message.usage)
        .map(|usage| usage.iterations)
        .unwrap_or_default();
    let mut advisors = AdvisorUsages::default();
    // NOTE(2026-12-14, Claude Code 2.1.321, #2672): The auto-compact copy keeps the original's iterations, advisor ones included, beside zeroed top-level counters. A real response never reports zero top-level counters beside `message` iterations that report usage, so such a copy counts no advisor usage either; its advisor iterations are still validated.
    let mut compaction_copy = false;
    for raw in iterations {
        let iteration: serde_json::Value =
            serde_json::from_str(raw.get()).map_err(|_| Rejection::Malformed)?;
        if matches!(parent, ParentUsage::Zeroed) && message_reports_usage(&iteration, raw) {
            compaction_copy = true;
        }
        let text = |key: &str| iteration.get(key).and_then(serde_json::Value::as_str);
        // NOTE(2026-09-16, Claude Code 2.1.268, #1719): Claude Code 2.1.266 onward can write a null model on Fable 5.1 main-model iterations. Require a model only for advisor usage.
        let Some(model) = text("model").filter(|model| !model.is_empty()) else {
            continue;
        };
        // NOTE(2026-07-10, #1423): Claude Code reports advisor usage separately from the top-level main-model totals. Count only advisor iterations in this additional pass.
        if text("type") != Some("advisor_message") {
            continue;
        }
        // NOTE(2026-12-24, #2786): A JSON value keeps only the last duplicate member. Decode counters from the original object so duplicate fields cannot change a charge.
        let Ok(GuardedUsage { usage, has_null }) = serde_json::from_str(raw.get()) else {
            advisors.malformed += 1;
            continue;
        };
        if has_null {
            continue;
        }
        if ccusage_core::checked_total_usage_tokens(usage.usage, 0).is_none() {
            advisors.malformed += 1;
            continue;
        }
        advisors.usages.push(AdvisorUsage {
            model: model.to_owned(),
            usage: usage.usage,
        });
    }
    if compaction_copy {
        advisors.usages.clear();
    }
    Ok(advisors)
}

fn message_reports_usage(iteration: &serde_json::Value, raw: &RawValue) -> bool {
    iteration.get("type").and_then(serde_json::Value::as_str) == Some("message")
        && ([
            "input_tokens",
            "output_tokens",
            "cache_creation_input_tokens",
            "cache_read_input_tokens",
        ]
        .iter()
        .any(|key| {
            iteration
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .is_some_and(|tokens| tokens > 0)
        }) || (iteration.get("cache_creation").is_some()
            && cache_creation_split_reports_usage(raw.get())))
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum ParentUsage {
    Reported,
    Zeroed,
}

impl ParentUsage {
    fn of(usage: &IteratedTokenUsage) -> Option<Self> {
        usage.has_advisor_iteration.then(|| {
            if ccusage_core::checked_total_usage_tokens(usage.usage, 0) == Some(0) {
                Self::Zeroed
            } else {
                Self::Reported
            }
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum AdvisorLookup {
    RuledOut,
    AskLine(ParentUsage),
    AskProgress(ParentUsage),
}

impl AdvisorLookup {
    pub(super) fn for_line(usage: &IteratedTokenUsage) -> Self {
        ParentUsage::of(usage).map_or(Self::RuledOut, Self::AskLine)
    }

    pub(super) fn for_progress(usage: &IteratedTokenUsage) -> Self {
        ParentUsage::of(usage).map_or(Self::RuledOut, Self::AskProgress)
    }

    pub(super) fn usages(self, line: &[u8]) -> std::result::Result<AdvisorUsages, Rejection> {
        match self {
            Self::RuledOut => Ok(AdvisorUsages::default()),
            Self::AskLine(parent) => advisor_usages_from_line(line, parent),
            Self::AskProgress(parent) => advisor_usages_from_progress_line(line, parent),
        }
    }
}
