#![cfg(feature = "profiling")]

use std::{cell::Cell, thread};

use ccusage_core::{
    parallel::spawn_scoped_worker,
    profiler::{AllocationSource, AllocationTotals, count, finish, start},
};
use ccusage_test_support::Fixture;
use serde_json::Value;

thread_local! {
    static FAKE_ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

fn fake_allocations() -> AllocationTotals {
    let calls = FAKE_ALLOCATIONS.get();
    AllocationTotals {
        calls,
        bytes: calls * 8,
    }
}

fn allocate(calls: u64) {
    FAKE_ALLOCATIONS.set(FAKE_ALLOCATIONS.get() + calls);
}

fn named<'a>(report: &'a Value, list: &str, name: &str) -> &'a Value {
    report[list]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["name"] == name)
        .unwrap_or(&Value::Null)
}

#[test]
fn reports_self_cost_apart_from_nested_spans_and_merges_worker_threads() {
    let fixture = Fixture::new();
    let report = fixture.path("profile.json");
    allocate(17);
    start(
        report.clone(),
        Some(AllocationSource {
            allocator: "fake",
            read: fake_allocations,
        }),
    );

    ccusage_core::profile!("outer", {
        allocate(2);
        thread::scope(|scope| {
            spawn_scoped_worker(scope, || {
                ccusage_core::profile!("worker", {
                    allocate(5);
                    count("io.read.plain_bytes", 5);
                });
            })
            .join()
            .unwrap();
            spawn_scoped_worker(scope, || allocate(23)).join().unwrap();
        });
        ccusage_core::profile!("inner", allocate(3));
        ccusage_core::profile!("inner", allocate(4));
    });
    count("io.open", 1);
    count("io.read.plain_bytes", 10);
    count("io.read.plain_bytes", 30);
    finish();

    let report: Value = serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
    assert_eq!(report["instrumented_threads"], 2);
    assert_eq!(report["allocator"], "fake");
    assert!(
        report["allocation_attribution"]
            .as_str()
            .unwrap()
            .starts_with("per thread")
    );
    assert_eq!(report["allocations"]["calls"], 14);
    assert_eq!(report["allocations"]["bytes"], 112);
    assert_eq!(report["profiler_overhead"]["allocations"]["calls"], 0);
    assert_eq!(named(&report, "spans", "outer")["count"], 1);
    assert_eq!(named(&report, "spans", "outer")["allocations"]["calls"], 9);
    assert_eq!(
        named(&report, "spans", "outer")["self_allocations"]["calls"],
        2
    );
    assert_eq!(named(&report, "spans", "inner")["count"], 2);
    assert_eq!(named(&report, "spans", "inner")["allocations"]["calls"], 7);
    assert_eq!(
        named(&report, "spans", "inner")["self_allocations"]["bytes"],
        56
    );
    assert_eq!(named(&report, "spans", "worker")["count"], 1);
    assert_eq!(named(&report, "spans", "worker")["allocations"]["calls"], 5);
    assert_eq!(named(&report, "counters", "io.open")["total"], 1);
    let read = named(&report, "counters", "io.read.plain_bytes");
    assert_eq!(read["samples"], 3);
    assert_eq!(read["total"], 45);
    assert_eq!(read["max"], 30);
}
