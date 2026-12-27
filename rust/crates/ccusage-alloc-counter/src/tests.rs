use std::{
    alloc::System,
    cell::Cell,
    hint::{black_box, spin_loop},
    ptr,
    sync::atomic::{AtomicU8, AtomicU64, Ordering},
    thread,
};

use super::*;

#[global_allocator]
static ALLOCATOR: CountingAlloc<System> = CountingAlloc::new(System);

fn since(after: Stats, before: Stats) -> Stats {
    Stats {
        allocations: after.allocations - before.allocations,
        reallocations: after.reallocations - before.reallocations,
        bytes_allocated: after.bytes_allocated - before.bytes_allocated,
    }
}

#[test]
fn counts_allocations_but_not_deallocations_on_this_thread() {
    let before = thread_snapshot();
    let buffer = black_box(Vec::<u8>::with_capacity(64));
    let allocated = thread_snapshot();
    drop(buffer);
    let freed = thread_snapshot();

    assert_eq!(
        since(allocated, before),
        Stats {
            allocations: 1,
            bytes_allocated: 64,
            ..Stats::ZERO
        }
    );
    assert_eq!(freed, allocated);
}

#[test]
fn counts_zeroed_allocations_as_allocations() {
    let before = thread_snapshot();
    let buffer = black_box(vec![0_u8; 32]);
    let after = thread_snapshot();
    drop(buffer);

    assert_eq!(since(after, before).allocations, 1);
    assert_eq!(since(after, before).bytes_allocated, 32);
}

#[test]
fn counts_reallocations_and_only_their_growth_as_bytes() {
    let mut buffer = black_box(Vec::<u8>::with_capacity(16));
    let before = thread_snapshot();
    buffer.reserve_exact(64);
    let grown = thread_snapshot();
    buffer.shrink_to(8);
    let shrunk = thread_snapshot();
    drop(buffer);

    assert_eq!(
        since(grown, before),
        Stats {
            reallocations: 1,
            bytes_allocated: 48,
            ..Stats::ZERO
        }
    );
    assert_eq!(
        since(shrunk, grown),
        Stats {
            reallocations: 1,
            ..Stats::ZERO
        }
    );
}

struct Recording {
    returned: Cell<*mut u8>,
    released: Cell<*mut u8>,
    layout: Cell<Option<Layout>>,
    new_size: Cell<usize>,
}

impl Recording {
    const fn new() -> Self {
        Self {
            returned: Cell::new(ptr::null_mut()),
            released: Cell::new(ptr::null_mut()),
            layout: Cell::new(None),
            new_size: Cell::new(0),
        }
    }
}

// SAFETY: Every method forwards to `System` unchanged and only records its arguments and result in `Cell`s.
unsafe impl GlobalAlloc for Recording {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: The caller upholds `alloc`'s contract for `layout`.
        let pointer = unsafe { System.alloc(layout) };
        self.layout.set(Some(layout));
        self.returned.set(pointer);
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: The caller upholds `alloc_zeroed`'s contract for `layout`.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        self.layout.set(Some(layout));
        self.returned.set(pointer);
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        self.layout.set(Some(layout));
        self.released.set(pointer);
        // SAFETY: The caller guarantees `pointer` came from `System` with `layout`.
        unsafe { System.dealloc(pointer, layout) };
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        self.layout.set(Some(layout));
        self.released.set(pointer);
        self.new_size.set(new_size);
        // SAFETY: The caller guarantees `pointer` came from `System` with `layout` and that `new_size` is valid for it.
        let reallocated = unsafe { System.realloc(pointer, layout, new_size) };
        self.returned.set(reallocated);
        reallocated
    }
}

