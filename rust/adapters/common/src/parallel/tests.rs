use std::path::PathBuf;

use ccusage_test_support::Fixture;

use super::{Split, chunk_indexes_by_size, map_parallel, worker_count};

#[test]
fn excess_chunks_run_inline_without_losing_work() {
    let plan = super::plan_reads(false, 1, None).unwrap();
    let caller = std::thread::current().id();
    let done = std::sync::Mutex::new(Vec::new());
    super::run_workers(plan, 3, &|worker| {
        let inline = std::thread::current().id() == caller;
        done.lock().unwrap().push((worker, inline));
    });
    let mut done = done.into_inner().unwrap();
    done.sort_unstable();
    assert_eq!(done, [(0, false), (1, true), (2, true)]);
}

#[test]
fn a_free_reader_can_drain_the_queue_while_the_first_is_busy() {
    use std::{sync::mpsc, time::Duration};

    let (send, receive) = mpsc::channel();
    let receive = std::sync::Mutex::new(receive);
    let items = [0, 1, 2, 3];
    let rows = super::map_parallel_with(
        &items,
        super::plan_reads(false, 2, Some(items.len())),
        Split::Shared,
        |_: &mut (), &item| {
            if item == 0 {
                let receive = receive.lock().unwrap();
                for expected in &items[1..] {
                    assert_eq!(receive.recv_timeout(Duration::from_secs(10)), Ok(*expected));
                }
            } else {
                send.send(item).unwrap();
            }
            item
        },
    );
    assert_eq!(rows, items);
}

#[test]
fn map_state_belongs_to_one_chunk_or_serial_scan() {
    let fixture = Fixture::new();
    let caller = std::thread::current().id();
    let file = fixture.write_file("small.json", "1");
    for count in [0, 1, 16, 80] {
        let files = vec![file.clone(); count];
        for (serial, available) in [(true, 4), (false, 1), (false, 2), (false, 8)] {
            let rows = super::map_parallel_with(
                &files,
                super::plan_reads(serial, available, Some(count)),
                Split::BySize(PathBuf::as_path),
                |seen: &mut usize, _| {
                    *seen += 1;
                    (std::thread::current().id(), *seen)
                },
            );
            let mut counts = std::collections::HashMap::new();
            for (id, seen) in rows {
                let next = counts.entry(id).or_insert(0);
                *next += 1;
                assert_eq!(seen, *next);
            }
            if count == 80 && !serial && available > 1 {
                assert_eq!(counts.len(), available.min(5));
                assert!(!counts.contains_key(&caller));
            } else if count > 0 {
                assert_eq!(counts.get(&caller), Some(&count));
            }
            assert_eq!(counts.values().sum::<usize>(), count);
        }
    }
}

#[test]
fn small_file_batches_run_on_the_caller() {
    let fixture = Fixture::new();
    let files = (0..16)
        .map(|id| fixture.write_file(format!("{id}.json"), "{}"))
        .collect::<Vec<_>>();
    let caller = std::thread::current().id();
    let ids = map_parallel(&files, false, Split::BySize(PathBuf::as_path), |_| {
        std::thread::current().id()
    });
    assert_eq!(ids, [caller; 16]);
    assert_eq!(chunk_indexes_by_size(&files, PathBuf::as_path, 16).len(), 1);
}

#[test]
fn size_limits_only_apply_when_all_the_input_bytes_are_known() {
    let fixture = Fixture::new();
    let plain = fixture.write_file("log.jsonl", "{}");
    for name in [
        "log.jsonl.zst",
        "log.jsonl.zstd",
        "state.db",
        "db.sqlite",
        "opaque",
    ] {
        let paths = [plain.clone(), fixture.write_file(name, "data")];
        let chunks = chunk_indexes_by_size(&paths, PathBuf::as_path, 2);
        assert_eq!(chunks.len(), 2, "{name}");
    }
    let renamed = [plain, fixture.path("migrating.jsonl")];
    assert_eq!(
        chunk_indexes_by_size(&renamed, PathBuf::as_path, 2).len(),
        2
    );
}

