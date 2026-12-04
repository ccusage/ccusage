use std::sync::atomic::{AtomicU64, Ordering};

use ccusage_test_support::Fixture;

use super::{AllocationTotals, count, finish, start};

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

#[test]
fn reports_self_cost_apart_from_nested_spans_and_sums_counters() {
    let fixture = Fixture::new();
    let report = fixture.path("profile.json");
    start(report.clone(), Some(fake_allocations));

    crate::profile!("outer", {
        allocate(2);
        crate::profile!("inner", allocate(3));
        crate::profile!("inner", allocate(4));
    });
    count("io.open", 1);
    count("io.read.bytes", 10);
    count("io.read.bytes", 30);
    finish();

    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
    let span = |name: &str| {
        report["spans"]
            .as_array()
            .unwrap()
            .iter()
            .find(|span| span["name"] == name)
            .unwrap()
            .clone()
    };
    let counter = |name: &str| {
        report["counters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|counter| counter["name"] == name)
            .unwrap()
            .clone()
    };
    assert_eq!(report["threads"], 1);
    assert_eq!(report["allocation_attribution"], "exact");
    assert_eq!(report["allocations"]["calls"], 9);
    assert_eq!(span("outer")["count"], 1);
    assert_eq!(span("outer")["allocations"]["calls"], 9);
    assert_eq!(span("outer")["self_allocations"]["calls"], 2);
    assert_eq!(span("inner")["count"], 2);
    assert_eq!(span("inner")["allocations"]["calls"], 7);
    assert_eq!(span("inner")["self_allocations"]["bytes"], 56);
    assert_eq!(counter("io.open")["total"], 1);
    assert_eq!(counter("io.read.bytes")["samples"], 2);
    assert_eq!(counter("io.read.bytes")["total"], 40);
    assert_eq!(counter("io.read.bytes")["max"], 30);
}
