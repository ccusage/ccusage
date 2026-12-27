use ccusage_alloc_counter::CountingAlloc;
use ccusage_cli::environment::Environment;
use ccusage_core::profiler::{AllocationSource, AllocationTotals};

#[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "musl")))]
mod base {
    pub(super) type Allocator = mimalloc::MiMalloc;
    pub(super) const ALLOCATOR: Allocator = mimalloc::MiMalloc;
    pub(super) const NAME: &str = "mimalloc";
}

#[cfg(not(any(target_os = "macos", all(target_os = "linux", target_env = "musl"))))]
mod base {
    pub(super) type Allocator = std::alloc::System;
    pub(super) const ALLOCATOR: Allocator = std::alloc::System;
    pub(super) const NAME: &str = "system";
}

// NOTE(2026-12-04): Profiling builds wrap the same allocator release builds install instead of switching to the system allocator. Allocation counts and timings would otherwise describe a different allocator than the one users run.
#[global_allocator]
static GLOBAL_ALLOCATOR: CountingAlloc<base::Allocator> = CountingAlloc::new(base::ALLOCATOR);

pub(crate) fn start() {
    if let Some(report) = Environment::current()
        .var_os("CCUSAGE_PROFILE")
        .filter(|path| !path.is_empty())
    {
        ccusage_core::profiler::start(
            report.into(),
            Some(AllocationSource {
                allocator: base::NAME,
                read: allocation_totals,
            }),
        );
    }
}

fn allocation_totals() -> AllocationTotals {
    let stats = ccusage_alloc_counter::thread_snapshot();
    AllocationTotals {
        calls: stats.allocations.saturating_add(stats.reallocations),
        bytes: stats.bytes_allocated,
    }
}
