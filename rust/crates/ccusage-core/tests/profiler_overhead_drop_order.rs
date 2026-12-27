#![cfg(feature = "profiling")]

use std::alloc::System;

use ccusage_alloc_counter::CountingAlloc;
use ccusage_core::profiler::{AllocationSource, AllocationTotals, count, finish, span, start};
use ccusage_test_support::Fixture;
use serde_json::Value;

#[global_allocator]
static ALLOCATOR: CountingAlloc<System> = CountingAlloc::new(System);

fn allocations() -> AllocationTotals {
    let stats = ccusage_alloc_counter::thread_snapshot();
    AllocationTotals {
        calls: stats.allocations.saturating_add(stats.reallocations),
        bytes: stats.bytes_allocated,
    }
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
fn bookkeeping_under_a_still_open_inner_span_stays_out_of_the_closed_outer_span() {
    let fixture = Fixture::new();
    let report = fixture.path("profile.json");
    start(
        report.clone(),
        Some(AllocationSource {
            allocator: "system",
            read: allocations,
        }),
    );

    let outer = span("outer");
    let inner = span("inner");
    count("first.counter", 1);
    drop(outer);
    drop(inner);
    finish();

    let report: Value = serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
    let overhead = report["profiler_overhead"]["allocations"]["calls"]
        .as_u64()
        .unwrap();
    assert!(overhead > 0, "the counter map never grew");
    assert_eq!(
        report["allocations"],
        report["profiler_overhead"]["allocations"]
    );
    for name in ["outer", "inner"] {
        let span = span_named(&report, name);
        assert_eq!(span["allocations"]["calls"], 0, "{name}: {span}");
        assert_eq!(span["self_allocations"]["calls"], 0, "{name}: {span}");
    }
}
