use std::path::PathBuf;

use ccusage_core::cli::environment::Environment;
use ccusage_test_support::Fixture;

use crate::latency::DriveProbe;

fn native_pool(readers: usize) -> super::ReaderPool {
    super::ReaderPool {
        native: readers,
        windows_drive: readers,
    }
}

// NOTE(2027-01-02): Each reader holds its first file until `expected` readers hold one. A smaller pool then times out.
fn concurrent_readers(
    pool: super::ReaderPool,
    detect: Option<fn(&std::path::Path) -> bool>,
    expected: usize,
) -> usize {
    use std::sync::{Condvar, Mutex};

    let held = Mutex::new(0);
    let all_held = Condvar::new();
    super::read_discovered_in_parallel(
        super::plan_reads(false, pool.native.max(pool.windows_drive), None).unwrap(),
        pool,
        DriveProbe::with_detector(detect),
        super::ReadWorkload::PlainPaths(usize::MAX),
        None,
        &mut |emit| {
            let files = super::FILES_BEFORE_DRIVE_READERS + 128;
            (0..files).for_each(|_| emit(0, PathBuf::from("dir/file")));
        },
        &|files| {
            if files.next().is_some() {
                let mut count = held.lock().unwrap();
                *count += 1;
                all_held.notify_all();
                let timeout = std::time::Duration::from_secs(5);
                let (_guard, wait) = all_held
                    .wait_timeout_while(count, timeout, |count| *count < expected)
                    .unwrap();
                assert!(!wait.timed_out(), "fewer than {expected} readers started");
            }
            files.for_each(drop);
        },
    );
    held.into_inner().unwrap()
}

#[test]
fn only_a_windows_drive_changes_the_reader_count() {
    let pool = super::ReaderPool {
        native: 2,
        windows_drive: 64,
    };
    assert_eq!(concurrent_readers(pool, Some(|_| true), 64), 64);
    assert_eq!(concurrent_readers(pool, Some(|_| false), 2), 2);
    assert_eq!(concurrent_readers(pool, None, 2), 2);

    let lowered = super::ReaderPool {
        native: 8,
        windows_drive: 3,
    };
    assert_eq!(concurrent_readers(lowered, Some(|_| true), 3), 3);
}

#[test]
fn a_few_files_on_a_windows_drive_keep_the_native_readers() {
    use std::{collections::HashSet, sync::Mutex, thread};

    let pool = super::ReaderPool {
        native: 2,
        windows_drive: 64,
    };
    let readers = Mutex::new(HashSet::new());

    super::read_discovered_in_parallel(
        super::plan_reads(false, 64, None).unwrap(),
        pool,
        DriveProbe::with_detector(Some(|_| true)),
        super::ReadWorkload::PlainPaths(usize::MAX),
        None,
        &mut |emit| {
            let files = super::FILES_BEFORE_DRIVE_READERS;
            (0..files).for_each(|_| emit(0, PathBuf::from("dir/file")));
        },
        &|files| {
            for _file in files {
                readers.lock().unwrap().insert(thread::current().id());
            }
        },
    );

    assert!(readers.into_inner().unwrap().len() <= 2);
}

#[test]
fn a_reader_limit_holds_on_a_windows_drive() {
    let drive = DriveProbe::with_detector(Some(|_| true));
    let workload = super::ReadWorkload::PlainPaths(6);

    let pool = Environment::with_vars([("CCUSAGE_IO_THREADS", None)])
        .run(|| super::ReaderPool::new(workload, 4, 4, &drive));

    assert_eq!((pool.native, pool.windows_drive), (4, 6));
}

#[test]
fn a_grouped_pool_on_a_windows_drive_uses_every_core() {
    let drive = DriveProbe::with_detector(Some(|_| true));
    let workload = super::ReadWorkload::GroupedFiles(&|_, _| None);

    let pool = Environment::with_vars([("CCUSAGE_IO_THREADS", None)])
        .run(|| super::ReaderPool::new(workload, 64, 96, &drive));

    assert_eq!((pool.native, pool.windows_drive), (64, 96));
}

#[test]
fn a_lower_windows_drive_count_retires_native_readers() {
    use std::{
        collections::HashSet,
        sync::{Condvar, Mutex},
        thread,
    };

    let pool = super::ReaderPool {
        native: 8,
        windows_drive: 3,
    };
    let drive_readers = Mutex::new(HashSet::new());
    let joined = Condvar::new();
    let read = Mutex::new(0);

    super::read_discovered_in_parallel(
        super::plan_reads(false, 8, None).unwrap(),
        pool,
        DriveProbe::with_detector(Some(|path| path.starts_with("drive"))),
        super::ReadWorkload::PlainPaths(usize::MAX),
        None,
        &mut |emit| {
            (0..64).for_each(|_| emit(0, PathBuf::from("disk/file")));
            (0..64).for_each(|_| emit(0, PathBuf::from("drive/file")));
        },
        &|files| {
            for file in files {
                if file.path.starts_with("drive") {
                    let mut readers = drive_readers.lock().unwrap();
                    // NOTE(2027-01-02): Readers hold their first drive file. A reader left running past the limit then takes one and shows up.
                    if readers.insert(thread::current().id()) {
                        joined.notify_all();
                        let timeout = std::time::Duration::from_secs(1);
                        drop(joined.wait_timeout_while(readers, timeout, |seen| seen.len() <= 3));
                    }
                }
                *read.lock().unwrap() += 1;
            }
        },
    );

    assert_eq!(drive_readers.into_inner().unwrap().len(), 3);
    assert_eq!(read.into_inner().unwrap(), 128);
}

