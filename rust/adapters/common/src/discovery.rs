use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use crate::{
    ReadWorkers,
    latency::{DriveProbe, FILES_BEFORE_DRIVE_READERS, windows_drive_readers},
    parallel::{grouped_workers, wake_path_reader},
    plan_reads,
};

const PLAIN_PATH_BACKLOG: usize = 1024;

/// A one-way hint scoped to two sources of a single report.
/// Readers never wait for the other source.
#[derive(Debug, Default)]
pub struct ReadOverlap {
    released: AtomicBool,
}

impl ReadOverlap {
    const MIN_CORES: usize = 24;

    pub fn grouped(&self) -> GroupedRead<'_> {
        GroupedRead(self)
    }

    fn release(&self) {
        self.released.store(true, Ordering::Relaxed);
    }

    fn holds_back(&self, workers: usize, spawned: usize) -> bool {
        // NOTE(2026-12-27): Smaller pools left cores idle in mixed reports. Keep both pools unrestricted there.
        workers >= Self::MIN_CORES
            && spawned >= workers - grouped_workers(workers)
            && !self.released.load(Ordering::Relaxed)
    }
}

/// Releases the other pool even when setup fails before discovery starts.
#[must_use]
pub struct GroupedRead<'a>(&'a ReadOverlap);

impl Drop for GroupedRead<'_> {
    fn drop(&mut self) {
        self.0.release();
    }
}

#[derive(Clone, Copy)]
enum ReadWorkload<'a> {
    PlainPaths(usize),
    GroupedFiles(&'a dyn Fn(usize, &Path) -> Option<u64>),
}

pub struct DiscoveredFile {
    pub group: usize,
    pub index: usize,
    pub path: PathBuf,
}

pub type DiscoverFiles<'a> = dyn FnMut(&mut dyn FnMut(usize, PathBuf)) + 'a;

pub fn read_discovered_paths<T: Send>(
    single_thread: bool,
    discover: impl FnMut(&mut dyn FnMut(PathBuf)),
    read: impl Fn(&PathBuf) -> T + Sync,
) -> Vec<(PathBuf, T)> {
    read_shared_paths(single_thread, None, discover, read)
}

/// Shares the available cores with a concurrent grouped scan in the same report.
pub fn read_shared_paths<T: Send>(
    single_thread: bool,
    overlap: Option<&ReadOverlap>,
    discover: impl FnMut(&mut dyn FnMut(PathBuf)),
    read: impl Fn(&PathBuf) -> T + Sync,
) -> Vec<(PathBuf, T)> {
    read_paths(single_thread, usize::MAX, overlap, discover, read)
}

/// Limits background readers while discovery runs. A zero limit or
/// single-threaded run visits every path on the calling thread.
pub fn read_discovered_paths_with_limit<T: Send>(
    single_thread: bool,
    limit: usize,
    discover: impl FnMut(&mut dyn FnMut(PathBuf)),
    read: impl Fn(&PathBuf) -> T + Sync,
) -> Vec<(PathBuf, T)> {
    read_paths(single_thread, limit, None, discover, read)
}

fn read_paths<T: Send>(
    single_thread: bool,
    limit: usize,
    overlap: Option<&ReadOverlap>,
    mut discover: impl FnMut(&mut dyn FnMut(PathBuf)),
    read: impl Fn(&PathBuf) -> T + Sync,
) -> Vec<(PathBuf, T)> {
    collect_discovered(
        single_thread,
        ReadWorkload::PlainPaths(limit),
        overlap,
        &mut |emit| discover(&mut |path| emit(0, path)),
        |file| {
            let result = read(&file.path);
            (file.path, result)
        },
    )
}

/// Parallel readers take queued files with a cost estimate first, highest cost first.
/// Serial reads keep discovery order without estimating costs.
pub fn read_discovered_files<T: Send>(
    single_thread: bool,
    grouped: Option<GroupedRead<'_>>,
    discover: &mut DiscoverFiles<'_>,
    cost: impl Fn(usize, &Path) -> Option<u64>,
    read: impl Fn(&DiscoveredFile) -> T + Sync,
) -> Vec<(DiscoveredFile, T)> {
    collect_discovered(
        single_thread,
        ReadWorkload::GroupedFiles(&cost),
        grouped.as_ref().map(|guard| guard.0),
        discover,
        |file| {
            let result = read(&file);
            (file, result)
        },
    )
}

