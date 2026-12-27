use std::{
    path::Path,
    sync::{Mutex, PoisonError},
    thread,
};

use ccusage_core::parallel::spawn_scoped_worker;

mod readers;
pub use readers::{ReadSlot, ReadWorkers, plan_reads};
pub(crate) use readers::{grouped_workers, wake_path_reader};

impl ReadWorkers {
    /// Skips workload inspection and the CPU query for a serial scan.
    pub fn for_items(single_thread: bool, size: impl FnOnce() -> usize) -> Option<Self> {
        if single_thread {
            return None;
        }
        let items = size();
        let available = if items > 1 {
            thread::available_parallelism().map_or(1, usize::from)
        } else {
            1
        };
        plan_reads(single_thread, available, Some(items))
    }
}

impl ReadSlot {
    pub fn spawn<'scope, F, T>(
        self,
        scope: &'scope thread::Scope<'scope, '_>,
        work: F,
    ) -> thread::ScopedJoinHandle<'scope, T>
    where
        F: FnOnce() -> T + Send + 'scope,
        T: Send + 'scope,
    {
        spawn_scoped_worker(scope, work)
    }
}

fn chunk_indexes_by_size<I>(
    items: &[I],
    path: fn(&I) -> &Path,
    chunk_count: usize,
) -> Vec<Vec<usize>> {
    let mut sizes = Vec::with_capacity(items.len());
    let mut plain_bytes = Some(0_u64);
    let mut documents = true;
    for item in items {
        let path = path(item);
        let len = ccusage_core::profiler::metadata(path).ok().map(|m| m.len());
        plain_bytes = plain_bytes.and_then(|bytes| {
            let ext = path.extension()?;
            documents &= ext == "json";
            if ext == "json" || ext == "jsonl" {
                Some(bytes.saturating_add(len?))
            } else {
                None
            }
        });
        sizes.push(len.unwrap_or(1));
    }
    let count = plain_bytes.map_or(chunk_count, |bytes| {
        let count = readers::file_workers(chunk_count, sizes.len(), bytes);
        if documents {
            readers::document_workers(count, sizes.len(), bytes)
        } else {
            count
        }
    });
    if count <= 1 {
        return vec![(0..items.len()).collect()];
    }
    balance_chunks(sizes, count)
}

fn balance_chunks(sizes: Vec<u64>, chunk_count: usize) -> Vec<Vec<usize>> {
    let mut weighted_indexes = sizes.into_iter().enumerate().collect::<Vec<_>>();
    weighted_indexes.sort_unstable_by(|a, b| (b.1, a.0).cmp(&(a.1, b.0)));

    let mut chunks = vec![Vec::new(); chunk_count];
    let mut chunk_sizes = vec![0_u64; chunk_count];
    for (index, size) in weighted_indexes {
        let mut target = 0;
        for candidate in 1..chunk_sizes.len() {
            if chunk_sizes[candidate] < chunk_sizes[target] {
                target = candidate;
            }
        }
        chunks[target].push(index);
        chunk_sizes[target] = chunk_sizes[target].saturating_add(size);
    }

    chunks
        .into_iter()
        .filter(|chunk| !chunk.is_empty())
        .collect()
}

fn chunk_by_count(len: usize, workers: usize) -> Vec<Vec<usize>> {
    let chunk_size = len.div_ceil(workers);
    (0..len)
        .collect::<Vec<_>>()
        .chunks(chunk_size)
        .map(<[usize]>::to_vec)
        .collect()
}

pub fn worker_count(single_thread: bool, items: usize) -> usize {
    ReadWorkers::for_items(single_thread, || items).map_or(1, |plan| plan.count())
}

pub enum Split<I> {
    BySize(fn(&I) -> &Path),
    ByCount,
}

pub fn map_parallel<I, T, F>(items: &[I], single_thread: bool, split: Split<I>, map: F) -> Vec<T>
where
    I: Sync,
    T: Send,
    F: Fn(&I) -> T + Sync,
{
    let readers = ReadWorkers::for_items(single_thread, || items.len());
    map_parallel_with(items, readers, split, |_: &mut (), item| map(item))
}

pub(crate) fn map_parallel_with<I, T, S>(
    items: &[I],
    readers: Option<ReadWorkers>,
    split: Split<I>,
    map: impl Fn(&mut S, &I) -> T + Sync,
) -> Vec<T>
where
    I: Sync,
    T: Send,
    S: Default,
{
    let serial = || {
        let mut state = S::default();
        items.iter().map(|item| map(&mut state, item)).collect()
    };
    let Some(readers) = readers.filter(|_| !items.is_empty()) else {
        return serial();
    };
    let workers = readers.count();
    let chunks = match split {
        Split::BySize(path) => chunk_indexes_by_size(items, path, workers),
        Split::ByCount => chunk_by_count(items.len(), workers),
    };
    if chunks.len() == 1 {
        return serial();
    }
    let results = Mutex::new(Vec::with_capacity(items.len()));
    run_chunks(readers, chunks, &|chunk| {
        let mut state = S::default();
        let done = chunk
            .into_iter()
            .map(|index| (index, map(&mut state, &items[index])))
            .collect::<Vec<_>>();
        results
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(done);
    });
    let mut results = results.into_inner().unwrap_or_else(PoisonError::into_inner);
    for slot in 0..results.len() {
        while results[slot].0 != slot {
            let target = results[slot].0;
            results.swap(slot, target);
        }
    }
    results.into_iter().map(|(_, result)| result).collect()
}

fn run_chunks(
    mut readers: ReadWorkers,
    chunks: Vec<Vec<usize>>,
    work: &(dyn Fn(Vec<usize>) + Sync),
) {
    thread::scope(|scope| {
        let mut workers = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            if let Some(slot) = readers.take_slot() {
                workers.push(slot.spawn(scope, move || work(chunk)));
            } else {
                work(chunk);
            }
        }
        for worker in workers {
            worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        }
    });
}

#[cfg(test)]
mod tests;