#[test]
fn reads_every_discovered_file_once() {
    let fixture = Fixture::new();
    let files = (0..64)
        .map(|index| {
            fixture.write_file(
                format!("d{}/file-{index:02}.txt", index % 5),
                index.to_string(),
            )
        })
        .collect::<Vec<_>>();
    let read = |path: &PathBuf| std::fs::read_to_string(path).unwrap();

    for single_thread in [true, false] {
        let mut results = super::read_discovered_paths(
            single_thread,
            |visit| files.iter().cloned().for_each(visit),
            read,
        );
        results.sort();
        let mut expected = files
            .iter()
            .map(|path| (path.clone(), read(path)))
            .collect::<Vec<_>>();
        expected.sort();
        assert_eq!(results, expected, "single_thread={single_thread}");
    }
    assert!(super::read_discovered_paths(false, |_| {}, read).is_empty());
}

#[test]
fn bounded_discovery_reads_each_path_once_and_respects_serial_mode() {
    use std::{collections::HashSet, thread};
    let files = (0..1200)
        .map(|i| PathBuf::from(format!("{i:04}")))
        .collect::<Vec<_>>();
    let caller = thread::current().id();
    for (serial, limit) in [(true, 2), (false, 0), (false, 1), (false, 2)] {
        let results = super::read_discovered_paths_with_limit(
            serial,
            limit,
            |visit| files.iter().cloned().for_each(visit),
            |_| thread::current().id(),
        );
        let readers = results.iter().map(|(_, id)| *id).collect::<HashSet<_>>();
        if serial || limit == 0 {
            assert_eq!(readers, HashSet::from([caller]));
        } else {
            assert!(!readers.contains(&caller));
            assert!(readers.len() <= limit);
        }
        let mut seen = results
            .into_iter()
            .map(|(file, _)| file)
            .collect::<Vec<_>>();
        seen.sort();
        assert_eq!(seen, files);
    }
}

#[test]
fn serial_discovery_runs_both_readers_on_the_calling_thread() {
    let caller = std::thread::current().id();
    let paths = super::read_discovered_paths(
        true,
        |emit| emit(PathBuf::from("usage.jsonl")),
        |_| std::thread::current().id(),
    );
    assert_eq!(paths[0].1, caller);
    let files = super::read_discovered_files(
        true,
        None,
        &mut |emit| emit(0, PathBuf::from("rollout.jsonl")),
        |_, _| panic!("serial reads do not size files"),
        |_| std::thread::current().id(),
    );
    assert_eq!(files[0].1, caller);
}

#[test]
fn reads_discovered_work_before_discovery_returns() {
    let (started, observed) = std::sync::mpsc::sync_channel(1);
    let results = super::read_discovered_files(
        false,
        None,
        &mut |emit| {
            emit(7, PathBuf::from("rollout.jsonl"));
            assert_eq!(
                observed
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap(),
                7
            );
        },
        |_, _| None,
        |file| {
            started.send(file.group).unwrap();
            file.group * 2
        },
    );
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].0.index, 0);
    assert_eq!(results[0].1, 14);
}

#[test]
fn parses_grouped_files_on_every_core_up_to_sixteen() {
    let workers = [1, 2, 4, 12, 16, 17, 24, 32, 48].map(super::grouped_workers);

    assert_eq!(workers, [1, 2, 4, 12, 16, 16, 16, 22, 32]);
}

#[test]
fn overlap_reserves_cores_only_during_the_other_scan() {
    let report = super::ReadOverlap::default();
    let concurrent = super::ReadOverlap::default();
    assert!(!report.holds_back(23, 22));
    for (workers, limit) in [(24, 8), (32, 10), (48, 16)] {
        assert!(!report.holds_back(workers, limit - 1));
        assert!(report.holds_back(workers, limit));
    }
    let empty = super::read_discovered_files(
        false,
        Some(report.grouped()),
        &mut |_| {},
        |_, _| None,
        |_| (),
    );
    assert!(empty.is_empty());
    assert!(!report.holds_back(32, 10));
    assert!(concurrent.holds_back(32, 10));
}