fn collect_discovered<T: Send>(
    single_thread: bool,
    workload: ReadWorkload<'_>,
    overlap: Option<&ReadOverlap>,
    discover: &mut DiscoverFiles<'_>,
    read: impl Fn(DiscoveredFile) -> T + Sync,
) -> Vec<T> {
    let available = if single_thread {
        0
    } else {
        thread::available_parallelism().map_or(1, usize::from)
    };
    let overlap = overlap.filter(|_| available >= ReadOverlap::MIN_CORES);
    let count = match workload {
        ReadWorkload::PlainPaths(limit) => available.min(limit),
        ReadWorkload::GroupedFiles(_) => grouped_workers(available),
    };
    let drive = DriveProbe::new();
    let pool = ReaderPool::new(workload, count, available, &drive);
    let Some(readers) = plan_reads(single_thread, pool.native.max(pool.windows_drive), None) else {
        let mut results = Vec::new();
        index_discovered(discover, &mut |file| results.push(read(file)));
        return results;
    };

    let batches = Mutex::new(Vec::new());
    let consume = |files: &mut dyn Iterator<Item = DiscoveredFile>| {
        let results = files.map(&read).collect::<Vec<_>>();
        batches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(results);
    };
    read_discovered_in_parallel(readers, pool, drive, workload, overlap, discover, &consume);
    let batches = batches.into_inner().unwrap_or_else(PoisonError::into_inner);
    let mut results = Vec::with_capacity(batches.iter().map(Vec::len).sum());
    for batch in batches {
        results.extend(batch);
    }
    results
}

fn index_discovered(discover: &mut DiscoverFiles<'_>, emit: &mut dyn FnMut(DiscoveredFile)) {
    let mut index = 0;
    discover(&mut |group, path| {
        emit(DiscoveredFile { group, index, path });
        index += 1;
    });
}

type ConsumeFiles<'a> = dyn Fn(&mut dyn Iterator<Item = DiscoveredFile>) + Sync + 'a;

#[derive(Clone, Copy)]
struct ReaderPool {
    native: usize,
    windows_drive: usize,
}

impl ReaderPool {
    fn new(workload: ReadWorkload<'_>, native: usize, cores: usize, drive: &DriveProbe) -> Self {
        let limit = match workload {
            ReadWorkload::PlainPaths(limit) => limit,
            ReadWorkload::GroupedFiles(_) => usize::MAX,
        };
        let windows_drive = if native > 0 && drive.is_possible() {
            windows_drive_readers(cores).min(limit)
        } else {
            native
        };
        Self {
            native,
            windows_drive,
        }
    }
}

#[inline(never)]
fn read_discovered_in_parallel(
    mut readers: ReadWorkers,
    pool: ReaderPool,
    mut drive: DriveProbe,
    workload: ReadWorkload<'_>,
    overlap: Option<&ReadOverlap>,
    discover: &mut DiscoverFiles<'_>,
    consume: &ConsumeFiles<'_>,
) {
    let planned = readers.count();
    let workers = pool.native;
    let mut allowed = pool.native;
    let mut on_drive = false;
    let queue = &WorkQueue::new(workload, workers);
    let mut compressed = 0;
    thread::scope(|scope| {
        let _producer = QueueLifetime {
            queue,
            producer: true,
        };
        index_discovered(discover, &mut |file| {
            if drive.first_on_windows_drive(&file.path) {
                on_drive = true;
                if pool.windows_drive < allowed {
                    allowed = pool.windows_drive;
                    queue.retire((planned - readers.count()).saturating_sub(allowed));
                }
            }
            if on_drive && file.index >= FILES_BEFORE_DRIVE_READERS {
                allowed = pool.windows_drive;
            }
            let hold = overlap.is_some_and(|overlap| match workload {
                ReadWorkload::PlainPaths(_) => {
                    overlap.holds_back(workers, planned - readers.count())
                }
                ReadWorkload::GroupedFiles(_) => {
                    // NOTE(2026-12-27): With plain files two full pools run faster. Sample one file per reader plus one queue before lifting the cap.
                    let sample = workers.saturating_mul(2);
                    if file.index < sample {
                        compressed +=
                            usize::from(file.path.extension().is_some_and(|ext| ext == "zst"));
                        if file.index + 1 == sample && compressed < workers {
                            overlap.release();
                        }
                    }
                    false
                }
            });
            if !hold
                && planned - readers.count() < allowed
                && let Some(slot) = readers.take_slot()
            {
                slot.spawn(scope, || {
                    let _worker = QueueLifetime {
                        queue,
                        producer: false,
                    };
                    consume(&mut std::iter::from_fn(|| queue.pop()));
                });
            }
            queue.push(file, (planned - readers.count()).min(allowed));
        });
        if let ReadWorkload::GroupedFiles(cost) = workload {
            queue.promote_large(cost);
        }
    });
}

struct WorkQueue {
    capacity: Option<usize>,
    state: Mutex<QueueState>,
    readable: Condvar,
    writable: Condvar,
}

