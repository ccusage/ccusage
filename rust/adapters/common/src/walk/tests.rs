use ccusage_test_support::Fixture;

use super::collect_files_matching;

#[cfg(unix)]
#[test]
fn link_policy_keeps_directory_routes_and_records_discarded_file_aliases() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let primary = fixture.write_file("elsewhere/one.jsonl", "");
    let debug = fixture.write_file("outside/two.jsonl", "");
    let first = fixture.create_dir_all("first");
    let second = fixture.create_dir_all("second");
    let directory = second.join("project");
    let ignored = second.join("debug");
    symlink(primary.parent().unwrap(), &directory).unwrap();
    symlink(debug.parent().unwrap(), &ignored).unwrap();
    symlink(&primary, first.join("one.jsonl")).unwrap();
    symlink(&debug, first.join("two.jsonl")).unwrap();

    for roots in [[&first, &second], [&second, &first]] {
        let mut routes = Vec::new();
        let files = super::collect_files_with_links(
            &roots.map(Clone::clone),
            &|_, path| path.extension().is_some_and(|ext| ext == "jsonl"),
            &|path| path.starts_with(&ignored),
            &mut |link, target| routes.push((link.to_path_buf(), target.to_path_buf())),
            &ccusage_core::Diagnostics::new("test"),
        );
        let owner = usize::from(roots[0] != &second);
        assert_eq!(files, [(owner, directory.join("one.jsonl"))]);
        assert!(routes.contains(&(first.join("one.jsonl"), primary.canonicalize().unwrap())));
        assert!(routes.iter().all(|(link, _)| link != &ignored));
    }
}

#[cfg(unix)]
#[test]
fn ordinary_roots_take_precedence_over_directory_links_in_both_orders() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let file = fixture.write_file("b/sessions/p/usage.jsonl", "");
    let real = fixture.path("b/sessions");
    let alias = fixture.create_dir_all("a").join("sessions");
    symlink(&real, &alias).unwrap();
    let collect = |dirs: &[std::path::PathBuf]| {
        super::collect_files_in_roots(dirs, &|_, _| true, &ccusage_core::Diagnostics::new("test"))
    };
    let parent_alias = fixture.path("linked");
    symlink(fixture.path("b"), &parent_alias).unwrap();
    for route in [alias.clone(), parent_alias.join("sessions")] {
        for dirs in [[route.clone(), real.clone()], [real.clone(), route]] {
            assert_eq!(collect(&dirs), std::slice::from_ref(&file));
        }
    }
    let equally_linked = parent_alias.join("sessions");
    for dirs in [[&alias, &equally_linked], [&equally_linked, &alias]] {
        assert_eq!(
            collect(&dirs.map(Clone::clone)),
            [dirs[0].join("p/usage.jsonl")]
        );
    }
    let nested = fixture.path("via");
    symlink(fixture.path("a"), &nested).unwrap();
    let twice_linked = nested.join("sessions");
    for dirs in [[&twice_linked, &alias], [&alias, &twice_linked]] {
        assert_eq!(
            collect(&dirs.map(Clone::clone)),
            [alias.join("p/usage.jsonl")]
        );
    }
    assert_eq!(
        collect(std::slice::from_ref(&alias)),
        [alias.join("p/usage.jsonl")]
    );
}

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

#[test]
fn skipping_the_first_layout_does_not_skip_later_roots() {
    let fixture = Fixture::new();
    let roots = [
        fixture.create_dir_all("first"),
        fixture.create_dir_all("second"),
    ];
    let file = fixture.write_file("second/usage.jsonl", "");
    let groups = super::collect_layout_files(
        &roots,
        &|index, _| {
            if index == 0 {
                super::DirectoryMatch::Skip
            } else {
                super::DirectoryMatch::ByDepth
            }
        },
        &|_, _| true,
        &ccusage_core::Diagnostics::new("test"),
    );
    assert_eq!(groups, [Vec::new(), vec![file]]);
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
        |visit| super::visit_usage_files(std::slice::from_ref(&root), visit, &diagnostics),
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
fn ordinary_files_win_across_roots_without_collapsing_separate_copies() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let first = fixture.create_dir_all("first");
    let second = fixture.create_dir_all("second");
    let target = fixture.write_file("second/dir/report.jsonl", "same");
    let copy = fixture.write_file("first/copy.jsonl", "same");
    let external = fixture.write_file("outside.jsonl", "same");
    symlink(&target, first.join("alias.jsonl")).unwrap();
    symlink(second.join("dir"), first.join("linked")).unwrap();
    symlink(&first, second.join("dir/loop")).unwrap();
    symlink(&external, first.join("other.jsonl")).unwrap();
    symlink(&external, second.join("other.jsonl")).unwrap();

    let diagnostics = ccusage_core::Diagnostics::new("test");
    for (roots, expected) in [
        ([&first, &second], [&copy, &target]),
        ([&second, &first], [&target, &copy]),
    ] {
        let groups = super::collect_files_by_root(
            &roots.map(Clone::clone),
            &|_, file| file.extension().is_some_and(|ext| ext == "jsonl"),
            &diagnostics,
        );
        assert_eq!(
            groups[0],
            [expected[0].clone(), roots[0].join("other.jsonl")]
        );
        assert_eq!(groups[1].as_slice(), std::slice::from_ref(expected[1]));
    }
    assert_eq!(diagnostics.skipped(ccusage_core::SkipKind::Unreadable), 0);
}

