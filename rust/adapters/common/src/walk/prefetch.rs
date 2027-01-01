use std::{
    collections::VecDeque,
    fs,
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
    thread,
};

use ccusage_core::{Diagnostics, Skip, fast::FxHashMap, parallel::spawn_scoped_worker};

use super::{DirListing, list_directory};

type Entries = Vec<(PathBuf, fs::FileType)>;

const MAX_WALK_THREADS: usize = 64;
const MAX_LISTINGS_AHEAD: usize = 256;

// NOTE(2026-12-09): Workers only list ahead, and skips are recorded when the walk takes a listing in its serial order. A prefetched directory the walk never reaches, after a break or a seen symlink target, must leave no files or diagnostics.
pub(super) fn with_prefetched_listings(
    threads: usize,
    walk: impl FnOnce(&mut PrefetchedListing<'_>) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let shared = &Shared::default();
    thread::scope(|scope| {
        let _close = CloseOnDrop(shared);
        for _ in 1..threads.min(MAX_WALK_THREADS) {
            spawn_scoped_worker(scope, || {
                let _close = CloseOnPanic(shared);
                shared.work();
            });
        }
        walk(&mut PrefetchedListing { shared })
    })
}

pub(super) struct PrefetchedListing<'a> {
    shared: &'a Shared,
}

impl DirListing for PrefetchedListing<'_> {
    fn entries(&mut self, dir: &Path, diagnostics: &Diagnostics) -> Entries {
        let Listing { entries, skips } = self.shared.take(dir);
        for skip in skips {
            diagnostics.record(skip);
        }
        entries
    }
}

struct Listing {
    entries: Entries,
    skips: Vec<Skip>,
}

fn list(dir: &Path) -> Listing {
    let mut skips = Vec::new();
    let entries = list_directory(dir, |skip| skips.push(skip));
    Listing { entries, skips }
}

enum Slot {
    Queued,
    Listing,
    Listed(Listing),
}

#[derive(Default)]
struct State {
    pending: VecDeque<PathBuf>,
    slots: FxHashMap<PathBuf, Slot>,
    ahead: usize,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    queued: Condvar,
    listed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn work(&self) {
        let mut state = self.lock();
        loop {
            state = self
                .queued
                .wait_while(state, |state| {
                    !state.closed && (state.pending.is_empty() || state.ahead >= MAX_LISTINGS_AHEAD)
                })
                .unwrap_or_else(PoisonError::into_inner);
            if state.closed {
                return;
            }
            let Some(dir) = state.pending.pop_front() else {
                continue;
            };
            let Some(slot @ Slot::Queued) = state.slots.get_mut(&dir) else {
                continue;
            };
            *slot = Slot::Listing;
            state.ahead += 1;
            drop(state);
            let listing = list(&dir);
            state = self.lock();
            self.queue_subdirectories(&mut state, &listing.entries);
            state.slots.insert(dir, Slot::Listed(listing));
            self.listed.notify_all();
        }
    }

    fn take(&self, dir: &Path) -> Listing {
        let mut state = self.lock();
        loop {
            match state.slots.remove(dir) {
                Some(Slot::Listed(listing)) => {
                    state.ahead -= 1;
                    self.queued.notify_one();
                    return listing;
                }
                Some(Slot::Listing) if !state.closed => {
                    state.slots.insert(dir.to_path_buf(), Slot::Listing);
                    state = self
                        .listed
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                _ => {
                    drop(state);
                    let listing = list(dir);
                    self.queue_subdirectories(&mut self.lock(), &listing.entries);
                    return listing;
                }
            }
        }
    }

    fn queue_subdirectories(&self, state: &mut State, entries: &Entries) {
        if state.closed {
            return;
        }
        let mut queued = 0;
        // NOTE(2027-01-01, #2811): The walk is depth-first. Queue the newest subdirectories first, in entry order, so the capped listings are the ones it takes next.
        for (path, file_type) in entries.iter().rev() {
            if file_type.is_dir() && !state.slots.contains_key(path) {
                state.slots.insert(path.clone(), Slot::Queued);
                state.pending.push_front(path.clone());
                queued += 1;
            }
        }
        match queued {
            0 => {}
            1 => self.queued.notify_one(),
            _ => self.queued.notify_all(),
        }
    }

    fn close(&self) {
        self.lock().closed = true;
        self.queued.notify_all();
        self.listed.notify_all();
    }
}

struct CloseOnDrop<'a>(&'a Shared);

impl Drop for CloseOnDrop<'_> {
    fn drop(&mut self) {
        self.0.close();
    }
}

struct CloseOnPanic<'a>(&'a Shared);

impl Drop for CloseOnPanic<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            self.0.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use ccusage_test_support::Fixture;

    use super::*;

    #[test]
    fn workers_stop_listing_ahead_until_the_walk_takes_a_listing() {
        let fixture = Fixture::new();
        for index in 0..MAX_LISTINGS_AHEAD * 2 {
            fixture.create_dir_all(format!("root/{index:04}"));
        }
        let _ = with_prefetched_listings(4, |listing| {
            let diagnostics = Diagnostics::new("test");
            let children = listing.entries(&fixture.path("root"), &diagnostics);
            let shared = listing.shared;
            while shared.lock().ahead < MAX_LISTINGS_AHEAD {
                thread::yield_now();
            }
            thread::sleep(std::time::Duration::from_millis(20));
            assert_eq!(shared.lock().ahead, MAX_LISTINGS_AHEAD);
            for (child, _) in &children {
                listing.entries(child, &diagnostics);
                assert!(shared.lock().ahead <= MAX_LISTINGS_AHEAD);
            }
            assert_eq!(shared.lock().ahead, 0);
            ControlFlow::Continue(())
        });
    }
}