#[test]
fn only_whole_documents_share_the_resident_input_budget() {
    let fixture = Fixture::new();
    let large = fixture.write_file("messages.json", "x".repeat(2 * 1024 * 1024));
    let mut files = vec![large; 32];
    let width =
        |paths: &[PathBuf], limit| chunk_indexes_by_size(paths, PathBuf::as_path, limit).len();

    assert_eq!(width(&files, 32), 16);
    assert_eq!(width(&files, 8), 8);
    files[31] = fixture.write_file("small.json", "x");
    assert_eq!(width(&files, 32), 17);
    for other in [
        fixture.write_file("events.jsonl", "{}"),
        fixture.path("missing.json"),
        fixture.write_file("archive.jsonl.zst", "x"),
    ] {
        files[31] = other;
        assert_eq!(width(&files, 32), 32);
        files.swap(0, 31);
        assert_eq!(width(&files, 32), 32);
        files.swap(0, 31);
    }
    let mut uneven = vec![fixture.write_file("base.json", "x".repeat(1_973_790)); 32];
    uneven[31] = fixture.write_file("tail.json", "x".repeat(1_973_794));
    assert_eq!(width(&uneven, 18), 17);

    let dense = fixture.write_file("short.json", "x".repeat(512 * 1024 + 1));
    assert_eq!(width(&vec![dense; 32], 32), 32);

    let mut mixed = vec![fixture.write_file("tiny.json", "{}"); 32];
    mixed[31] = fixture.write_file("tiny.jsonl", "{}\n");
    assert_eq!(width(&mixed, 32), 2);
    mixed.swap(0, 31);
    assert_eq!(width(&mixed, 32), 2);
}

#[test]
fn document_workers_keep_a_floor_without_exceeding_the_file_plan() {
    use super::readers::document_workers;
    const MIB: u64 = 1024 * 1024;
    for limit in [0, 1, 4, 8, 12, 16, 32, usize::MAX] {
        for files in [0, 1, 17, 32, usize::MAX] {
            for total in [
                0,
                1,
                MIB / 2,
                MIB,
                32 * MIB,
                63_161_283,
                63_161_284,
                u64::MAX,
            ] {
                let workers = document_workers(limit, files, total);
                if total == 0 || files == 0 {
                    assert_eq!(workers, limit);
                    continue;
                }
                let budget = 32 * u128::from(MIB) * files as u128;
                let target = budget.div_ceil(u128::from(total));
                assert_eq!(workers as u128, target.max(8).min(limit as u128));
            }
        }
    }
}

#[test]
fn file_batches_respect_the_volume_and_the_reader_limit() {
    use super::readers::file_workers;
    const BATCH: u64 = 512 * 1024;
    assert_eq!(file_workers(0, 16, BATCH), 0);
    assert_eq!(file_workers(8, 0, 0), 0);
    assert_eq!(file_workers(8, 1, u64::MAX), 1);
    assert_eq!(file_workers(8, 16, BATCH), 1);
    assert_eq!(file_workers(8, 17, 0), 2);
    assert_eq!(file_workers(8, 16, BATCH + 1), 2);
    assert_eq!(file_workers(8, 33, BATCH + 1), 3);
    assert_eq!(file_workers(8, usize::MAX, u64::MAX), 8);
}

