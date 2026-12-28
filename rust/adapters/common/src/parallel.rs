use std::{
    path::Path,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

use ccusage_core::{LoadedEntry, parallel::spawn_scoped_worker};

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
    Shared,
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
        Split::BySize(path) => Some(chunk_indexes_by_size(items, path, workers)),
        Split::ByCount => Some(chunk_by_count(items.len(), workers)),
        Split::Shared => None,
    };
    let count = chunks.as_ref().map_or(workers.min(items.len()), Vec::len);
    if count == 1 {
        return serial();
    }
    let results = Mutex::new(Vec::with_capacity(items.len()));
    let next = AtomicUsize::new(0);
    run_workers(readers, count, &|worker| {
        let mut state = S::default();
        let mut apply = |index: usize| (index, map(&mut state, &items[index]));
        let done = if let Some(chunks) = &chunks {
            chunks[worker]
                .iter()
                .copied()
                .map(apply)
                .collect::<Vec<_>>()
        } else {
            let mut done = Vec::with_capacity(items.len().div_ceil(count));
            loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= items.len() {
                    break;
                }
                done.push(apply(index));
            }
            done
        };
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

fn run_workers(mut readers: ReadWorkers, count: usize, work: &(dyn Fn(usize) + Sync)) {
    thread::scope(|scope| {
        let mut workers = Vec::with_capacity(count);
        for worker in 0..count {
            if let Some(slot) = readers.take_slot() {
                workers.push(slot.spawn(scope, move || work(worker)));
            } else {
                work(worker);
            }
        }
        for worker in workers {
            worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        }
    });
}

fn merge_sorted_entries(chunks: Vec<Vec<LoadedEntry>>) -> Vec<LoadedEntry> {
    let mut iters: Vec<_> = chunks
        .into_iter()
        .filter(|chunk| !chunk.is_empty())
        .map(Vec::into_iter)
        .collect();
    if iters.len() <= 1 {
        return iters.pop().map(Vec::from_iter).unwrap_or_default();
    }
    let mut out = Vec::with_capacity(iters.iter().map(ExactSizeIterator::len).sum());
    let mut heads: Vec<i64> = iters
        .iter()
        .map(|iter| iter.as_slice()[0].timestamp.as_millis())
        .collect();
    while !iters.is_empty() {
        let mut best_idx = 0;
        let mut best_ts = heads[0];
        for (idx, &ts) in heads.iter().enumerate().skip(1) {
            if ts < best_ts {
                best_ts = ts;
                best_idx = idx;
            }
        }
        if let Some(entry) = iters[best_idx].next() {
            out.push(entry);
        }
        if let Some(next) = iters[best_idx].as_slice().first() {
            heads[best_idx] = next.timestamp.as_millis();
        } else {
            iters.remove(best_idx);
            heads.remove(best_idx);
        }
    }
    out
}

fn sort_group(len: usize, group: Vec<Vec<LoadedEntry>>) -> Vec<LoadedEntry> {
    let mut out = Vec::with_capacity(len);
    for batch in group {
        out.extend(batch);
    }
    if !out.is_sorted_by_key(|entry| entry.timestamp) {
        LoadedEntry::sort_by_timestamp(&mut out);
    }
    out
}

/// Flattens per-file entry batches and stably sorts them by timestamp across up to eight workers.
pub fn flatten_and_sort_entries(
    batches: Vec<Vec<LoadedEntry>>,
    single_thread: bool,
) -> Vec<LoadedEntry> {
    let total: usize = batches.iter().map(Vec::len).sum();
    let Some(mut workers) = ReadWorkers::for_items(single_thread, || (total / 8192).min(8)) else {
        return sort_group(total, batches);
    };
    let count = workers.count();
    let target = total.div_ceil(count);
    let mut groups = Vec::with_capacity(count);
    let (mut cur, mut cur_len) = (Vec::new(), 0usize);
    for batch in batches.into_iter().filter(|b| !b.is_empty()) {
        if cur_len >= target && groups.len() + 1 < count {
            groups.push((cur_len, std::mem::take(&mut cur)));
            cur_len = 0;
        }
        cur_len += batch.len();
        cur.push(batch);
    }
    if !cur.is_empty() {
        groups.push((cur_len, cur));
    }
    if groups.is_empty() {
        return Vec::new();
    }
    let first = groups.remove(0);
    let runs = thread::scope(|scope| {
        let handles: Vec<_> = groups
            .into_iter()
            .map(|(len, group)| {
                workers
                    .take_slot()
                    .expect("worker slot")
                    .spawn(scope, move || sort_group(len, group))
            })
            .collect();
        let mut runs = Vec::with_capacity(handles.len() + 1);
        runs.push(sort_group(first.0, first.1));
        for handle in handles {
            runs.push(
                handle
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            );
        }
        runs
    });
    merge_sorted_entries(runs)
}

#[cfg(test)]
mod tests;
