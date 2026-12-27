use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Condvar, Mutex, PoisonError},
    thread,
};

use crate::{
    ReadWorkers,
    parallel::{grouped_workers, wake_path_reader},
    plan_reads,
};

const PLAIN_PATH_BACKLOG: usize = 1024;

#[derive(Clone, Copy)]
enum ReadWorkload {
    PlainPaths(usize),
    GroupedFiles,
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
    read_discovered_paths_with_limit(single_thread, usize::MAX, discover, read)
}

/// Limits background readers while discovery runs. A zero limit or
/// single-threaded run visits every path on the calling thread.
pub fn read_discovered_paths_with_limit<T: Send>(
    single_thread: bool,
    limit: usize,
    mut discover: impl FnMut(&mut dyn FnMut(PathBuf)),
    read: impl Fn(&PathBuf) -> T + Sync,
) -> Vec<(PathBuf, T)> {
    collect_discovered(
        single_thread,
        ReadWorkload::PlainPaths(limit),
        &mut |emit| discover(&mut |path| emit(0, path)),
        |file| {
            let result = read(&file.path);
            (file.path, result)
        },
    )
}

/// Reads files as discovery yields them. Parallel results have no ordering guarantee.
pub fn read_discovered_files<T: Send>(
    single_thread: bool,
    discover: &mut DiscoverFiles<'_>,
    read: impl Fn(&DiscoveredFile) -> T + Sync,
) -> Vec<(DiscoveredFile, T)> {
    collect_discovered(
        single_thread,
        ReadWorkload::GroupedFiles,
        discover,
        |file| {
            let result = read(&file);
            (file, result)
        },
    )
}

fn collect_discovered<T: Send>(
    single_thread: bool,
    workload: ReadWorkload,
    discover: &mut DiscoverFiles<'_>,
    read: impl Fn(DiscoveredFile) -> T + Sync,
) -> Vec<T> {
    let available = if single_thread {
        0
    } else {
        thread::available_parallelism().map_or(1, usize::from)
    };
    let count = match workload {
        ReadWorkload::PlainPaths(limit) => available.min(limit),
        ReadWorkload::GroupedFiles => grouped_workers(available),
    };
    let Some(readers) = plan_reads(single_thread, count, None) else {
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
    read_discovered_in_parallel(readers, workload, discover, &consume);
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

#[inline(never)]
fn read_discovered_in_parallel(
    mut readers: ReadWorkers,
    workload: ReadWorkload,
    discover: &mut DiscoverFiles<'_>,
    consume: &ConsumeFiles<'_>,
) {
    let workers = readers.count();
    let queue = &WorkQueue::new(workload, workers);
    thread::scope(|scope| {
        let _producer = QueueLifetime {
            queue,
            producer: true,
        };
        index_discovered(discover, &mut |file| {
            if let Some(slot) = readers.take_slot() {
                slot.spawn(scope, || {
                    let _worker = QueueLifetime {
                        queue,
                        producer: false,
                    };
                    consume(&mut std::iter::from_fn(|| queue.pop()));
                });
            }
            queue.push(file, workers - readers.count());
        });
    });
}

struct WorkQueue {
    workload: ReadWorkload,
    capacity: usize,
    state: Mutex<QueueState>,
    readable: Condvar,
    writable: Condvar,
}

struct QueueState {
    pending: VecDeque<DiscoveredFile>,
    closed: bool,
    waiting_readers: usize,
}

impl WorkQueue {
    fn new(workload: ReadWorkload, workers: usize) -> Self {
        let capacity = match workload {
            ReadWorkload::PlainPaths(_) => PLAIN_PATH_BACKLOG,
            ReadWorkload::GroupedFiles => workers,
        };
        Self {
            workload,
            capacity,
            state: Mutex::new(QueueState {
                pending: VecDeque::with_capacity(workers.min(capacity)),
                closed: false,
                waiting_readers: 0,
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
                state.pending.len() == self.capacity && !state.closed
            })
            .unwrap_or_else(PoisonError::into_inner);
        if !state.closed {
            state.pending.push_back(file);
            let wake_reader = match self.workload {
                ReadWorkload::PlainPaths(_) => {
                    wake_path_reader(spawned, state.waiting_readers, state.pending.len())
                }
                ReadWorkload::GroupedFiles => state.waiting_readers != 0,
            };
            drop(state);
            if wake_reader {
                self.readable.notify_one();
            }
        }
    }

    fn pop(&self) -> Option<DiscoveredFile> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.pending.is_empty() && !state.closed {
            state.waiting_readers += 1;
            state = self
                .readable
                .wait_while(state, |state| state.pending.is_empty() && !state.closed)
                .unwrap_or_else(PoisonError::into_inner);
            state.waiting_readers -= 1;
        }
        let wake_producer = state.pending.len() == self.capacity;
        let file = state.pending.pop_front();
        drop(state);
        if wake_producer {
            self.writable.notify_one();
        }
        file
    }

    fn close(&self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .closed = true;
        self.readable.notify_all();
        self.writable.notify_all();
    }
}

struct QueueLifetime<'a> {
    queue: &'a WorkQueue,
    producer: bool,
}

impl Drop for QueueLifetime<'_> {
    fn drop(&mut self) {
        if self.producer || thread::panicking() {
            self.queue.close();
        }
    }
}

#[cfg(test)]
mod tests;
