use ccusage_test_support::Fixture;

use super::collect_files_matching;

#[test]
fn discovery_is_sorted_and_stops_at_the_first_match() {
    let fixture = Fixture::new();
    fixture.write_file("z.jsonl", "");
    let first = fixture.write_file("a/first.jsonl", "");
    fixture.write_file("a/second.jsonl", "");
    let diagnostics = ccusage_core::Diagnostics::new("test");
    let mut visited = Vec::new();
    assert!(super::any_file_matching(
        fixture.root(),
        &|path| {
            path.extension()
                .is_some_and(|extension| extension == "jsonl")
        },
        &diagnostics,
    ));
    let result = super::visit_files_matching(
        fixture.root(),
        &|_| true,
        &mut |path| {
            visited.push(path);
            std::ops::ControlFlow::Break(())
        },
        &diagnostics,
    );
    assert_eq!(result, std::ops::ControlFlow::Break(()));
    assert_eq!(visited, [first]);
}

#[test]
fn directory_entries_and_recursive_collection_have_path_order() {
    let fixture = Fixture::new();
    for name in ["z.jsonl", "b/z.jsonl", "b/a.jsonl", "a.jsonl"] {
        fixture.write_file(name, "");
    }
    let diagnostics = ccusage_core::Diagnostics::new("test");
    let mut files = Vec::new();
    super::collect_files_with_extension(fixture.root(), "jsonl", &mut files, &diagnostics);
    assert_eq!(
        files,
        ["a.jsonl", "b/a.jsonl", "b/z.jsonl", "z.jsonl"].map(|name| fixture.path(name))
    );
}

#[cfg(unix)]
#[test]
fn discovery_follows_symlinked_files() {
    let fixture = Fixture::new();
    let target = fixture.write_file("transcript", "");
    let root = fixture.create_dir_all("root");
    let alias = root.join("session.jsonl");
    std::os::unix::fs::symlink(target, &alias).unwrap();

    let mut files = Vec::new();
    let diagnostics = ccusage_core::Diagnostics::new("test");
    super::collect_files_with_extension(&root, "jsonl", &mut files, &diagnostics);

    assert_eq!(files, [alias]);
}

#[cfg(unix)]
#[test]
fn discovery_follows_symlinked_directories() {
    let fixture = Fixture::new();
    fixture.write_file("project/nested/session.jsonl", "");
    let root = fixture.create_dir_all("root");
    let alias = root.join("linked-project");
    std::os::unix::fs::symlink(fixture.path("project"), &alias).unwrap();

    let mut files = Vec::new();
    let diagnostics = ccusage_core::Diagnostics::new("test");
    super::collect_files_with_extension(&root, "jsonl", &mut files, &diagnostics);

    assert_eq!(files, [alias.join("nested/session.jsonl")]);
}

#[cfg(unix)]
#[test]
fn discovery_reads_multiple_links_to_the_same_target_once() {
    let fixture = Fixture::new();
    let target = fixture.write_file("transcript.jsonl", "usage");
    let root = fixture.create_dir_all("root");
    let first = root.join("a.jsonl");
    std::os::unix::fs::symlink(&target, &first).unwrap();
    std::os::unix::fs::symlink(&target, root.join("b.jsonl")).unwrap();

    let diagnostics = ccusage_core::Diagnostics::new("test");
    let reads = crate::read_discovered_paths(
        true,
        |visit| super::visit_usage_files_with_threads(&root, 1, visit, &diagnostics),
        |path| std::fs::read_to_string(path).unwrap(),
    );

    assert_eq!(reads, [(first, "usage".to_owned())]);
}

#[cfg(unix)]
#[test]
fn discovery_prefers_the_original_path_over_its_aliases() {
    let fixture = Fixture::new();
    let root = fixture.create_dir_all("root");
    let target = fixture.write_file("root/b/session.jsonl", "");
    let linked = root.join("d.jsonl");
    std::os::unix::fs::symlink(root.join("b"), root.join("a")).unwrap();
    std::os::unix::fs::symlink(&target, root.join("c.jsonl")).unwrap();
    std::os::unix::fs::symlink(fixture.write_file("external.jsonl", ""), &linked).unwrap();

    let mut files = Vec::new();
    let diagnostics = ccusage_core::Diagnostics::new("test");
    super::collect_files_with_extension(&root, "jsonl", &mut files, &diagnostics);

    assert_eq!(files, [target, linked]);
}

