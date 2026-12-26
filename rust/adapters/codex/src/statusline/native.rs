use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, PoisonError},
    thread::JoinHandle,
};

use ccusage_adapter_common::source::ReportPricing;
use ccusage_core::{
    Diagnostics, Result,
    cli::{AgentReportKind, CodexStatuslineArgs, SharedArgs},
    date_at, format_currency, format_number, log_level, resolve_tz, sanitize_terminal_text,
};
use serde_json::Value;

use crate::{
    aggregate::{load_groups_from_file_selection, select_session_files},
    paths, report, resolve_codex_speed,
};

mod fingerprint;
use fingerprint::{Fingerprint, read_succeeded};

const MAX_PENDING_THREADS: usize = 16;
const MAX_CACHED_OUTPUTS: usize = 32;

#[derive(Default)]
struct State {
    pending: VecDeque<String>,
    stopped: bool,
    output: VecDeque<(String, String)>,
}

impl State {
    fn request(&mut self, thread_id: &str) -> String {
        // NOTE(2026-12-25): A read can arrive after the worker has sampled the file. Keep one follow-up pending so that update is visible.
        if !self.pending.iter().any(|id| id == thread_id) {
            if self.pending.len() == MAX_PENDING_THREADS {
                self.pending.pop_front();
            }
            self.pending.push_back(thread_id.to_owned());
        }
        let Some(position) = self.output.iter().position(|(id, _)| id == thread_id) else {
            return "Codex | Loading usage...".to_owned();
        };
        self.output.make_contiguous()[..=position].rotate_right(1);
        self.output[0].1.clone()
    }

    fn publish(&mut self, thread_id: String, output: String) {
        self.output.retain(|(id, _)| id != &thread_id);
        self.output.push_front((thread_id, output));
        self.output.truncate(MAX_CACHED_OUTPUTS);
    }
}

pub(super) struct NativeUsageReader {
    state: Arc<(Mutex<State>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

impl NativeUsageReader {
    pub(super) fn new(args: CodexStatuslineArgs) -> Self {
        let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let worker = Arc::clone(&state);
        let handle = ccusage_core::parallel::spawn_worker(move || {
            let pricing = ReportPricing::for_load(&args.shared, None);
            let mut cached = None;
            let mut last_warnings = Vec::new();
            loop {
                let thread_id = {
                    let (lock, ready) = &*worker;
                    let state = lock.lock().unwrap_or_else(PoisonError::into_inner);
                    let mut state = ready
                        .wait_while(state, |state| state.pending.is_empty() && !state.stopped)
                        .unwrap_or_else(PoisonError::into_inner);
                    if state.stopped {
                        return;
                    }
                    let Some(thread_id) = state.pending.pop_front() else {
                        continue;
                    };
                    thread_id
                };
                let diagnostics = Diagnostics::new("codex");
                let result = refresh(&args, &pricing, &thread_id, &mut cached, &diagnostics);
                let (output, warnings) =
                    refresh_output(result, &diagnostics, &args.shared, &mut last_warnings);
                for warning in warnings {
                    ccusage_core::errln!("{warning}");
                }
                let mut state = worker.0.lock().unwrap_or_else(PoisonError::into_inner);
                state.publish(thread_id, output);
            }
        });
        Self {
            state,
            worker: Some(handle),
        }
    }

    pub(super) fn read(&self, thread_id: &str) -> String {
        let mut state = self.state.0.lock().unwrap_or_else(PoisonError::into_inner);
        let output = state.request(thread_id);
        self.state.1.notify_one();
        output
    }
}

impl Drop for NativeUsageReader {
    fn drop(&mut self) {
        self.state
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .stopped = true;
        self.state.1.notify_one();
        // NOTE(2026-12-05, #2645): Profiling waits for the worker to merge its spans and counters before the report is written, which can hold MCP shutdown until an in-flight refresh ends. Runs that are not recording a profile still exit without waiting, so a slow refresh never delays their shutdown.
        if ccusage_core::profiler::is_recording()
            && let Some(worker) = self.worker.take()
        {
            let _ = worker.join();
        }
    }
}

fn refresh_output<'a>(
    result: Result<String>,
    diagnostics: &Diagnostics,
    shared: &SharedArgs,
    last_warnings: &'a mut Vec<String>,
) -> (String, &'a [String]) {
    let mut warnings = diagnostics.warnings(shared);
    let output = match result {
        Ok(output) => output,
        Err(error) => {
            if log_level() != Some(0) || shared.debug {
                let message = sanitize_terminal_text(&error.to_string());
                warnings.push(format!("WARN  codex: statusline refresh failed: {message}"));
            }
            "Codex | Usage unavailable".to_string()
        }
    };
    if warnings == *last_warnings {
        (output, &[])
    } else {
        *last_warnings = warnings;
        (output, last_warnings)
    }
}

struct CachedUsage {
    fingerprint: Fingerprint,
    session: Option<CachedSession>,
    today: Option<Reading>,
}

struct CachedSession {
    thread_id: String,
    reading: Reading,
}

struct Reading {
    totals: Totals,
    diagnostics: Diagnostics,
}

impl Reading {
    fn reuse(&self, diagnostics: &Diagnostics) -> Totals {
        diagnostics.merge(&self.diagnostics);
        self.totals
    }
}

impl CachedUsage {
    fn update(cache: &mut Option<Self>, fingerprint: Option<Fingerprint>) {
        if cache.as_ref().map(|usage| &usage.fingerprint) != fingerprint.as_ref() {
            *cache = fingerprint.map(|fingerprint| Self {
                fingerprint,
                session: None,
                today: None,
            });
        }
    }