#[cfg(unix)]
#[test]
fn sibling_aliases_share_one_walk_but_other_layout_depths_can_match() {
    use std::{cell::Cell, os::unix::fs::symlink};

    let fixture = Fixture::new();
    let file = fixture.write_file("sessions/backup/project/s/wire.jsonl", "");
    let root = fixture.path("sessions");
    let project = root.join("backup/project");
    for link in ["a", "b", "c"] {
        symlink(&project, root.join(link)).unwrap();
    }
    symlink(&root, root.join("cycle")).unwrap();
    let candidates = Cell::new(0);
    let files = super::collect_layout_files(
        std::slice::from_ref(&root),
        &|_, dir| match dir.components().count() {
            0..=4 => super::DirectoryMatch::ByDepth,
            _ => super::DirectoryMatch::Skip,
        },
        &|_, path| {
            candidates.set(candidates.get() + 1);
            path.strip_prefix(&root).unwrap().components().count() == 3
        },
        &ccusage_core::Diagnostics::new("test"),
    );
    assert_eq!(files[0], [root.join("a/s/wire.jsonl")]);
    assert_eq!(
        files[0][0].canonicalize().unwrap(),
        file.canonicalize().unwrap()
    );
    assert_eq!(candidates.get(), 2);
}

#[cfg(unix)]
#[test]
fn a_back_edge_for_one_parent_can_be_a_valid_session_for_another() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let root = fixture.create_dir_all("sessions");
    let first = fixture.create_dir_all("first/x");
    let second = fixture.create_dir_all("second/u");
    let shared = fixture.create_dir_all("shared");
    fixture.write_file("first/wire.jsonl", "");
    symlink(fixture.path("first"), root.join("a")).unwrap();
    symlink(&shared, first.join("y")).unwrap();
    symlink(&shared, second.join("v")).unwrap();
    symlink(fixture.path("first"), shared.join("back")).unwrap();

    let sessions = || {
        super::collect_layout_files(
            std::slice::from_ref(&root),
            &|_, dir| match dir.components().count() {
                0..=4 => super::DirectoryMatch::ByDepth,
                _ => super::DirectoryMatch::Skip,
            },
            &|_, path| {
                matches!(
                    path.strip_prefix(&root).unwrap().components().count(),
                    3 | 5
                )
            },
            &ccusage_core::Diagnostics::new("test"),
        )
    };
    assert!(sessions()[0].is_empty());
    symlink(fixture.path("second"), root.join("b")).unwrap();
    assert_eq!(sessions()[0], [root.join("b/u/v/back/wire.jsonl")]);
}

#[test]
fn a_path_unmatched_by_the_outer_root_can_match_a_nested_root() {
    let fixture = Fixture::new();
    let target = fixture.write_file("one/two/chats/session.jsonl", "");
    let files = super::collect_files_in_roots(
        &[fixture.path("one"), fixture.path("one/two")],
        &|root, file| file.starts_with(root.join("chats")),
        &ccusage_core::Diagnostics::new("test"),
    );
    assert_eq!(files, [target]);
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

#[cfg(unix)]
#[test]
fn deferred_links_yield_to_ordinary_entries_inside_each_linked_tree() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    let root = fixture.create_dir_all("root");
    let real = fixture.write_file("root/b/ordinary.jsonl", "");
    let subtree = fixture.create_dir_all("external");
    fixture.write_file("external/z.jsonl", "");
    symlink(
        fixture.write_file("through-first.jsonl", ""),
        subtree.join("a.jsonl"),
    )
    .unwrap();
    symlink(&subtree, root.join("a")).unwrap();
    symlink(fixture.write_file("last.jsonl", ""), root.join("c.jsonl")).unwrap();
    symlink(&root, subtree.join("back")).unwrap();
    let mut files = Vec::new();
    let diagnostics = ccusage_core::Diagnostics::new("test");
    super::collect_files_with_extension(&root, "jsonl", &mut files, &diagnostics);
    assert_eq!(
        files,
        [
            real,
            root.join("a/z.jsonl"),
            root.join("c.jsonl"),
            root.join("a/a.jsonl")
        ]
    );
}

#[test]
fn descending_into_the_first_child_preserves_every_ancestor_sibling() {
    let fixture = Fixture::new();
    let mut directory = fixture.root().to_path_buf();
    let mut expected = Vec::new();
    for _ in 0..40 {
        let path = directory.join("z.jsonl");
        std::fs::write(&path, "").unwrap();
        expected.push(path);
        directory.push("a");
        std::fs::create_dir(&directory).unwrap();
    }
    expected.reverse();
    let mut files = Vec::new();
    let diagnostics = ccusage_core::Diagnostics::new("test");
    super::collect_files_with_extension(fixture.root(), "jsonl", &mut files, &diagnostics);
    assert_eq!(files, expected);
}

fn walk_with_threads(
    root: &std::path::Path,
    threads: usize,
) -> (Vec<std::path::PathBuf>, ccusage_core::Diagnostics) {
    let diagnostics = ccusage_core::Diagnostics::new("test");
    let mut files = Vec::new();
    super::visit_usage_files_with_threads(
        &[root.to_path_buf()],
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
fn parallel_walk_caps_the_requested_threads() {
    let fixture = Fixture::new();
    let root = fixture.create_dir_all("sessions");
    fixture.write_file("sessions/project/a.jsonl", "");

    assert_eq!(
        walk_with_threads(&root, usize::MAX).0,
        walk_with_threads(&root, 1).0
    );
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
    let result = super::visit_roots_with_threads(
        &[fixture.root()],
        8,
        &|_, _| true,
        &mut |_, path| {
            visited.push(path);
            std::ops::ControlFlow::Break(())
        },
        &diagnostics,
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
