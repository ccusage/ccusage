use std::path::PathBuf;

use super::AllocationTotals;

pub struct Span;

#[inline(always)]
pub const fn span(_name: &'static str) -> Span {
    Span
}

#[inline(always)]
pub const fn count(_name: &'static str, _value: u64) {}

#[inline(always)]
pub const fn enabled() -> bool {
    false
}

pub fn start(_report: PathBuf, _allocations: Option<fn() -> AllocationTotals>) {}

pub fn finish() {}
