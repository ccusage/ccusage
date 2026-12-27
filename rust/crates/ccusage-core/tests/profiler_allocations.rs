#![cfg(feature = "profiling")]

use std::{alloc::System, hint::black_box};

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
fn profiler_bookkeeping_allocations_land_in_no_span() {
    let fixture = Fixture::new();
    let report = fixture.path("profile.json");
    let counters: Vec<&'static str> = (0..64)
        .map(|index| &*Box::leak(format!("counter.{index}").into_boxed_str()))
        .collect();
    let spans: Vec<&'static str> = (0..64)
        .map(|index| &*Box::leak(format!("span.{index}").into_boxed_str()))
        .collect();
    start(
        report.clone(),
        Some(AllocationSource {
            allocator: "system",
            read: allocations,
        }),
    );

    {
        let _outer = span("outer");
        for counter in &counters {
            count(counter, 1);
        }
        for name in &spans {
            let _empty = span(name);
        }
        {
            let _inner = span("inner");
            black_box(Vec::<u8>::with_capacity(4096));
        }
    }
    finish();

    let report: Value = serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
    let overhead = report["profiler_overhead"]["allocations"]["calls"]
        .as_u64()
        .unwrap();
    assert!(overhead > 0, "the counter and span maps never grew");
    assert_eq!(report["allocations"]["calls"], overhead + 1);
    assert_eq!(
        report["allocations"]["bytes"],
        report["profiler_overhead"]["allocations"]["bytes"]
            .as_u64()
            .unwrap()
            + 4096
    );
    assert_eq!(span_named(&report, "inner")["self_allocations"]["calls"], 1);
    assert_eq!(
        span_named(&report, "inner")["self_allocations"]["bytes"],
        4096
    );
    assert_eq!(span_named(&report, "outer")["allocations"]["calls"], 1);
    assert_eq!(span_named(&report, "outer")["self_allocations"]["calls"], 0);
    for name in &spans {
        assert_eq!(span_named(&report, name)["allocations"]["calls"], 0);
    }
}
