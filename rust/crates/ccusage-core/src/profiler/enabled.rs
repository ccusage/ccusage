use std::{
    cell::RefCell,
    fs, io,
    marker::PhantomData,
    mem,
    ops::AddAssign,
    path::PathBuf,
    rc::Rc,
    sync::{
        Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use rustc_hash::{FxBuildHasher, FxHashMap};
use serde_json::{Value, json};

static ENABLED: AtomicBool = AtomicBool::new(false);
static SESSION: OnceLock<Session> = OnceLock::new();

thread_local! {
    static LOCAL: RefCell<Local> = const { RefCell::new(Local::new()) };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AllocationTotals {
    pub calls: u64,
    pub bytes: u64,
}

impl AllocationTotals {
    const fn since(self, earlier: Self) -> Self {
        Self {
            calls: self.calls.saturating_sub(earlier.calls),
            bytes: self.bytes.saturating_sub(earlier.bytes),
        }
    }
}

impl AddAssign for AllocationTotals {
    fn add_assign(&mut self, other: Self) {
        self.calls = self.calls.saturating_add(other.calls);
        self.bytes = self.bytes.saturating_add(other.bytes);
    }
}

/// Reads the calling thread's allocator totals since the thread started.
///
/// The profiler reads it at every span boundary, so spans and profiler
/// overhead count only the work of the thread that recorded them.
#[derive(Clone, Copy)]
pub struct AllocationSource {
    pub allocator: &'static str,
    pub read: fn() -> AllocationTotals,
}

struct Session {
    report: PathBuf,
    allocations: Option<AllocationSource>,
    started: Instant,
    threads: AtomicUsize,
    merged: Mutex<Store>,
}

impl Session {
    fn allocations(&self) -> AllocationTotals {
        self.allocations
            .map_or_else(AllocationTotals::default, |source| (source.read)())
    }

    fn mark(&self) -> Mark {
        Mark {
            time: Instant::now(),
            allocations: self.allocations(),
        }
    }

    fn merge(&self, store: Store) {
        self.merged
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .merge(store);
    }
}

#[derive(Clone, Copy)]
struct Mark {
    time: Instant,
    allocations: AllocationTotals,
}

impl Mark {
    fn since(self, earlier: Self) -> Cost {
        Cost {
            time: self.time.saturating_duration_since(earlier.time),
            allocations: self.allocations.since(earlier.allocations),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Cost {
    time: Duration,
    allocations: AllocationTotals,
}

impl Cost {
    const ZERO: Self = Self {
        time: Duration::ZERO,
        allocations: AllocationTotals { calls: 0, bytes: 0 },
    };

    const fn without(self, other: Self) -> Self {
        Self {
            time: self.time.saturating_sub(other.time),
            allocations: self.allocations.since(other.allocations),
        }
    }
}

impl AddAssign for Cost {
    fn add_assign(&mut self, other: Self) {
        self.time += other.time;
        self.allocations += other.allocations;
    }
}

#[derive(Default)]
struct Store {
    spans: FxHashMap<&'static str, SpanMetrics>,
    counters: FxHashMap<&'static str, CounterMetrics>,
    overhead: Cost,
    allocations: AllocationTotals,
}

impl Store {
    const fn new() -> Self {
        Self {
            spans: FxHashMap::with_hasher(FxBuildHasher),
            counters: FxHashMap::with_hasher(FxBuildHasher),
            overhead: Cost::ZERO,
            allocations: AllocationTotals { calls: 0, bytes: 0 },
        }
    }

    fn merge(&mut self, other: Self) {
        for (name, metrics) in other.spans {
            let merged = self.spans.entry(name).or_default();
            merged.count += metrics.count;
            merged.total += metrics.total;
            merged.self_time += metrics.self_time;
            merged.max = merged.max.max(metrics.max);
            merged.allocations += metrics.allocations;
            merged.self_allocations += metrics.self_allocations;
        }
        for (name, counter) in other.counters {
            let merged = self.counters.entry(name).or_default();
            merged.samples += counter.samples;
            merged.total = merged.total.saturating_add(counter.total);
            merged.max = merged.max.max(counter.max);
        }
        self.overhead += other.overhead;
        self.allocations += other.allocations;
    }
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
    id: u64,
    name: &'static str,
    start: Mark,
    own: Cost,
    overhead_at_open: Cost,
}

struct Local {
    stack: Vec<Frame>,
    store: Store,
    seen: bool,
    next_frame: u64,
    checkpoint: Option<Mark>,
    overhead: Cost,
    reported_allocations: AllocationTotals,
}

impl Local {
    const fn new() -> Self {
        Self {
            stack: Vec::new(),
            store: Store::new(),
            seen: false,
            next_frame: 0,
            checkpoint: None,
            overhead: Cost::ZERO,
            reported_allocations: AllocationTotals { calls: 0, bytes: 0 },
        }
    }

    fn touch(&mut self, session: &Session) {
        if !self.seen {
            self.seen = true;
            session.threads.fetch_add(1, Ordering::Relaxed);
        }
    }

    // NOTE(2026-12-04, #2645): Self cost is what accrues between profiler calls while a frame is the innermost open one. Subtracting child totals instead double counts when guards drop out of order, because the overlapping children both include the same work.
    fn settle(&mut self, at: Mark) {
        if let (Some(checkpoint), Some(frame)) = (self.checkpoint, self.stack.last_mut()) {
            frame.own += at.since(checkpoint);
        }
    }

    // NOTE(2026-12-05, #2645): A span excludes the profiler overhead this thread recorded between its open and close, read from a running total that never resets. Passing overhead up through parents instead leaks it into an outer span that closes while an inner one still holds it.
    fn charge(&mut self, overhead: Cost) {
        self.store.overhead += overhead;
        self.overhead += overhead;
    }

    fn report_allocations(&mut self, at: AllocationTotals) {
        self.store.allocations += at.since(self.reported_allocations);
        self.reported_allocations = at;
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        if let Some(session) = SESSION.get() {
            self.report_allocations(session.allocations());
            session.merge(mem::take(&mut self.store));
        }
    }
}

pub(super) struct Guard {
    frame: Option<u64>,
    _thread: PhantomData<Rc<()>>,
}

pub fn start(report: PathBuf, allocations: Option<AllocationSource>) {
    let session = Session {
        report,
        allocations,
        started: Instant::now(),
        threads: AtomicUsize::new(0),
        merged: Mutex::new(Store::new()),
    };
    let started = session.allocations();
    if SESSION.set(session).is_ok() {
        // NOTE(2026-12-05): The starting thread reports allocations from its total at start, while workers report from zero. Allocator counters are per thread and begin when the thread does, so only the starting thread has work from before the session.
        LOCAL.with_borrow_mut(|local| local.reported_allocations = started);
        ENABLED.store(true, Ordering::Relaxed);
    }
}

fn active_session() -> Option<&'static Session> {
    if !ENABLED.load(Ordering::Relaxed) {
        return None;
    }
    SESSION.get()
}

pub(super) fn is_recording() -> bool {
    active_session().is_some()
}

pub(super) fn span(name: &'static str) -> Guard {
    let Some(session) = active_session() else {
        return Guard {
            frame: None,
            _thread: PhantomData,
        };
    };
    let begin = session.mark();
    let id = LOCAL.with_borrow_mut(|local| {
        local.touch(session);
        local.settle(begin);
        let id = local.next_frame;
        local.next_frame += 1;
        local.stack.push(Frame {
            id,
            name,
            start: begin,
            own: Cost::ZERO,
            overhead_at_open: Cost::ZERO,
        });
        let opened = session.mark();
        local.checkpoint = Some(opened);
        local.charge(opened.since(begin));
        let overhead = local.overhead;
        if let Some(frame) = local.stack.last_mut() {
            frame.start = opened;
            frame.overhead_at_open = overhead;
        }
        id
    });
    Guard {
        frame: Some(id),
        _thread: PhantomData,
    }
}

impl Drop for Guard {
    // NOTE(2026-12-04, #2643): A guard closes the frame it opened even while a later guard is still open, and that later span then reports to the frame below the closed one. Popping the top frame instead would close the later span early and charge its remaining work to the earlier one.
    fn drop(&mut self) {
        let Some(id) = self.frame else {
            return;
        };
        let Some(session) = SESSION.get() else {
            return;
        };
        let end = session.mark();
        LOCAL.with_borrow_mut(|local| {
            let Some(position) = local.stack.iter().rposition(|frame| frame.id == id) else {
                return;
            };
            local.settle(end);
            let frame = local.stack.remove(position);
            let spent = end
                .since(frame.start)
                .without(local.overhead.without(frame.overhead_at_open));
            let metrics = local.store.spans.entry(frame.name).or_default();
            metrics.count += 1;
            metrics.total += spent.time;
            metrics.self_time += frame.own.time;
            metrics.max = metrics.max.max(spent.time);
            metrics.allocations += spent.allocations;
            metrics.self_allocations += frame.own.allocations;
            let closed = session.mark();
            local.checkpoint = Some(closed);
            local.charge(closed.since(end));
        });
    }
}

pub(super) fn count(name: &'static str, value: u64) {
    let Some(session) = active_session() else {
        return;
    };
    let begin = session.mark();
    LOCAL.with_borrow_mut(|local| {
        local.touch(session);
        local.settle(begin);
        let counter = local.store.counters.entry(name).or_default();
        counter.samples += 1;
        counter.total = counter.total.saturating_add(value);
        counter.max = counter.max.max(value);
        let counted = session.mark();
        local.checkpoint = Some(counted);
        local.charge(counted.since(begin));
    });
}

// NOTE(2026-12-04): Workers merge their thread-local store when their closure returns or unwinds, not in a TLS destructor. `thread::scope` stops waiting once each closure returns, which can be before TLS destructors run, so a destructor-only merge could miss the report.
pub(super) fn flush_thread() {
    let Some(session) = SESSION.get() else {
        return;
    };
    let begin = session.mark();
    let store = LOCAL.with_borrow_mut(|local| {
        local.report_allocations(begin.allocations);
        mem::take(&mut local.store)
    });
    let mut merged = session
        .merged
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    merged.merge(store);
    merged.overhead += session.mark().since(begin);
}

pub fn finish() {
    let Some(session) = SESSION.get() else {
        return;
    };
    if !ENABLED.swap(false, Ordering::Relaxed) {
        return;
    }
    flush_thread();
    let written = serde_json::to_vec_pretty(&report(session))
        .map_err(io::Error::from)
        .and_then(|bytes| fs::write(&session.report, bytes));
    if let Err(error) = written {
        ccusage_terminal::errln!(
            "ccusage: could not write the profile report to {}: {error}",
            session.report.display()
        );
    }
}

fn report(session: &Session) -> Value {
    let threads = session.threads.load(Ordering::Relaxed);
    let store = session
        .merged
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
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
        "instrumented_threads": threads,
        "allocator": session.allocations.map(|source| source.allocator),
        "allocation_attribution": "per thread: spans and profiler_overhead count only the allocator calls of the thread that recorded them, and allocations sums the instrumented threads",
        "allocations": session.allocations.map(|_| allocation_json(store.allocations)),
        "profiler_overhead": {
            "time_ms": millis(store.overhead.time),
            "allocations": session.allocations.map(|_| allocation_json(store.overhead.allocations)),
        },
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
