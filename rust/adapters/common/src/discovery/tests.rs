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
