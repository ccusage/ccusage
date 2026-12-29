use std::{
    collections::BTreeSet,
    io::{BufWriter, Write},
};

use serde::{Serialize, Serializer, ser::SerializeMap};
use serde_json::{Map, Value, json};

use crate::{
    ModelBreakdown, Result, Totals, UsageSummary,
    cli::{AgentReportKind, SharedArgs},
    cli_error,
};

mod delivery;
use ccusage_effects::{
    Effect, Handler, Step,
    pipe::{self, Close, Pipe, Wait},
};
use delivery::Destination;

/// Keeps the requested filter and cost visibility together until emission.
pub struct JsonOutput<'a> {
    destination: Destination<'a>,
    no_cost: bool,
}

pub fn json_output(shared: &SharedArgs) -> Option<JsonOutput<'_>> {
    Some(JsonOutput {
        destination: delivery::route(shared.json, shared.jq.as_deref())?,
        no_cost: shared.no_cost,
    })
}

/// Moves both values into the report, which `json!` would deep-copy.
pub fn report_with_totals(rows_key: &str, rows: Value, totals: Value) -> Value {
    Value::Object(Map::from_iter([
        (rows_key.to_string(), rows),
        ("totals".to_string(), totals),
    ]))
}

pub fn totals_json(rows: &[UsageSummary]) -> Value {
    Totals::from_summaries(rows).to_json()
}

impl Totals {
    fn to_json(&self) -> Value {
        let mut value = json!({
            "inputTokens": self.input_tokens,
            "outputTokens": self.output_tokens,
            "cacheCreationTokens": self.cache_creation_tokens,
            "cacheReadTokens": self.cache_read_tokens,
            "totalTokens": self.total_tokens,
            "totalCost": self.total_cost,
        });
        if let Some(credits) = self.credits {
            value["credits"] = json!(credits);
        }
        attach_unpriced_models(&mut value, self.unpriced_models.clone());
        attach_estimated_models(&mut value, self.estimated_models.clone());
        value
    }
}

