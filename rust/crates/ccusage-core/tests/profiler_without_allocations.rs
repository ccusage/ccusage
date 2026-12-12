#![cfg(feature = "profiling")]

use ccusage_core::profiler::{finish, start};
use ccusage_test_support::Fixture;
use serde_json::Value;

#[test]
fn spans_report_no_allocations_when_allocation_tracking_is_unavailable() {
    let fixture = Fixture::new();
    let report = fixture.path("profile.json");
    start(report.clone(), None);

    ccusage_core::profile!("outer", ccusage_core::profile!("inner", ()));
    finish();

    let report: Value = serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
    assert_eq!(report["allocations"], Value::Null);
    let spans = report["spans"].as_array().unwrap();
    assert_eq!(spans.len(), 2);
    for span in spans {
        assert_eq!(span["allocations"], Value::Null);
        assert_eq!(span["self_allocations"], Value::Null);
    }
}
