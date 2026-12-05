#![cfg(feature = "profiling")]

use std::{
    cell::RefCell,
    panic,
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

use ccusage_core::{
    parallel::spawn_scoped_worker,
    profiler::{count, finish, start},
};
use ccusage_test_support::Fixture;
use serde_json::Value;

struct HoldThreadExit(Receiver<()>);

impl Drop for HoldThreadExit {
    fn drop(&mut self) {
        let _ = self.0.recv_timeout(Duration::from_secs(10));
    }
}

// NOTE(2026-12-04, #2643): `HOLD` is set after the profiler's thread-local, so its destructor runs first and holds back the profiler's thread-exit merge until the report is written. Without the hold, that merge can win the race and hide a worker that never flushed on unwind.
thread_local! {
    static HOLD: RefCell<Option<HoldThreadExit>> = const { RefCell::new(None) };
}

#[test]
fn a_panicking_worker_reaches_the_report_before_its_thread_exits() {
    let fixture = Fixture::new();
    let report = fixture.path("profile.json");
    start(report.clone(), None);
    let (release, hold) = mpsc::channel();

    let scoped = panic::catch_unwind(|| {
        thread::scope(|scope| {
            spawn_scoped_worker(scope, move || {
                ccusage_core::profile!("worker", {
                    count("io.open", 1);
                    HOLD.set(Some(HoldThreadExit(hold)));
                    panic!("worker failed");
                })
            });
        });
    });
    assert!(scoped.is_err());
    finish();
    release.send(()).unwrap();

    let report: Value = serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
    let worker = report["spans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|span| span["name"] == "worker");
    assert_eq!(worker.map(|span| span["count"].clone()), Some(1.into()));
    let opens = report["counters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|counter| counter["name"] == "io.open");
    assert_eq!(
        opens.map(|counter| counter["total"].clone()),
        Some(1.into())
    );
}