    fn session_for(&self, thread_id: &str) -> Option<&Reading> {
        self.session
            .as_ref()
            .filter(|session| session.thread_id == thread_id)
            .map(|session| &session.reading)
    }
}

fn refresh(
    args: &CodexStatuslineArgs,
    pricing: &ReportPricing<'_>,
    thread_id: &str,
    cached: &mut Option<CachedUsage>,
    diagnostics: &Diagnostics,
) -> Result<String> {
    let mut shared = args.shared.clone();
    let timezone = resolve_tz(shared.timezone.as_ref());
    let today = date_at(shared.clock.now().into(), &timezone).into();
    shared.since = None;
    shared.until = None;
    let file_groups =
        paths::collect_deduped_codex_usage_files(&paths::codex_usage_sources()?, diagnostics);
    let speed = resolve_codex_speed(args.codex_speed);
    let fingerprint = Fingerprint::capture(today, timezone, speed, &file_groups, diagnostics);
    CachedUsage::update(cached, fingerprint);

    let pricing = pricing.get();
    let load = |files: &[Vec<std::path::PathBuf>], kind, shared: &SharedArgs| -> Result<_> {
        let isolated = diagnostics.isolated();
        let groups =
            load_groups_from_file_selection(&file_groups, files, shared, kind, pricing, &isolated)?;
        let totals = Totals::from_report(&report::totals_from_groups(
            &groups,
            pricing,
            speed,
            shared.mode,
        ));
        diagnostics.merge(&isolated);
        let reading = read_succeeded(&isolated).then_some(Reading {
            totals,
            diagnostics: isolated,
        });
        Ok((totals, reading))
    };

    let session = match cached
        .as_ref()
        .and_then(|cached| cached.session_for(thread_id))
    {
        Some(reading) => reading.reuse(diagnostics),
        None => {
            let files = select_session_files(&file_groups, thread_id, true);
            let (totals, reading) = load(&files, AgentReportKind::Session, &shared)?;
            if let (Some(cached), Some(reading)) = (cached.as_mut(), reading) {
                cached.session = Some(CachedSession {
                    thread_id: thread_id.to_owned(),
                    reading,
                });
            }
            totals
        }
    };

    let today = match cached.as_ref().and_then(|cached| cached.today.as_ref()) {
        Some(reading) => reading.reuse(diagnostics),
        None => {
            shared.since = Some(today);
            shared.until = Some(today);
            let files = file_groups
                .iter()
                .map(|group| {
                    paths::filter_codex_usage_files(group.source.dir(), &group.files, &shared)
                })
                .collect::<Vec<_>>();
            let (totals, reading) = load(&files, AgentReportKind::Daily, &shared)?;
            if let Some(cached) = cached.as_mut() {
                cached.today = reading;
            }
            totals
        }
    };

    Ok(format_native(session, today, shared.no_cost))
}

#[derive(Clone, Copy)]
struct Totals {
    tokens: u64,
    cost: f64,
    incomplete: bool,
}

impl Totals {
    fn from_report(summary: &Value) -> Self {
        Self {
            tokens: summary["totalTokens"].as_u64().unwrap_or_default(),
            cost: summary["costUSD"].as_f64().unwrap_or_default(),
            incomplete: summary["unpricedModels"]
                .as_array()
                .is_some_and(|models| !models.is_empty()),
        }
    }
}

fn format_native(session: Totals, today: Totals, no_cost: bool) -> String {
    let tokens = format_number(session.tokens);
    if no_cost {
        return format!(
            "Codex | Session: {tokens} tokens | Today: {} tokens",
            format_number(today.tokens)
        );
    }
    let mut text = format!(
        "Codex | Est. {} session / {} today | {tokens} tokens",
        format_currency(session.cost),
        format_currency(today.cost),
    );
    if session.incomplete || today.incomplete {
        text.push_str(" (incomplete pricing)");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::CodexUsageSource;
    use ccusage_test_support::Fixture;

    #[test]
    fn refresh_failure_is_reported_once_until_the_warning_changes() {
        let diagnostics = Diagnostics::new("codex");
        let shared = SharedArgs {
            debug: true,
            ..Default::default()
        };
        let mut last = Vec::new();
        for expected in [1, 0] {
            let (output, warnings) = refresh_output(
                Err(ccusage_core::cli_error("fake refresh failure")),
                &diagnostics,
                &shared,
                &mut last,
            );
            assert_eq!(output, "Codex | Usage unavailable");
            assert_eq!(warnings.len(), expected);
            if let Some(warning) = warnings.first() {
                assert!(warning.ends_with("fake refresh failure"), "{warning}");
            }
        }
        let (_, warnings) =
            refresh_output(Ok("usage".to_string()), &diagnostics, &shared, &mut last);
        assert!(warnings.is_empty());
        let (_, warnings) = refresh_output(
            Err(ccusage_core::cli_error("fake refresh failure")),
            &diagnostics,
            &shared,
            &mut last,
        );
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn requests_during_a_refresh_queue_one_follow_up() {
        let mut state = State::default();
        assert_eq!(state.request("a"), "Codex | Loading usage...");
        let first = state.pending.pop_front().unwrap();
        state.publish(first, "previous".into());
        assert_eq!(state.request("a"), "previous");
        let active = state.pending.pop_front().unwrap();
        for _ in 0..100 {
            assert_eq!(state.request("a"), "previous");
        }
        state.publish(active, "snapshot".into());
        let next = state.pending.pop_front().unwrap();
        assert_eq!(next, "a");
        assert!(state.pending.is_empty());
        state.publish(next, "latest".into());
        assert_eq!(state.request("a"), "latest");
        assert_eq!(state.output.len(), 1);
    }

    #[test]
    fn thread_churn_keeps_recent_work_and_recently_requested_results() {
        let mut state = State::default();
        for index in 0..MAX_CACHED_OUTPUTS {
            state.publish(index.to_string(), format!("output-{index}"));
        }
        assert_eq!(state.request("0"), "output-0");
        state.publish("new".into(), "new output".into());
        assert_eq!(state.output.len(), MAX_CACHED_OUTPUTS);
        assert_eq!(state.request("0"), "output-0");
        assert_eq!(state.request("1"), "Codex | Loading usage...");

        for index in 0..MAX_PENDING_THREADS * 2 {
            state.request(&format!("thread-{index}"));
        }
        let expected = (MAX_PENDING_THREADS..MAX_PENDING_THREADS * 2)
            .map(|index| format!("thread-{index}"))
            .collect::<VecDeque<_>>();
        assert_eq!(state.pending, expected);
    }

    #[test]
    fn thread_changes_reuse_today_until_the_zone_changes_even_on_the_same_date() {
        use crate::test_support::token_count_line;
        use ccusage_core::cli::{ReportClock, ReportTimezone};
        use ccusage_test_support::Environment;

        ccusage_test_support::install_pricing_snapshots();
        let fixture = Fixture::new();
        let thread_one = "0199e106-f147-72d2-87dc-387af8a62d14";
        let thread_two = "0199e106-f147-72d2-87dc-387af8a62d15";
        for (thread, hour, input) in [(thread_one, "18", 10), (thread_two, "02", 15)] {
            fixture.write_file(
                format!("sessions/rollout-2026-09-12T{hour}-00-00-{thread}.jsonl"),
                token_count_line(
                    &format!("2026-09-12T{hour}:00:00Z"),
                    "gpt-5",
                    serde_json::json!({"input_tokens":input, "total_tokens":input}),
                ),
            );
        }
        Environment::with_var("CODEX_HOME", fixture.root()).run(|| {
            let mut args = CodexStatuslineArgs {
                shared: SharedArgs {
                    clock: ReportClock::Fixed("2026-09-12T10:00:00Z".parse().unwrap()),
                    timezone: Some(ReportTimezone::UTC),
                    offline: true,
                    no_cost: true,
                    ..Default::default()
                },
                codex_speed: Default::default(),
                session_id: None,
                mcp: true,
            };
            let pricing = ReportPricing::for_load(&args.shared, None);
            let mut cache = None;
            let load =
                |args: &CodexStatuslineArgs, thread: &str, cache: &mut Option<CachedUsage>| {
                    refresh(args, &pricing, thread, cache, &Diagnostics::new("codex")).unwrap()
                };
            assert_eq!(
                load(&args, thread_one, &mut cache),
                "Codex | Session: 10 tokens | Today: 25 tokens"
            );
            // NOTE(2026-12-25): The real files add up to 25. A sentinel distinguishes a cache hit from a second scan producing the same total.
            cache
                .as_mut()
                .unwrap()
                .today
                .as_mut()
                .unwrap()
                .totals
                .tokens = 123;
            assert_eq!(
                load(&args, thread_two, &mut cache),
                "Codex | Session: 15 tokens | Today: 123 tokens"
            );
            args.shared.timezone = Some("Asia/Tokyo".parse().unwrap());
            let next = load(&args, thread_two, &mut cache);
            assert_eq!(next, "Codex | Session: 15 tokens | Today: 15 tokens");
            assert_eq!(next, load(&args, thread_two, &mut None));
        });
    }

    #[test]
    fn daily_totals_remain_reusable_after_a_thread_change() {
        let fixture = Fixture::new();
        fixture.write_file("sessions/rollout.jsonl", "{}");
        let source = CodexUsageSource::new(fixture.path("sessions"), fixture.root().to_owned());
        let fingerprint = || {
            let diagnostics = Diagnostics::new("codex");
            let groups = paths::collect_deduped_codex_usage_files(
                std::slice::from_ref(&source),
                &diagnostics,
            );
            Fingerprint::capture(
                "20260912".parse().unwrap(),
                jiff::tz::TimeZone::UTC,
                crate::speed::CodexSpeedPolicy::Auto,
                &groups,
                &diagnostics,
            )
            .unwrap()
        };
        let reading = |tokens| Reading {
            totals: Totals {
                tokens,
                cost: 0.0,
                incomplete: false,
            },
            diagnostics: Diagnostics::new("codex"),
        };
        let mut cache = Some(CachedUsage {
            fingerprint: fingerprint(),
            session: Some(CachedSession {
                thread_id: "first".to_owned(),
                reading: reading(10),
            }),
            today: Some(reading(25)),
        });

        CachedUsage::update(&mut cache, Some(fingerprint()));
        let usage = cache.as_ref().unwrap();
        assert_eq!(usage.session_for("first").unwrap().totals.tokens, 10);
        assert!(usage.session_for("second").is_none());
        assert_eq!(usage.today.as_ref().unwrap().totals.tokens, 25);

        fixture.write_file("sessions/rollout.jsonl", "{}\n{}");
        CachedUsage::update(&mut cache, Some(fingerprint()));
        let usage = cache.as_ref().unwrap();
        assert!(usage.session.is_none());
        assert!(usage.today.is_none());

        CachedUsage::update(&mut cache, None);
        assert!(cache.is_none());
    }

    #[test]
    fn a_poisoned_state_still_serves_cached_usage_and_shuts_down() {
        let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let reader = NativeUsageReader {
            state: Arc::clone(&state),
            worker: None,
        };
        let poisoned = Arc::clone(&state);
        let result = ccusage_core::parallel::spawn_worker(move || {
            let mut state = poisoned.0.lock().unwrap();
            state.publish("thread".to_string(), "usage".to_string());
            panic!("poison the state");
        })
        .join();
        assert!(result.is_err());
        assert_eq!(reader.read("thread"), "usage");
        drop(reader);
        assert!(
            state
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .stopped
        );
    }
}