#[cfg(unix)]
#[test]
fn discovery_stops_at_symlink_cycles() {
    let fixture = Fixture::new();
    let root = fixture.create_dir_all("root");
    let original = fixture.write_file("root/a.jsonl", "");
    fixture.write_file("project/b.jsonl", "");
    let alias = root.join("linked-project");
    std::os::unix::fs::symlink(fixture.path("project"), &alias).unwrap();
    std::os::unix::fs::symlink(&root, fixture.path("project/back")).unwrap();

    let mut files = Vec::new();
    let diagnostics = ccusage_core::Diagnostics::new("test");
    super::collect_files_with_extension(&root, "jsonl", &mut files, &diagnostics);

    assert_eq!(files, [original, alias.join("b.jsonl")]);
    assert_eq!(diagnostics.skipped(ccusage_core::SkipKind::Unreadable), 0);
}

#[cfg(unix)]
#[test]
fn discovery_reports_dangling_symlinks_as_unreadable() {
    let fixture = Fixture::new();
    let original = fixture.write_file("a.jsonl", "");
    std::os::unix::fs::symlink(fixture.path("missing"), fixture.path("b.jsonl")).unwrap();

    let mut files = Vec::new();
    let diagnostics = ccusage_core::Diagnostics::new("test");
    super::collect_files_with_extension(fixture.root(), "jsonl", &mut files, &diagnostics);

    assert_eq!(files, [original]);
    assert_eq!(diagnostics.skipped(ccusage_core::SkipKind::Unreadable), 1);
}

#[test]
fn collects_nested_files_accepted_by_the_predicate() {
    let fixture = Fixture::new();
    let kept = fixture.write_file("a/b/kept.jsonl", "");
    fixture.write_file("a/skipped.txt", "");
    let mut files = Vec::new();
    let diagnostics = ccusage_core::Diagnostics::new("test");

    collect_files_matching(
        fixture.root(),
        &|path| path.extension().is_some_and(|ext| ext == "jsonl"),
        &mut files,
        &diagnostics,
    );

    assert_eq!(files, vec![kept]);
}

#[test]
fn discovery_reports_failed_roots_without_losing_healthy_roots() {
    use ccusage_core::{Diagnostics, SkipKind};

    let fixture = Fixture::new();
    let failed = fixture.write_file("not-a-directory", "");
    let healthy = fixture.write_file("healthy/nested/session.jsonl", "");
    let diagnostics = Diagnostics::new("test");
    let mut files = Vec::new();
    for root in [fixture.path("missing"), failed, fixture.path("healthy")] {
        super::collect_files_with_extension(&root, "jsonl", &mut files, &diagnostics);
    }

    assert_eq!(files, [healthy]);
    assert_eq!(diagnostics.skipped(SkipKind::Unreadable), 1);
}

fn walk_with_threads(
    root: &std::path::Path,
    threads: usize,
) -> (Vec<std::path::PathBuf>, ccusage_core::Diagnostics) {
    let diagnostics = ccusage_core::Diagnostics::new("test");
    let mut files = Vec::new();
    super::visit_usage_files_with_threads(
        root,
        threads,
        &mut |path| files.push(path),
        &diagnostics,
    );
    (files, diagnostics)
}

fn assert_parallel_walk_matches_serial(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    use ccusage_core::SkipKind;

    let debug = ccusage_core::cli::SharedArgs {
        debug: true,
        ..Default::default()
    };
    let (serial, serial_diagnostics) = walk_with_threads(root, 1);
    for threads in [2, 8] {
        let (parallel, parallel_diagnostics) = walk_with_threads(root, threads);
        assert_eq!(parallel, serial, "{threads} threads");
        for kind in [SkipKind::Unreadable, SkipKind::ReadInterrupted] {
            assert_eq!(
                parallel_diagnostics.skipped(kind),
                serial_diagnostics.skipped(kind),
                "{threads} threads"
            );
        }
        assert_eq!(
            parallel_diagnostics.warnings(&debug),
            serial_diagnostics.warnings(&debug),
            "{threads} threads"
        );
    }
    serial
}

