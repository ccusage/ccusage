use std::{
    cell::{Cell, RefCell},
    fs,
    marker::PhantomData,
    path::PathBuf,
    rc::Rc,
    sync::{
        Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use rustc_hash::FxHashMap;
use serde_json::{Value, json};

static ENABLED: AtomicBool = AtomicBool::new(false);
static THREADS: AtomicUsize = AtomicUsize::new(0);
static SESSION: OnceLock<Session> = OnceLock::new();

thread_local! {
    static STACK: RefCell<Vec<Frame>> = const { RefCell::new(Vec::new()) };
    static SEEN: Cell<bool> = const { Cell::new(false) };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AllocationTotals {
    pub calls: u64,
    pub bytes: u64,
}

impl AllocationTotals {
    #[must_use]
    const fn since(self, earlier: Self) -> Self {
        Self {
            calls: self.calls.saturating_sub(earlier.calls),
            bytes: self.bytes.saturating_sub(earlier.bytes),
        }
    }

    #[must_use]
    const fn plus(self, other: Self) -> Self {
        Self {
            calls: self.calls.saturating_add(other.calls),
            bytes: self.bytes.saturating_add(other.bytes),
        }
    }
}

struct Session {
    report: PathBuf,
    allocations: Option<fn() -> AllocationTotals>,
    started: Instant,
    start_allocations: AllocationTotals,
    store: Mutex<Store>,
}

impl Session {
    fn allocations(&self) -> AllocationTotals {
        self.allocations
            .map_or_else(AllocationTotals::default, |read| read())
    }
}

#[derive(Default)]
struct Store {
    spans: FxHashMap<&'static str, SpanMetrics>,
    counters: FxHashMap<&'static str, CounterMetrics>,
}

#[derive(Default)]
struct SpanMetrics {
    count: u64,
    total: Duration,
    self_time: Duration,
    max: Duration,
    allocations: AllocationTotals,
    self_allocations: AllocationTotals,
}

#[derive(Default)]
struct CounterMetrics {
    samples: u64,
    total: u64,
    max: u64,
}

struct Frame {
    name: &'static str,
    start: Instant,
    child_time: Duration,
    start_allocations: AllocationTotals,
    child_allocations: AllocationTotals,
}

pub(super) struct Guard {
    active: bool,
    _thread: PhantomData<Rc<()>>,
}

pub fn start(report: PathBuf, allocations: Option<fn() -> AllocationTotals>) {
    let session = Session {
        report,
        allocations,
        started: Instant::now(),
        start_allocations: allocations.map_or_else(AllocationTotals::default, |read| read()),
        store: Mutex::new(Store::default()),
    };
    if SESSION.set(session).is_ok() {
        ENABLED.store(true, Ordering::Relaxed);
    }
}

#[inline]
fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub(super) fn span(name: &'static str) -> Guard {
    let Some(session) = active_session() else {
        return Guard {
            active: false,
            _thread: PhantomData,
        };
    };
    let start_allocations = session.allocations();
    STACK.with_borrow_mut(|stack| {
        stack.push(Frame {
            name,
            start: Instant::now(),
            child_time: Duration::ZERO,
            start_allocations,
            child_allocations: AllocationTotals::default(),
        });
    });
    Guard {
        active: true,
        _thread: PhantomData,
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let Some(session) = SESSION.get() else {
            return;
        };
        let now = session.allocations();
        let Some(frame) = STACK.with_borrow_mut(Vec::pop) else {
            return;
        };
        let elapsed = frame.start.elapsed();
        let allocations = now.since(frame.start_allocations);
        STACK.with_borrow_mut(|stack| {
            if let Some(parent) = stack.last_mut() {
                parent.child_time += elapsed;
                parent.child_allocations = parent.child_allocations.plus(allocations);
            }
        });
        let mut store = session.store.lock().unwrap_or_else(PoisonError::into_inner);
        let metrics = store.spans.entry(frame.name).or_default();
        metrics.count += 1;
        metrics.total += elapsed;
        metrics.self_time += elapsed.saturating_sub(frame.child_time);
        metrics.max = metrics.max.max(elapsed);
        metrics.allocations = metrics.allocations.plus(allocations);
        metrics.self_allocations = metrics
            .self_allocations
            .plus(allocations.since(frame.child_allocations));
    }
}

pub(super) fn count(name: &'static str, value: u64) {
    let Some(session) = active_session() else {
        return;
    };
    let mut store = session.store.lock().unwrap_or_else(PoisonError::into_inner);
    let counter = store.counters.entry(name).or_default();
    counter.samples += 1;
    counter.total = counter.total.saturating_add(value);
    counter.max = counter.max.max(value);
}

fn active_session() -> Option<&'static Session> {
    if !enabled() {
        return None;
    }
    if !SEEN.replace(true) {
        THREADS.fetch_add(1, Ordering::Relaxed);
    }
    SESSION.get()
}

pub fn finish() {
    let Some(session) = SESSION.get() else {
        return;
    };
    if !ENABLED.swap(false, Ordering::Relaxed) {
        return;
    }
    let report = report(session);
    if let Ok(bytes) = serde_json::to_vec_pretty(&report) {
        let _ = fs::write(&session.report, bytes);
    }
}

fn report(session: &Session) -> Value {
    let threads = THREADS.load(Ordering::Relaxed);
    let allocations = session.allocations().since(session.start_allocations);
    let store = session.store.lock().unwrap_or_else(PoisonError::into_inner);
    let mut spans = store.spans.iter().collect::<Vec<_>>();
    spans.sort_unstable_by(|left, right| {
        right
            .1
            .self_time
            .cmp(&left.1.self_time)
            .then(left.0.cmp(right.0))
    });
    let mut counters = store.counters.iter().collect::<Vec<_>>();
    counters.sort_unstable_by_key(|(name, _)| *name);
    json!({
        "wall_ms": millis(session.started.elapsed()),
        "threads": threads,
        "allocation_attribution": if threads <= 1 {
            "exact"
        } else {
            "process-wide: span allocations include other threads; rerun with --single-thread"
        },
        "allocations": session.allocations.map(|_| allocation_json(allocations)),
        "spans": spans.into_iter().map(|(name, metrics)| json!({
            "name": name,
            "count": metrics.count,
            "total_ms": millis(metrics.total),
            "self_ms": millis(metrics.self_time),
            "max_ms": millis(metrics.max),
            "allocations": allocation_json(metrics.allocations),
            "self_allocations": allocation_json(metrics.self_allocations),
        })).collect::<Vec<_>>(),
        "counters": counters.into_iter().map(|(name, counter)| json!({
            "name": name,
            "samples": counter.samples,
            "total": counter.total,
            "max": counter.max,
        })).collect::<Vec<_>>(),
    })
}

fn allocation_json(allocations: AllocationTotals) -> Value {
    json!({ "calls": allocations.calls, "bytes": allocations.bytes })
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}
