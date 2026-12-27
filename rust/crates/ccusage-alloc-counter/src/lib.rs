//! A [`GlobalAlloc`] wrapper that forwards every call to an inner allocator and
//! counts the calls made on the calling thread.
//!
//! [`CountingAlloc`] holds the only `unsafe` code; [`thread_snapshot`] reads
//! the counters through a safe API.
//!
//! # Invariants
//!
//! - **Forwarding.** Every [`GlobalAlloc`] method passes its arguments to the
//!   inner allocator unchanged and returns the inner result unchanged, so the
//!   wrapper keeps the inner allocator's contract and memory behavior.
//! - **No allocation in the hook.** The counters are a `const`-initialized
//!   `thread_local!` [`Cell`] of a `Copy` type without a destructor. With
//!   native thread-local storage, available on every target ccusage ships,
//!   such a thread-local needs neither lazy initialization nor destructor
//!   registration, so reading or updating it never calls the allocator.
//! - **No unwinding.** Counter updates use saturating arithmetic and
//!   [`LocalKey::try_with`](std::thread::LocalKey::try_with), whose error is
//!   ignored instead of turned into a panic.
//! - **Reentrancy.** No borrow, guard, or lock spans the inner call: counters
//!   are updated after the inner allocator returns with one `Cell` get and
//!   set, and `dealloc` touches no counter. An inner allocator that re-enters
//!   the global allocator therefore sees and updates consistent counters.
//! - **Thread teardown.** The counters have no destructor, so allocations made
//!   from other thread-locals' destructors are still counted. If a platform
//!   ever reports the thread-local as unavailable, the call is forwarded and
//!   simply not counted.

mod stats;

use std::{
    alloc::{GlobalAlloc, Layout},
    cell::Cell,
};

pub use stats::Stats;

thread_local! {
    static COUNTERS: Cell<Stats> = const { Cell::new(Stats::ZERO) };
}

/// Returns the calling thread's allocator counters.
///
/// Subtract snapshots from the same thread to measure its work. Counters
/// saturate at `u64::MAX`.
#[inline]
pub fn thread_snapshot() -> Stats {
    COUNTERS.try_with(Cell::get).unwrap_or(Stats::ZERO)
}

#[inline]
fn record(previous: Option<u64>, size: u64) {
    let _ = COUNTERS.try_with(|counters| {
        let mut stats = counters.get();
        stats.record(previous, size);
        counters.set(stats);
    });
}

#[inline]
fn bytes(size: usize) -> u64 {
    u64::try_from(size).unwrap_or(u64::MAX)
}

/// A global allocator that forwards to `A` and counts calls per thread.
pub struct CountingAlloc<A> {
    inner: A,
}

impl<A> CountingAlloc<A> {
    /// Wraps `inner`, which keeps serving every allocation.
    pub const fn new(inner: A) -> Self {
        Self { inner }
    }
}

#[expect(
    unsafe_code,
    reason = "implements GlobalAlloc, whose methods are unsafe to implement and to call"
)]
// SAFETY: Every method forwards its arguments unchanged to `inner`, which upholds the `GlobalAlloc` contract, and returns `inner`'s result unchanged. The counter updates around those calls do not allocate, unwind, or touch the memory being managed.
unsafe impl<A: GlobalAlloc> GlobalAlloc for CountingAlloc<A> {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: The caller upholds `alloc`'s contract for `layout`, which is passed through unchanged.
        let pointer = unsafe { self.inner.alloc(layout) };
        if !pointer.is_null() {
            record(None, bytes(layout.size()));
        }
        pointer
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: The caller upholds `alloc_zeroed`'s contract for `layout`, which is passed through unchanged.
        let pointer = unsafe { self.inner.alloc_zeroed(layout) };
        if !pointer.is_null() {
            record(None, bytes(layout.size()));
        }
        pointer
    }

    #[inline]
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: The caller guarantees `pointer` came from this allocator, which got it from `inner`, with `layout`; both pass through unchanged.
        unsafe { self.inner.dealloc(pointer, layout) };
    }

    #[inline]
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: The caller guarantees `pointer` came from this allocator, which got it from `inner`, with `layout`, and that `new_size` is valid for it; all three pass through unchanged.
        let reallocated = unsafe { self.inner.realloc(pointer, layout, new_size) };
        if !reallocated.is_null() {
            record(Some(bytes(layout.size())), bytes(new_size));
        }
        reallocated
    }
}

#[cfg(test)]
#[expect(unsafe_code, reason = "exercises the GlobalAlloc contract directly")]
mod tests;