#[test]
fn balances_file_chunks_by_size() {
    let fixture = ccusage_test_support::fs_fixture!({
        "large-a.jsonl": "x".repeat(512 * 1024),
        "small-a.jsonl": "x",
        "small-b.jsonl": "x",
        "large-b.jsonl": "x".repeat(512 * 1024),
    });
    let files = [
        "large-a.jsonl",
        "small-a.jsonl",
        "small-b.jsonl",
        "large-b.jsonl",
    ]
    .into_iter()
    .map(|name| fixture.path(name))
    .collect::<Vec<_>>();

    let chunks = chunk_indexes_by_size(&files, PathBuf::as_path, 2);
    assert_eq!(chunks.len(), 2);
    let mut indexes = chunks.iter().flatten().copied().collect::<Vec<_>>();
    indexes.sort_unstable();
    assert_eq!(indexes, vec![0, 1, 2, 3]);

    let chunk_sizes = chunks
        .iter()
        .map(|chunk| {
            chunk
                .iter()
                .map(|index| std::fs::metadata(&files[*index]).unwrap().len())
                .sum::<u64>()
        })
        .collect::<Vec<_>>();
    assert_eq!(chunk_sizes, vec![512 * 1024 + 1; 2]);

    let caller = std::thread::current().id();
    let threads = super::map_parallel_with(
        &files,
        super::plan_reads(false, 2, Some(files.len())),
        Split::BySize(PathBuf::as_path),
        |_: &mut (), _| std::thread::current().id(),
    );
    assert!(threads.iter().all(|id| *id != caller));
    assert_ne!(threads[0], threads[3]);
}

#[test]
fn preserves_file_order_and_matches_single_thread() {
    let fixture = Fixture::new();
    let files = (0..256)
        .map(|index| {
            let body = "x".repeat((index % 17) * 64 + 1);
            fixture.write_file(format!("file-{index:03}.txt"), format!("{index}:{body}"))
        })
        .collect::<Vec<_>>();
    let read = |path: &PathBuf| {
        let content = std::fs::read_to_string(path).unwrap();
        content.split(':').next().unwrap().to_string()
    };

    let single = map_parallel(&files, true, Split::BySize(PathBuf::as_path), read);
    let multi = map_parallel(&files, false, Split::BySize(PathBuf::as_path), read);
    let expected = Vec::from_fn(256, |index| index.to_string());

    assert_eq!(single, expected);
    assert_eq!(multi, expected);
}

#[test]
fn treats_a_zero_chunk_count_as_one_chunk() {
    let fixture = Fixture::new();
    let files = vec![fixture.write_file("only.txt", "body")];

    assert_eq!(
        chunk_indexes_by_size(&files, PathBuf::as_path, 0),
        vec![vec![0]]
    );
}

#[test]
fn handles_empty_input() {
    let empty: Vec<std::path::PathBuf> = Vec::new();

    assert!(map_parallel(&empty, false, Split::BySize(PathBuf::as_path), |_| 0_u8).is_empty());
    let plan = super::plan_reads(false, 2, None);
    assert!(
        super::map_parallel_with(&empty, plan, Split::ByCount, |_: &mut (), _| 0_u8).is_empty()
    );
}

#[test]
fn count_and_shared_splits_keep_item_order() {
    let items = Vec::from_fn(1000, |index| index);

    for single_thread in [true, false] {
        for (name, split) in [("by count", Split::ByCount), ("shared", Split::Shared)] {
            assert_eq!(
                map_parallel(&items, single_thread, split, |item| item * 2),
                Vec::from_fn(1000, |index| index * 2),
                "{name}, single_thread={single_thread}"
            );
        }
    }
}

#[test]
fn serial_and_trivial_reads_do_not_probe_sizes_or_spawn_workers() {
    use super::ReadWorkers;
    assert!(ReadWorkers::for_items(true, || panic!("sizing a serial read")).is_none());
    for count in [0, 1] {
        assert!(ReadWorkers::for_items(false, || count).is_none());
    }
    let caller = std::thread::current().id();
    let items = [0, 1, 2];
    let ids = map_parallel(&items, true, Split::ByCount, |_| {
        std::thread::current().id()
    });
    assert_eq!(ids, [caller; 3]);
}

#[test]
fn worker_count_is_one_for_a_single_thread_or_at_most_one_item() {
    assert_eq!(worker_count(true, 100), 1);
    assert_eq!(worker_count(false, 0), 1);
    assert_eq!(worker_count(false, 1), 1);
    assert!((1..=3).contains(&worker_count(false, 3)));
}