#[test]
fn failed_setup_releases_the_other_pool_before_discovery() {
    let report = super::ReadOverlap::default();
    let load = |guard| -> std::io::Result<()> {
        let _: () = Err(std::io::Error::other("missing source"))?;
        super::read_discovered_files(false, Some(guard), &mut |_| {}, |_, _| None, |_| ());
        Ok(())
    };
    assert!(load(report.grouped()).is_err());
    assert!(!report.holds_back(32, 10));
}

#[test]
fn a_grouped_reader_panic_releases_the_other_pool() {
    let overlap = super::ReadOverlap::default();
    let result = std::panic::catch_unwind(|| {
        super::read_discovered_files(
            false,
            Some(overlap.grouped()),
            &mut |visit| visit(0, PathBuf::from("rollout.jsonl.zst")),
            |_, _| None,
            |_| panic!("reader failed"),
        )
    });
    assert!(result.is_err());
    assert!(!overlap.holds_back(32, 10));
}

#[test]
fn mostly_plain_rollouts_release_the_other_pool_during_discovery() {
    for count in [0, 2, 3, 6] {
        let overlap = super::ReadOverlap::default();
        super::read_discovered_in_parallel(
            super::plan_reads(false, 3, None).unwrap(),
            native_pool(3),
            DriveProbe::with_detector(None),
            super::ReadWorkload::GroupedFiles(&|_, _| None),
            Some(&overlap),
            &mut |visit| {
                for index in 0..7 {
                    let name = if index < count {
                        "a.jsonl.zst"
                    } else {
                        "a.jsonl"
                    };
                    visit(0, PathBuf::from(name));
                    assert_eq!(overlap.holds_back(32, 10), index < 5 || count >= 3);
                }
            },
            &|files| {
                files.for_each(drop);
            },
        );
    }
}

fn queued(paths: impl IntoIterator<Item = PathBuf>) -> super::WorkQueue {
    let queue = super::WorkQueue::new(super::ReadWorkload::GroupedFiles(&|_, _| None), 1);
    for (index, path) in paths.into_iter().enumerate() {
        let file = super::DiscoveredFile {
            group: 0,
            index,
            path,
        };
        queue.push(file, 1);
    }
    queue
}

#[test]
fn large_files_move_ahead_of_the_backlog_largest_first() {
    let queue = queued(["a", "b", "c", "d", "e"].map(PathBuf::from));
    queue.promote_large(|_, path| match path.to_str()? {
        "b" => Some(200),
        "d" => Some(256),
        "e" => Some(300),
        _ => None,
    });
    queue.close();

    let order = std::iter::from_fn(|| queue.pop())
        .map(|file| file.index)
        .collect::<Vec<_>>();
    assert_eq!(order, [4, 3, 1, 0, 2]);
}

#[test]
fn readers_do_not_wait_for_a_slow_size_lookup() {
    let queue = &queued(["a", "b", "c"].map(PathBuf::from));
    let (asked, observed) = std::sync::mpsc::channel();
    let (answer, answered) = std::sync::mpsc::channel::<()>();

    std::thread::scope(|scope| {
        ccusage_core::parallel::spawn_scoped_worker(scope, move || {
            queue.promote_large(|_, _| {
                asked.send(()).unwrap();
                answered
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
                Some(u64::MAX)
            });
        });
        observed
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let order = (0..3)
            .map(|_| queue.pop().unwrap())
            .map(|file| file.index)
            .collect::<Vec<_>>();
        answer.send(()).unwrap();
        assert_eq!(order, [0, 1, 2]);
    });
}

#[test]
fn a_closed_queue_asks_for_no_sizes() {
    let queue = queued(["a", "b"].map(PathBuf::from));
    queue.close();

    queue.promote_large(|_, _| panic!("asked for a size"));
}

#[test]
fn a_reader_panic_drops_the_backlog() {
    let queue = &queued(["a", "b"].map(PathBuf::from));

    let panicked = std::thread::scope(|scope| {
        ccusage_core::parallel::spawn_scoped_worker(scope, || {
            let _worker = super::QueueLifetime {
                queue,
                producer: false,
            };
            panic!("reader failed");
        })
        .join()
    });

    assert!(panicked.is_err());
    assert!(queue.pop().is_none());
}

#[test]
fn a_parallel_read_takes_a_large_file_ahead_of_earlier_small_ones() {
    let (promoted, ready) = std::sync::mpsc::channel();
    let ready = std::sync::Mutex::new(ready);
    let cost = |group, path: &std::path::Path| {
        if path.ends_with("large") {
            assert_eq!(group, 7);
            return Some(20);
        }
        promoted.send(()).unwrap();
        None
    };
    super::read_discovered_in_parallel(
        super::plan_reads(false, 1, None).unwrap(),
        native_pool(1),
        DriveProbe::with_detector(None),
        super::ReadWorkload::GroupedFiles(&cost),
        None,
        &mut |emit| {
            emit(0, PathBuf::from("small"));
            emit(7, PathBuf::from("large"));
        },
        &|files| {
            ready
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            let order = files.map(|file| file.index).collect::<Vec<_>>();
            assert_eq!(order, [1, 0]);
        },
    );
}