#[test]
fn parallel_walk_matches_serial_for_nested_trees() {
    let fixture = Fixture::new();
    for project in 0..40 {
        for session in 0..3 {
            fixture.write_file(format!("p{project:02}/s{session}.jsonl"), "");
            fixture.write_file(
                format!("p{project:02}/s{session}/subagents/agent-{session}.jsonl"),
                "",
            );
        }
        fixture.write_file(format!("p{project:02}/notes.txt"), "");
    }
    fixture.create_dir_all("empty/deeper/still-empty");

    let files = assert_parallel_walk_matches_serial(fixture.root());
    assert_eq!(files.len(), 40 * 6);
}

#[test]
fn parallel_walk_matches_serial_for_missing_roots() {
    let fixture = Fixture::new();
    assert!(assert_parallel_walk_matches_serial(&fixture.path("missing")).is_empty());
    let file = fixture.write_file("not-a-directory", "");
    assert!(assert_parallel_walk_matches_serial(&file).is_empty());
}

#[test]
fn parallel_walk_stops_at_the_first_match() {
    let fixture = Fixture::new();
    for project in 0..20 {
        fixture.write_file(format!("p{project:02}/nested/s.jsonl"), "");
    }
    let diagnostics = ccusage_core::Diagnostics::new("test");
    let mut visited = Vec::new();
    let result = super::visit_files_matching_with_threads(
        fixture.root(),
        &|_| true,
        &mut |path| {
            visited.push(path);
            std::ops::ControlFlow::Break(())
        },
        &diagnostics,
        8,
    );
    assert_eq!(result, std::ops::ControlFlow::Break(()));
    assert_eq!(visited, [fixture.path("p00/nested/s.jsonl")]);
}

#[cfg(unix)]
#[test]
fn parallel_walk_matches_serial_for_symlinked_directories_and_cycles() {
    let fixture = Fixture::new();
    let root = fixture.create_dir_all("root");
    fixture.write_file("root/a.jsonl", "");
    fixture.write_file("root/b/session.jsonl", "");
    fixture.write_file("root/b/deep/er/session.jsonl", "");
    fixture.write_file("project/b.jsonl", "");
    fixture.write_file("project/nested/c.jsonl", "");
    fixture.write_file("external.jsonl", "");
    std::os::unix::fs::symlink(fixture.path("project"), root.join("linked-project")).unwrap();
    std::os::unix::fs::symlink(&root, fixture.path("project/back")).unwrap();
    std::os::unix::fs::symlink(root.join("b"), root.join("alias-of-b")).unwrap();
    std::os::unix::fs::symlink(&root, root.join("b/deep/loop")).unwrap();
    std::os::unix::fs::symlink(root.join("b/session.jsonl"), root.join("c.jsonl")).unwrap();
    std::os::unix::fs::symlink(fixture.path("external.jsonl"), root.join("d.jsonl")).unwrap();
    std::os::unix::fs::symlink(fixture.path("missing"), root.join("dangling.jsonl")).unwrap();

    let files = assert_parallel_walk_matches_serial(&root);
    assert_eq!(
        files,
        [
            root.join("a.jsonl"),
            root.join("b/deep/er/session.jsonl"),
            root.join("b/session.jsonl"),
            root.join("d.jsonl"),
            root.join("linked-project/b.jsonl"),
            root.join("linked-project/nested/c.jsonl"),
        ]
    );
}

#[cfg(unix)]
#[test]
fn parallel_walk_matches_serial_for_unreadable_directories() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    fixture.write_file("a/kept.jsonl", "");
    fixture.write_file("b/locked/hidden.jsonl", "");
    fixture.write_file("c/kept.jsonl", "");
    let locked = fixture.path("b/locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read_dir(&locked).is_ok() {
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }

    let (_, diagnostics) = walk_with_threads(fixture.root(), 1);
    let files = assert_parallel_walk_matches_serial(fixture.root());
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(
        files,
        [fixture.path("a/kept.jsonl"), fixture.path("c/kept.jsonl")]
    );
    assert_eq!(diagnostics.skipped(ccusage_core::SkipKind::Unreadable), 1);
}
