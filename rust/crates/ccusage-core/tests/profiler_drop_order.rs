#![cfg(feature = "profiling")]

use std::sync::atomic::{AtomicU64, Ordering};

use ccusage_core::profiler::{AllocationSource, AllocationTotals, finish, span, start};
use ccusage_test_support::Fixture;
use serde_json::Value;

static FAKE_ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

fn fake_allocations() -> AllocationTotals {
    let calls = FAKE_ALLOCATIONS.load(Ordering::Relaxed);
    AllocationTotals {
        calls,
        bytes: calls * 8,
    }
}

fn allocate(calls: u64) {
    FAKE_ALLOCATIONS.fetch_add(calls, Ordering::Relaxed);
}

fn span_named<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["spans"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|span| span["name"] == name)
        .unwrap_or(&Value::Null)
}

#[test]
fn dropping_an_outer_guard_first_keeps_the_inner_span_open() {
    let fixture = Fixture::new();
    let report = fixture.path("profile.json");
    start(
        report.clone(),
        Some(AllocationSource {
            allocator: "fake",
            read: fake_allocations,
        }),
    );

    let root = span("root");
    let outer = span("outer");
    allocate(1);
    let inner = span("inner");
    allocate(2);
    drop(outer);
    allocate(4);
    drop(inner);
    allocate(8);
    drop(root);
    finish();

    let report: Value = serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
    assert_eq!(span_named(&report, "outer")["count"], 1);
    assert_eq!(span_named(&report, "outer")["allocations"]["calls"], 3);
    assert_eq!(span_named(&report, "inner")["count"], 1);
    assert_eq!(span_named(&report, "inner")["allocations"]["calls"], 6);
    assert_eq!(span_named(&report, "root")["allocations"]["calls"], 15);
}
