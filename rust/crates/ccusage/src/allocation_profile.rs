//! Process-wide allocation counters for opt-in performance profiling builds.

use std::io::Write;

use stats_alloc::Stats;

pub(crate) fn snapshot() -> Stats {
    stats_alloc::INSTRUMENTED_SYSTEM.stats()
}

pub(crate) fn write_delta(start: Stats) {
    let delta = stats_alloc::INSTRUMENTED_SYSTEM.stats() - start;
    let report = serde_json::json!({
        "allocations": delta.allocations,
        "deallocations": delta.deallocations,
        "reallocations": delta.reallocations,
        "bytes_allocated": delta.bytes_allocated,
        "bytes_deallocated": delta.bytes_deallocated,
        "bytes_reallocated": delta.bytes_reallocated,
    });
    if let Ok(mut bytes) = serde_json::to_vec(&report) {
        bytes.push(b'\n');
        if let Ok(path) = std::env::var("CCUSAGE_ALLOCATION_PROFILE") {
            let _ = std::fs::write(path, &bytes);
        } else {
            let _ = std::io::stderr().lock().write_all(&bytes);
        }
    }
}
