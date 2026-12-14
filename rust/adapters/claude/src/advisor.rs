use std::sync::LazyLock;

use ccusage_core::{TokenUsageRaw, fast::LinePrefilter};
use serde::Deserialize;

use super::usage_wire::{GuardedUsage, IteratedTokenUsage, Rejection, deserialize_usage_line};

#[derive(Debug, Deserialize)]
struct UsageIterationsEnvelope {
    #[serde(default)]
    message: Option<UsageIterationsMessage>,
}

#[derive(Debug, Deserialize)]
struct ProgressIterationsEnvelope {
    data: ProgressIterationsData,
}

#[derive(Debug, Deserialize)]
struct ProgressIterationsData {
    message: UsageIterationsEnvelope,
}

#[derive(Debug, Deserialize)]
struct UsageIterationsMessage {
    #[serde(default)]
    usage: Option<UsageIterations>,
}

#[derive(Debug, Deserialize)]
struct UsageIterations {
    #[serde(default)]
    iterations: Vec<serde_json::Value>,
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
    let envelope = deserialize_usage_line::<UsageIterationsEnvelope>(line)?;
    Ok(advisor_usages_from_envelope(envelope, parent))
}

#[cold]
fn advisor_usages_from_progress_line(
    line: &[u8],
    parent: ParentUsage,
) -> std::result::Result<AdvisorUsages, Rejection> {
    let envelope = deserialize_usage_line::<ProgressIterationsEnvelope>(line)?;
    Ok(advisor_usages_from_envelope(envelope.data.message, parent))
}

fn advisor_usages_from_envelope(
    envelope: UsageIterationsEnvelope,
    parent: ParentUsage,
) -> AdvisorUsages {
    let iterations = envelope
        .message
        .and_then(|message| message.usage)
        .map(|usage| usage.iterations)
        .unwrap_or_default();
    let mut advisors = AdvisorUsages::default();
    // NOTE(2026-12-14, Claude Code 2.1.321, #2672): The auto-compact copy keeps the original's iterations, advisor ones included, beside zeroed top-level counters. A real response never reports zero top-level counters beside `message` iterations that report usage, so such a copy counts no advisor usage either.
    if matches!(parent, ParentUsage::Zeroed) && iterations.iter().any(message_reports_usage) {
        return advisors;
    }
    for iteration in &iterations {
        let text = |key: &str| iteration.get(key).and_then(serde_json::Value::as_str);
        // NOTE(2026-09-16, Claude Code 2.1.268, #1719): Claude Code 2.1.266 onward can write a null model on Fable 5.1 main-model iterations. Require a model only for advisor usage.
        let Some(model) = text("model").filter(|model| !model.is_empty()) else {
            continue;
        };
        // NOTE(2026-07-10, #1423): Claude Code reports advisor usage separately from the top-level main-model totals. Count only advisor iterations in this additional pass.
        if text("type") != Some("advisor_message") {
            continue;
        }
        let Ok(usage) = GuardedUsage::deserialize(iteration) else {
            advisors.malformed += 1;
            continue;
        };
        if usage.has_null {
            continue;
        }
        if ccusage_core::checked_total_usage_tokens(usage.usage.usage, 0).is_none() {
            advisors.malformed += 1;
            continue;
        }
        advisors.usages.push(AdvisorUsage {
            model: model.to_owned(),
            usage: usage.usage.usage,
        });
    }
    advisors
}

fn message_reports_usage(iteration: &serde_json::Value) -> bool {
    let reports = |object: &serde_json::Value, keys: &[&str]| {
        keys.iter().any(|key| {
            object
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .is_some_and(|tokens| tokens > 0)
        })
    };
    iteration.get("type").and_then(serde_json::Value::as_str) == Some("message")
        && (reports(
            iteration,
            &[
                "input_tokens",
                "output_tokens",
                "cache_creation_input_tokens",
                "cache_read_input_tokens",
            ],
        ) || iteration.get("cache_creation").is_some_and(|split| {
            reports(
                split,
                &["ephemeral_5m_input_tokens", "ephemeral_1h_input_tokens"],
            )
        }))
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