#[test]
#[should_panic(expected = "worker failed")]
fn a_worker_panic_reaches_the_caller() {
    panic_in_reader(Split::ByCount);
}

#[test]
#[should_panic(expected = "worker failed")]
fn a_shared_reader_panic_reaches_the_caller() {
    panic_in_reader(Split::Shared);
}

fn panic_in_reader(split: Split<usize>) {
    let items = Vec::from_fn(64, |index| index);
    super::map_parallel_with(
        &items,
        super::plan_reads(false, 2, Some(items.len())),
        split,
        |_: &mut (), &item| assert_ne!(item, 7, "worker failed"),
    );
}

#[test]
fn a_single_nonempty_batch_reuses_its_buffer_and_sorts_stably() {
    let batch = vec![
        crate::test_source::entry("s", "2026-01-02T00:00:00Z", 1),
        crate::test_source::entry("s", "2026-01-01T00:00:00Z", 2),
        crate::test_source::entry("s", "2026-01-01T00:00:00Z", 3),
    ];
    let buffer = batch.as_ptr();
    let sorted = super::flatten_and_sort_entries(vec![vec![], batch, vec![]]);
    assert_eq!(sorted.as_ptr(), buffer);
    assert_eq!(
        sorted
            .iter()
            .map(|entry| entry.usage.input_tokens)
            .collect::<Vec<_>>(),
        [2, 3, 1]
    );
}

#[test]
fn sorting_unsorted_batches_matches_a_stable_sort_of_all_entries() {
    use ccusage_core::TimestampMs;

    let mut batches = Vec::new();
    let mut id = 0_u64;
    for batch_idx in 0..40_i64 {
        let mut batch = Vec::new();
        for item_idx in 0..500_i64 {
            let mut entry = crate::test_source::entry("s", "2026-01-01T00:00:00Z", id);
            entry.timestamp = TimestampMs::from_millis((batch_idx * 7 + item_idx * 13) % 97);
            batch.push(entry);
            id += 1;
        }
        batches.push(batch);
    }
    let mut expected: Vec<_> = batches.iter().flatten().cloned().collect();
    expected.sort_by_key(|entry| entry.timestamp);
    let expected_ids: Vec<_> = expected
        .iter()
        .map(|entry| (entry.timestamp, entry.usage.input_tokens))
        .collect();

    let sorted = super::flatten_and_sort_entries(batches);
    let actual_ids: Vec<_> = sorted
        .iter()
        .map(|entry| (entry.timestamp, entry.usage.input_tokens))
        .collect();
    assert_eq!(actual_ids, expected_ids);
}

#[test]
fn no_nonempty_batches_produce_no_entries() {
    assert!(super::flatten_and_sort_entries(Vec::new()).is_empty());
    assert!(super::flatten_and_sort_entries(vec![vec![], vec![]]).is_empty());
}

#[test]
fn tied_timestamps_preserve_file_order_across_empty_and_uneven_batches() {
    use ccusage_core::TimestampMs;

    let item = |ms: i64, id: u64| {
        let mut entry = crate::test_source::entry("s", "2026-01-01T00:00:00Z", id);
        entry.timestamp = TimestampMs::from_millis(ms);
        entry
    };
    let runs = vec![
        vec![item(10, 1), item(20, 2), item(50, 3)],
        vec![],
        vec![item(10, 4), item(20, 5)],
        vec![item(10, 6), item(30, 7), item(50, 8)],
    ];
    let merged = super::flatten_and_sort_entries(runs);
    let actual: Vec<_> = merged
        .iter()
        .map(|entry| (entry.timestamp.as_millis(), entry.usage.input_tokens))
        .collect();
    assert_eq!(
        actual,
        vec![
            (10, 1),
            (10, 4),
            (10, 6),
            (20, 2),
            (20, 5),
            (30, 7),
            (50, 3),
            (50, 8),
        ]
    );
}