pub(crate) fn unpriced_models<'a>(
    breakdowns: impl IntoIterator<Item = &'a ModelBreakdown>,
) -> Vec<String> {
    breakdowns
        .into_iter()
        .filter(|breakdown| breakdown.missing_pricing)
        .map(|breakdown| breakdown.model_name.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub(crate) fn estimated_models<'a>(
    breakdowns: impl IntoIterator<Item = &'a ModelBreakdown>,
) -> Vec<String> {
    breakdowns
        .into_iter()
        .filter(|breakdown| breakdown.estimated_pricing)
        .map(|breakdown| breakdown.model_name.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub fn attach_estimated_models(totals: &mut Value, models: Vec<String>) {
    if !models.is_empty() {
        totals["estimatedModels"] = json!(models);
    }
}

/// Adds `unpricedModels` to JSON totals when any model lacked pricing.
pub fn attach_unpriced_models(totals: &mut Value, models: Vec<String>) {
    if !models.is_empty() {
        totals["unpricedModels"] = json!(models);
    }
}

/// A single JSON value or sections in the order requested by the user.
/// Callers can supply values but cannot recover them through this type.
/// Serialization requires a report prepared with the output's cost policy.
///
/// ```compile_fail,E0277
/// use ccusage_core::output::ReportJson;
/// fn bypass(report: &ReportJson) { let _ = serde_json::to_string(report); }
/// ```
///
/// ```compile_fail,E0616
/// use ccusage_core::output::ReportJson;
/// fn unpack(report: ReportJson) { let _ = report.0; }
/// ```
pub struct ReportJson(Contents);

enum Contents {
    Single(Value),
    Sections(Vec<(&'static str, Value)>),
    Sessions(SessionRows, Value),
}

impl ReportJson {
    pub fn sessions(rows: Vec<UsageSummary>, metadata: bool) -> Self {
        let totals = totals_json(&rows);
        Self(Contents::Sessions(
            SessionRows {
                rows,
                metadata,
                no_cost: false,
            },
            totals,
        ))
    }

    pub fn sections(fields: Vec<(&'static str, Value)>) -> Self {
        Self(Contents::Sections(fields))
    }
}

impl From<Value> for ReportJson {
    fn from(value: Value) -> Self {
        Self(Contents::Single(value))
    }
}

/// A report with its cost policy applied and its destination fixed.
pub type PreparedJson<'a> = delivery::Prepared<'a, ReportJson>;

impl Effect for PreparedJson<'_> {
    type Output = Result<()>;
}

impl Serialize for PreparedJson<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match &self.report().0 {
            Contents::Single(value) => value.serialize(serializer),
            Contents::Sessions(rows, totals) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("sessions", rows)?;
                map.serialize_entry("totals", totals)?;
                map.end()
            }
            Contents::Sections(fields) => {
                let mut map = serializer.serialize_map(Some(fields.len()))?;
                for (key, value) in fields {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
        }
    }
}

impl<'a> JsonOutput<'a> {
    pub fn prepare(self, report: impl Into<ReportJson>) -> PreparedJson<'a> {
        delivery::prepare(report.into(), self.no_cost, self.destination)
    }

    pub fn print(self, report: impl Into<ReportJson>) -> Result<()> {
        let _span = crate::profiler::span("output.json");
        Terminal.handle(self.prepare(report))
    }
}

struct Terminal;

impl Handler<PreparedJson<'_>> for Terminal {
    fn handle(&self, mut request: PreparedJson<'_>) -> Result<()> {
        delivery::emit(&mut request)
    }
}

impl delivery::Report for ReportJson {
    type Error = crate::CliError;

    fn redact(&mut self) {
        match &mut self.0 {
            Contents::Single(value) => strip_cost_json(value),
            Contents::Sessions(rows, totals) => {
                rows.no_cost = true;
                strip_cost_json(totals);
            }
            Contents::Sections(fields) => {
                fields.retain_mut(|(key, value)| keep_report_field(key, value))
            }
        }
    }

    fn stdout(request: &mut PreparedJson<'_>) -> Result<()> {
        let mut stdout = BufWriter::new(ccusage_terminal::stdout());
        serde_json::to_writer_pretty(&mut stdout, request)?;
        stdout.write_all(b"\n")?;
        stdout.flush()?;
        Ok(())
    }

    fn jq(request: &mut PreparedJson<'_>, filter: &str) -> Result<()> {
        let child = std::process::Command::new("jq")
            .arg(filter)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::inherit())
            .spawn()
            .map_err(|error| cli_error(format!("failed to run jq: {error}")))?;
        pipe::deliver(Jq {
            child,
            value: request,
        })
    }
}

struct Jq<'a, 'filter> {
    child: std::process::Child,
    value: &'a PreparedJson<'filter>,
}

impl Pipe for Jq<'_, '_> {
    type Error = crate::CliError;

    fn write_and_close(step: Step<'_, Self, Close>) -> Result<()> {
        let (jq, Close) = step.into_parts();
        let stdin = jq
            .child
            .stdin
            .take()
            .ok_or_else(|| cli_error("jq stdin is unavailable"))?;
        let mut stdin = BufWriter::new(stdin);
        serde_json::to_writer(&mut stdin, jq.value)?;
        stdin.write_all(b"\n")?;
        stdin.flush()?;
        Ok(())
    }

    fn wait(step: Step<'_, Self, Wait>) -> Result<()> {
        let (jq, Wait) = step.into_parts();
        let status = jq.child.wait()?;
        if !status.success() {
            return Err(cli_error("jq failed"));
        }
        Ok(())
    }
}

pub fn json_float(value: f64) -> Value {
    if value.is_finite()
        && value.fract() == 0.0
        && value >= i64::MIN as f64
        && value <= i64::MAX as f64
    {
        json!(value as i64)
    } else {
        json!(value)
    }
}

fn keep_report_field(key: &str, value: &mut Value) -> bool {
    if value.is_array() || value.is_object() {
        strip_cost_json(value);
        return true;
    }
    !matches!(
        key,
        "totalCost" | "costUSD" | "cost" | "storedCost" | "costPerHour"
    )
}

fn strip_cost_json(value: &mut Value) {
    match value {
        Value::Object(map) => map.retain(|key, child| keep_report_field(key, child)),
        Value::Array(values) => {
            for child in values {
                strip_cost_json(child);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

struct SessionRows {
    rows: Vec<UsageSummary>,
    metadata: bool,
    no_cost: bool,
}

impl Serialize for SessionRows {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_seq(self.rows.iter().map(|row| AgentSummary {
            row,
            kind: AgentReportKind::Session,
            metadata: self.metadata,
            no_cost: self.no_cost,
        }))
    }
}

struct AgentSummary<'a> {
    row: &'a UsageSummary,
    kind: AgentReportKind,
    metadata: bool,
    no_cost: bool,
}

impl Serialize for AgentSummary<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let row = self.row;
        let mut map = serializer.serialize_map(None)?;
        // NOTE(2026-12-29): Only session rows go straight to the writer. Other periods get their key order from serde_json::Value.
        map.serialize_entry("cacheCreationTokens", &row.cache_creation_tokens)?;
        map.serialize_entry("cacheReadTokens", &row.cache_read_tokens)?;
        if let Some(credits) = row.credits {
            map.serialize_entry("credits", &credits)?;
        }
        if self.metadata {
            map.serialize_entry("firstActivity", &row.first_activity)?;
        }
        map.serialize_entry("inputTokens", &row.input_tokens)?;
        if self.metadata {
            map.serialize_entry("lastActivity", &row.last_activity)?;
        }
        if let Some(count) = row.message_count {
            map.serialize_entry("messageCount", &count)?;
        }
        if self.no_cost {
            let mut breakdowns =
                serde_json::to_value(&row.model_breakdowns).map_err(serde::ser::Error::custom)?;
            strip_cost_json(&mut breakdowns);
            map.serialize_entry("modelBreakdowns", &breakdowns)?;
        } else {
            map.serialize_entry("modelBreakdowns", &row.model_breakdowns)?;
        }
        map.serialize_entry("modelsUsed", &row.models_used)?;
        map.serialize_entry("outputTokens", &row.output_tokens)?;
        if self.metadata {
            map.serialize_entry("projectPath", &row.project_path)?;
        }
        map.serialize_entry(period_key(self.kind), summary_period(row))?;
        if !self.no_cost {
            map.serialize_entry("totalCost", &row.total_cost)?;
        }
        map.serialize_entry("totalTokens", &row.total_tokens())?;
        map.end()
    }
}

pub fn agent_summary_json(
    row: &UsageSummary,
    kind: AgentReportKind,
    include_session_metadata: bool,
) -> Value {
    json!(AgentSummary {
        row,
        kind,
        metadata: include_session_metadata,
        no_cost: false,
    })
}

pub fn summary_period(row: &UsageSummary) -> &str {
    row.date
        .as_deref()
        .or(row.week.as_deref())
        .or(row.month.as_deref())
        .or(row.session_id.as_deref())
        .unwrap_or_default()
}

fn period_key(kind: AgentReportKind) -> &'static str {
    match kind {
        AgentReportKind::Daily => "date",
        AgentReportKind::Weekly => "week",
        AgentReportKind::Monthly => "month",
        AgentReportKind::Session => "sessionId",
    }
}

pub fn json_value_u64(value: Option<&Value>) -> u64 {
    value.and_then(Value::as_u64).unwrap_or_default()
}

pub fn non_empty_json_string(value: Option<&Value>) -> Option<String> {
    let value = value?.as_str()?.trim();
    (!value.is_empty()).then(|| value.to_string())
}
