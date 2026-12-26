use std::sync::LazyLock;

use ccusage_adapter_common::json::JsonText;
use ccusage_core::{TokenUsageRaw, fast::LinePrefilter};
use serde::Deserialize;

use super::usage_wire::{
    AdvisorFields, GuardedUsage, IteratedTokenUsage, IterationRole, Rejection,
    deserialize_borrowed_usage_line,
};

#[derive(Deserialize)]
struct UsageIterationsEnvelope<'a> {
    #[serde(borrow, default)]
    message: Option<UsageIterationsMessage<'a>>,
}

#[derive(Deserialize)]
struct ProgressIterationsEnvelope<'a> {
    #[serde(borrow)]
    data: ProgressIterationsData<'a>,
}

#[derive(Deserialize)]
struct ProgressIterationsData<'a> {
    #[serde(borrow)]
    message: UsageIterationsEnvelope<'a>,
}

#[derive(Deserialize)]
struct UsageIterationsMessage<'a> {
    #[serde(borrow, default)]
    usage: Option<UsageIterations<'a>>,
}

#[derive(Deserialize)]
struct UsageIterations<'a> {
    #[serde(borrow, default)]
    iterations: Vec<AdvisorFields<'a>>,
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
    advisor_usages_from_envelope(envelope, parent, &text)
}

#[cold]
fn advisor_usages_from_progress_line(
    line: &[u8],
    parent: ParentUsage,
) -> std::result::Result<AdvisorUsages, Rejection> {
    let text = JsonText::new(line);
    let envelope = deserialize_borrowed_usage_line::<ProgressIterationsEnvelope<'_>>(&text)?;
    advisor_usages_from_envelope(envelope.data.message, parent, &text)
}

fn advisor_usages_from_envelope(
    envelope: UsageIterationsEnvelope<'_>,
    parent: ParentUsage,
    text: &JsonText<'_>,
) -> std::result::Result<AdvisorUsages, Rejection> {
    let iterations = envelope
        .message
        .and_then(|message| message.usage)
        .map(|usage| usage.iterations)
        .unwrap_or_default();
    let mut advisors = AdvisorUsages::default();
    // NOTE(2026-12-14, Claude Code 2.1.321, #2672): The auto-compact copy keeps the original's iterations, advisor ones included, beside zeroed top-level counters. A real response never reports zero top-level counters beside `message` iterations that report usage, so such a copy counts no advisor usage either; its advisor iterations are still validated.
    let mut compaction_copy = false;
    if iterations.iter().any(|row| row.invalid_raw) {
        deserialize_borrowed_usage_line::<serde::de::IgnoredAny>(text)?;
    }
    for fields in iterations {
        let model = match IterationRole::decode(&fields).map_err(|_| Rejection::Malformed)? {
            IterationRole::MessageWithUsage => {
                compaction_copy |= matches!(parent, ParentUsage::Zeroed);
                continue;
            }
            IterationRole::Malformed { message_has_usage } => {
                compaction_copy |= message_has_usage && matches!(parent, ParentUsage::Zeroed);
                advisors.malformed += 1;
                continue;
            }
            // NOTE(2026-07-10, #1423): Claude Code reports advisor usage separately from the top-level main-model totals. Count only advisor iterations in this additional pass.
            IterationRole::Advisor(model) => model,
            IterationRole::Other => continue,
        };
        // NOTE(2026-12-24, #2786): A JSON value keeps only the last duplicate member. Decode counters from the original object so duplicate fields cannot change a charge.
        let Ok(GuardedUsage { usage, has_null }) = fields.usage() else {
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
            model,
            usage: usage.usage,
        });
    }
    if compaction_copy {
        advisors.usages.clear();
    }
    Ok(advisors)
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
