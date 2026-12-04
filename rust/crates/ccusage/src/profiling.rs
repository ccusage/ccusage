use ccusage_cli::environment::Environment;
use ccusage_core::profiler::{AllocationSource, AllocationTotals};

pub(crate) fn start() {
    if let Some(report) = Environment::current().var_os("CCUSAGE_PROFILE") {
        ccusage_core::profiler::start(
            report.into(),
            Some(AllocationSource {
                allocator: "system",
                read: allocation_totals,
            }),
        );
    }
}

fn allocation_totals() -> AllocationTotals {
    let stats = stats_alloc::INSTRUMENTED_SYSTEM.stats();
    AllocationTotals {
        calls: u64::try_from(stats.allocations + stats.reallocations).unwrap_or(u64::MAX),
        bytes: u64::try_from(stats.bytes_allocated).unwrap_or(u64::MAX),
    }
}