#[test]
fn forwards_arguments_and_results_to_the_inner_allocator() {
    let allocator = CountingAlloc::new(Recording::new());
    let layout = Layout::from_size_align(24, 8).unwrap();

    // SAFETY: `layout` has a non-zero size.
    let block = unsafe { allocator.alloc(layout) };
    assert!(!block.is_null());
    assert_eq!(block, allocator.inner.returned.get());
    assert_eq!(allocator.inner.layout.get(), Some(layout));
    // SAFETY: `block` holds `layout.size()` writable bytes.
    unsafe { block.write_bytes(0xA5, layout.size()) };

    // SAFETY: `block` came from `allocator` with `layout`, and 48 is a valid size for its alignment.
    let grown = unsafe { allocator.realloc(block, layout, 48) };
    assert!(!grown.is_null());
    assert_eq!(grown, allocator.inner.returned.get());
    assert_eq!(block, allocator.inner.released.get());
    assert_eq!(allocator.inner.new_size.get(), 48);
    let grown_layout = Layout::from_size_align(48, 8).unwrap();
    // SAFETY: `realloc` kept the first `layout.size()` bytes of the block.
    let kept = unsafe { std::slice::from_raw_parts(grown, layout.size()) };
    assert!(kept.iter().all(|byte| *byte == 0xA5));

    // SAFETY: `grown` came from `allocator` with `grown_layout`.
    unsafe { allocator.dealloc(grown, grown_layout) };
    assert_eq!(grown, allocator.inner.released.get());
    assert_eq!(allocator.inner.layout.get(), Some(grown_layout));

    // SAFETY: `layout` has a non-zero size.
    let zeroed = unsafe { allocator.alloc_zeroed(layout) };
    assert!(!zeroed.is_null());
    assert_eq!(zeroed, allocator.inner.returned.get());
    // SAFETY: `alloc_zeroed` returned `layout.size()` initialized bytes.
    let bytes = unsafe { std::slice::from_raw_parts(zeroed, layout.size()) };
    assert!(bytes.iter().all(|byte| *byte == 0));
    // SAFETY: `zeroed` came from `allocator` with `layout`.
    unsafe { allocator.dealloc(zeroed, layout) };
}

struct Exhausted;

// SAFETY: `alloc` always reports failure with a null pointer, and `dealloc` is never reached because no block is ever handed out.
unsafe impl GlobalAlloc for Exhausted {
    unsafe fn alloc(&self, _layout: Layout) -> *mut u8 {
        ptr::null_mut()
    }

    unsafe fn dealloc(&self, _pointer: *mut u8, _layout: Layout) {}
}

#[test]
fn returns_failures_unchanged_without_counting_them() {
    let allocator = CountingAlloc::new(Exhausted);
    let layout = Layout::from_size_align(16, 8).unwrap();
    let before = thread_snapshot();

    // SAFETY: `layout` has a non-zero size.
    let block = unsafe { allocator.alloc(layout) };
    // SAFETY: `layout` has a non-zero size.
    let zeroed = unsafe { allocator.alloc_zeroed(layout) };
    let after = thread_snapshot();

    assert!(block.is_null());
    assert!(zeroed.is_null());
    assert_eq!(after, before);
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the crate has no fixture environment to carry into the worker"
)]
fn allocations_on_another_thread_stay_out_of_this_threads_counters() {
    static STEP: AtomicU8 = AtomicU8::new(0);
    static WORKER_ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
    let worker = thread::spawn(|| {
        while STEP.load(Ordering::Acquire) != 1 {
            spin_loop();
        }
        let before = thread_snapshot();
        for size in 1..=1_000 {
            drop(black_box(vec![1_u8; size]));
        }
        let after = thread_snapshot();
        WORKER_ALLOCATIONS.store(after.allocations - before.allocations, Ordering::Relaxed);
        STEP.store(2, Ordering::Release);
    });

    let before = thread_snapshot();
    STEP.store(1, Ordering::Release);
    while STEP.load(Ordering::Acquire) != 2 {
        spin_loop();
    }
    let after = thread_snapshot();
    worker.join().unwrap();

    assert_eq!(after, before);
    assert_eq!(WORKER_ALLOCATIONS.load(Ordering::Relaxed), 1_000);
}

struct AllocatesOnDrop;

static TEARDOWN_ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

impl Drop for AllocatesOnDrop {
    fn drop(&mut self) {
        let before = thread_snapshot();
        drop(black_box(Box::new([7_u8; 128])));
        let after = thread_snapshot();
        TEARDOWN_ALLOCATIONS.store(after.allocations - before.allocations, Ordering::Relaxed);
    }
}

thread_local! {
    static ALLOCATES_ON_DROP: AllocatesOnDrop = const { AllocatesOnDrop };
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the crate has no fixture environment to carry into the worker"
)]
fn counts_allocations_from_thread_local_destructors_without_panicking() {
    thread::spawn(|| ALLOCATES_ON_DROP.with(|_| ()))
        .join()
        .unwrap();

    assert_eq!(TEARDOWN_ALLOCATIONS.load(Ordering::Relaxed), 1);
}