struct QueueState {
    large: VecDeque<(u64, DiscoveredFile)>,
    pending: VecDeque<DiscoveredFile>,
    closed: bool,
    waiting_readers: usize,
    retiring: usize,
}

impl WorkQueue {
    fn new(workload: ReadWorkload<'_>, workers: usize) -> Self {
        // NOTE(2026-12-28): Grouped discovery must run ahead of the readers. A large file found while discovery waits for them starts late and finishes alone.
        let capacity = match workload {
            ReadWorkload::PlainPaths(_) => Some(PLAIN_PATH_BACKLOG),
            ReadWorkload::GroupedFiles(_) => None,
        };
        Self {
            capacity,
            state: Mutex::new(QueueState {
                large: VecDeque::new(),
                pending: VecDeque::with_capacity(workers.min(PLAIN_PATH_BACKLOG)),
                closed: false,
                waiting_readers: 0,
                retiring: 0,
            }),
            readable: Condvar::new(),
            writable: Condvar::new(),
        }
    }

    fn push(&self, file: DiscoveredFile, spawned: usize) {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let mut state = self
            .writable
            .wait_while(state, |state| {
                self.capacity == Some(state.pending.len()) && !state.closed
            })
            .unwrap_or_else(PoisonError::into_inner);
        if !state.closed {
            state.pending.push_back(file);
            let wake_reader = match self.capacity {
                Some(_) => wake_path_reader(spawned, state.waiting_readers, state.pending.len()),
                None => state.waiting_readers != 0,
            };
            drop(state);
            if wake_reader {
                self.readable.notify_one();
            }
        }
    }

    // NOTE(2027-01-02): The next `readers` calls to `pop` end their reader. Lowering the spawn cap alone keeps the readers already started.
    fn retire(&self, readers: usize) {
        if readers > 0 {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.retiring += readers;
            drop(state);
            self.readable.notify_all();
        }
    }

    fn pop(&self) -> Option<DiscoveredFile> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.retiring == 0 && state.is_empty() && !state.closed {
            state.waiting_readers += 1;
            state = self
                .readable
                .wait_while(state, |state| {
                    state.retiring == 0 && state.is_empty() && !state.closed
                })
                .unwrap_or_else(PoisonError::into_inner);
            state.waiting_readers -= 1;
        }
        if state.retiring > 0 {
            state.retiring -= 1;
            let queued = !state.is_empty();
            drop(state);
            // NOTE(2027-01-02): Pass the wakeup on. This reader may have taken the one meant for a reader that stays.
            if queued {
                self.readable.notify_one();
            }
            return None;
        }
        let wake_producer = self.capacity == Some(state.pending.len());
        let file = match state.large.pop_front() {
            Some((_, file)) => Some(file),
            None => state.pending.pop_front(),
        };
        drop(state);
        if wake_producer {
            self.writable.notify_one();
        }
        file
    }

    // NOTE(2026-12-28, #2945): A size lookup can take tens of milliseconds on a network or WSL mount. Ask only about files still queued, outside the lock, so readers never wait for one.
    fn promote_large(&self, cost: impl Fn(usize, &Path) -> Option<u64>) {
        let lock = || self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let mut below = usize::MAX;
        let mut path = PathBuf::new();
        loop {
            let (index, group) = {
                let state = lock();
                let unseen = state.pending.partition_point(|file| file.index < below);
                match unseen.checked_sub(1) {
                    Some(last) if !state.closed => {
                        let file = &state.pending[last];
                        path.clone_from(&file.path);
                        (file.index, file.group)
                    }
                    _ => return,
                }
            };
            below = index;
            let Some(cost) = cost(group, &path) else {
                continue;
            };
            let mut state = lock();
            if let Ok(position) = state
                .pending
                .binary_search_by_key(&index, |file| file.index)
                && let Some(file) = state.pending.remove(position)
            {
                let position = state.large.partition_point(|(queued, _)| *queued >= cost);
                state.large.insert(position, (cost, file));
            }
        }
    }

    fn close(&self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .closed = true;
        self.wake_all();
    }

    fn abandon(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.closed = true;
        state.large.clear();
        state.pending.clear();
        drop(state);
        self.wake_all();
    }

    fn wake_all(&self) {
        self.readable.notify_all();
        self.writable.notify_all();
    }
}

impl QueueState {
    fn is_empty(&self) -> bool {
        self.large.is_empty() && self.pending.is_empty()
    }
}

struct QueueLifetime<'a> {
    queue: &'a WorkQueue,
    producer: bool,
}

impl Drop for QueueLifetime<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            self.queue.abandon();
        } else if self.producer {
            self.queue.close();
        }
    }
}

#[cfg(test)]
mod tests;
