// NOTE(2026-12-04): The span and counter design comes from the vize profiler, MIT licensed; see profiler/LICENSE-vize. Keep that notice with this code.
#[cfg(not(feature = "profiling"))]
mod disabled;
#[cfg(feature = "profiling")]
mod enabled;

#[cfg(not(feature = "profiling"))]
pub use disabled::*;
#[cfg(feature = "profiling")]
pub use enabled::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AllocationTotals {
    pub calls: u64,
    pub bytes: u64,
}

impl AllocationTotals {
    #[must_use]
    pub const fn since(self, earlier: Self) -> Self {
        Self {
            calls: self.calls.saturating_sub(earlier.calls),
            bytes: self.bytes.saturating_sub(earlier.bytes),
        }
    }

    #[must_use]
    pub const fn plus(self, other: Self) -> Self {
        Self {
            calls: self.calls.saturating_add(other.calls),
            bytes: self.bytes.saturating_add(other.bytes),
        }
    }
}

#[cfg(feature = "profiling")]
#[macro_export]
macro_rules! profile {
    ($name:expr, $body:expr) => {{
        let _profile_span = $crate::profiler::span($name);
        $body
    }};
}

#[cfg(not(feature = "profiling"))]
#[macro_export]
macro_rules! profile {
    ($name:expr, $body:expr) => {
        $body
    };
}

#[cfg(all(test, feature = "profiling"))]
mod tests;
