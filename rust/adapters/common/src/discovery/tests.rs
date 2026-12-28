use std::path::PathBuf;

use ccusage_test_support::Fixture;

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
    let empty = super::read_discovered_files(false, Some(report.grouped()), &mut |_| {}, |_| ());
    assert!(empty.is_empty());
    assert!(!report.holds_back(32, 10));
    assert!(concurrent.holds_back(32, 10));
}

#[test]
fn failed_setup_releases_the_other_pool_before_discovery() {
    let report = super::ReadOverlap::default();
    let load = |guard| -> std::io::Result<()> {
        let _: () = Err(std::io::Error::other("missing source"))?;
        super::read_discovered_files(false, Some(guard), &mut |_| {}, |_| ());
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
            super::ReadWorkload::GroupedFiles,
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
    let queue = super::WorkQueue::new(super::ReadWorkload::GroupedFiles, 1);
    for (index, path) in paths.into_iter().enumerate() {
        let file = super::DiscoveredFile {
            group: 0,
            index,
            path,
            large: false,
        };
        queue.push(file, 1);
    }
    queue
}

#[test]
fn large_files_move_ahead_of_the_backlog_largest_first() {
    let fixture = Fixture::new();
    let sized = |name: &str, len: u64| {
        let path = fixture.write_file(name, "");
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(len)
            .unwrap();
        path
    };
    let queue = queued([
        sized("small.jsonl", 1 << 20),
        sized("large.jsonl", 200 << 20),
        sized("plain-below-cutoff.jsonl", 100 << 20),
        sized("large.jsonl.zst", 32 << 20),
        sized("largest.jsonl", 300 << 20),
    ]);

    queue.promote_large(super::large_file_cost);
    queue.close();

    let order = std::iter::from_fn(|| queue.pop())
        .map(|file| (file.index, file.large))
        .collect::<Vec<_>>();
    assert_eq!(
        order,
        [(4, true), (3, true), (1, true), (0, false), (2, false)]
    );
}

#[test]
fn readers_do_not_wait_for_a_slow_size_lookup() {
    let queue = &queued(["a", "b", "c"].map(PathBuf::from));
    let (asked, observed) = std::sync::mpsc::channel();
    let (answer, answered) = std::sync::mpsc::channel::<()>();

    std::thread::scope(|scope| {
        ccusage_core::parallel::spawn_scoped_worker(scope, move || {
            queue.promote_large(|_| {
                asked.send(()).unwrap();
                answered.recv().unwrap();
                Some(u64::MAX)
            });
        });
        observed
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let order = (0..3)
            .map(|_| queue.pop().unwrap())
            .map(|file| (file.index, file.large))
            .collect::<Vec<_>>();
        answer.send(()).unwrap();
        assert_eq!(order, [(0, false), (1, false), (2, false)]);
    });
}

#[test]
fn a_closed_queue_asks_for_no_sizes() {
    let queue = queued(["a", "b"].map(PathBuf::from));
    queue.close();

    queue.promote_large(|_| panic!("asked for a size"));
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
    let fixture = Fixture::new();
    let readers = super::grouped_workers(
        std::thread::available_parallelism().map_or(1, std::num::NonZero::get),
    );
    let small = 4 * readers;
    let mut paths = (0..small)
        .map(|index| fixture.write_file(format!("{index:04}.jsonl"), ""))
        .collect::<Vec<_>>();
    let large = fixture.write_file("large.jsonl", "");
    std::fs::File::options()
        .write(true)
        .open(&large)
        .unwrap()
        .set_len(200 << 20)
        .unwrap();
    paths.push(large);
    let started = std::sync::Mutex::new(Vec::new());

    let results = super::read_discovered_files(
        false,
        None,
        &mut |emit| paths.iter().cloned().for_each(|path| emit(0, path)),
        |file| {
            let position = {
                let mut started = started.lock().unwrap();
                started.push(file.index);
                started.len()
            };
            if position <= readers {
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        },
    );

    let position = |index| {
        started
            .lock()
            .unwrap()
            .iter()
            .position(|started| *started == index)
            .unwrap()
    };
    assert!(position(small) < 2 * readers);
    let mut indexes = results
        .iter()
        .map(|(file, ())| (file.index, file.large))
        .collect::<Vec<_>>();
    indexes.sort_unstable();
    let expected = (0..=small)
        .map(|index| (index, index == small))
        .collect::<Vec<_>>();
    assert_eq!(indexes, expected);
}
