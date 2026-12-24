"""Linked Pi store transcripts must report overlap errors without over-deduplicating."""

import os
import unittest

from test_pi_contracts import (
    Fixture,
    PiContractTestCase,
    assistant_record,
    normalised,
    run_command,
    run_json,
    session_record,
    stderr_text,
    stdout_text,
)

DAILY_ARGS = ["daily", "--json", "--since", "20260102", "--until", "20260102"]
SESSION_ARGS = ["session", "--json", "--since", "20260102", "--until", "20260102"]


@unittest.skipUnless(os.name == "posix", "requires Unix symlinks")
class PiStoreLinkContracts(PiContractTestCase):
    def write_session(
        self,
        fixture,
        relative,
        *,
        session_id="shared",
        input_tokens=100,
        cost=1.0,
    ):
        return fixture.write_records(
            relative,
            [
                session_record(session_id, "2026-01-01T00:00:00Z"),
                assistant_record(
                    "2026-01-02T10:00:00Z",
                    input_tokens,
                    cost=cost,
                    entry_id="entry-1",
                ),
            ],
        )

    def link_transcript(self, fixture, kind, source, link):
        source_path = fixture.path(source)
        link_path = fixture.path(link)
        link_path.parent.mkdir(parents=True, exist_ok=True)
        if kind == "file":
            link_path.symlink_to(source_path)
        elif kind == "hardlink":
            link_path.hardlink_to(source_path)
        elif kind == "directory":
            link_path.symlink_to(source_path.parent, target_is_directory=True)
        else:
            raise ValueError(f"unknown link kind {kind}")

    def linked_store_path(self, link_kind, root, *, project="project-link"):
        if link_kind in ("file", "hardlink"):
            return f"{root}/{project}/agent_shared.jsonl"
        return f"{root}/{project}"

    def assert_overlap_error(self, fixture, config, expected_stderr):
        for args in (DAILY_ARGS, SESSION_ARGS):
            with self.subTest(report=args[0]):
                result = run_command(
                    fixture,
                    args,
                    env=self.pi_env(fixture),
                    config=config,
                )
                self.assertEqual(result.returncode, 1, stderr_text(result))
                self.assertEqual(stdout_text(result), "")
                self.assertEqual(
                    normalised(stderr_text(result), fixture),
                    expected_stderr,
                )

    def test_root_conflicts_are_reported_before_discovering_nested_links(self):
        with Fixture() as fixture:
            source = "pi/sessions/project-a/session.jsonl"
            self.write_session(fixture, source)
            self.link_transcript(fixture, "file", source, "alpha/session.jsonl")
            stores = [
                {"name": "alpha", "path": str(fixture.path("alpha"))},
                {"name": "beta", "path": str(fixture.path("pi/sessions/project-a"))},
            ]
            self.assert_overlap_error(
                fixture,
                {"pi": {"stores": stores}},
                'Error: CliError("Invalid ccusage config: pi.stores name \'beta\' paths overlap default pi store")\n',
            )

    def test_linked_transcript_between_default_and_named_store_reports_overlap(self):
        for link_kind in ("file", "directory", "hardlink"):
            with self.subTest(link=link_kind), Fixture() as fixture:
                source = "pi/sessions/project-a/agent_shared.jsonl"
                self.write_session(fixture, source)
                self.link_transcript(
                    fixture,
                    link_kind,
                    source,
                    self.linked_store_path(link_kind, "omp/sessions"),
                )
                config = {
                    "pi": {
                        "stores": [
                            {
                                "name": "omp",
                                "path": str(fixture.path("omp/sessions")),
                            }
                        ]
                    }
                }
                self.assert_overlap_error(
                    fixture,
                    config,
                    'Error: CliError("Invalid ccusage config: pi.stores name \'omp\' paths overlap default pi store")\n',
                )

    def test_linked_transcript_between_named_stores_reports_overlap(self):
        for link_kind in ("file", "directory", "hardlink"):
            with self.subTest(link=link_kind), Fixture() as fixture:
                source = "alpha/sessions/project-a/agent_shared.jsonl"
                self.write_session(fixture, source)
                self.link_transcript(
                    fixture,
                    link_kind,
                    source,
                    self.linked_store_path(link_kind, "beta/sessions"),
                )
                config = {
                    "pi": {
                        "stores": [
                            {
                                "name": "alpha",
                                "path": str(fixture.path("alpha/sessions")),
                            },
                            {
                                "name": "beta",
                                "path": str(fixture.path("beta/sessions")),
                            },
                        ]
                    }
                }
                self.assert_overlap_error(
                    fixture,
                    config,
                    'Error: CliError("Invalid ccusage config: pi.stores name \'beta\' paths overlap pi.stores name \'alpha\'")\n',
                )

    def test_identical_files_in_independent_stores_stay_distinct(self):
        records = [
            session_record("shared", "2026-01-01T00:00:00Z"),
            assistant_record(
                "2026-01-02T10:00:00Z",
                100,
                cost=1.0,
                entry_id="entry-1",
            ),
        ]
        with Fixture() as fixture:
            fixture.write_records("pi/sessions/project-a/agent_shared.jsonl", records)
            fixture.write_records("omp/sessions/project-o/agent_shared.jsonl", records)
            config = {
                "pi": {
                    "stores": [
                        {
                            "name": "omp",
                            "path": str(fixture.path("omp/sessions")),
                        }
                    ]
                }
            }
            daily, stderr = run_json(
                fixture,
                DAILY_ARGS,
                env=self.pi_env(fixture),
                config=config,
            )
            self.assertEqual(stderr, "")
            self.assertEqual(daily["totals"]["inputTokens"], 200)
            self.assert_money(daily["totals"]["totalCost"], 2.0)
            self.assertEqual(
                daily["daily"][0]["metadata"]["agents"],
                ["omp", "pi"],
            )

            sessions, stderr = run_json(
                fixture,
                SESSION_ARGS,
                env=self.pi_env(fixture),
                config=config,
            )
            self.assertEqual(stderr, "")
            self.assertEqual(sessions["totals"]["inputTokens"], 200)
            self.assert_money(sessions["totals"]["totalCost"], 2.0)
            rows = {
                (row["agent"], row["period"]): row
                for row in sessions["session"]
            }
            self.assertEqual(set(rows), {("omp", "shared"), ("pi", "shared")})
            for row in rows.values():
                self.assertEqual(row["inputTokens"], 100)
                self.assert_money(row["totalCost"], 1.0)

    def test_symlinks_cannot_reintroduce_debug_transcripts(self):
        with Fixture() as fixture:
            root = "pi/sessions/project-a"
            self.write_session(fixture, f"{root}/primary.jsonl", session_id="primary")
            artifacts = f"{root}/subagent-artifacts"
            self.write_session(fixture, f"{artifacts}/debug.jsonl", session_id="debug")
            self.link_transcript(fixture, "file", f"{artifacts}/debug.jsonl", f"{root}/alias.jsonl")
            self.link_transcript(fixture, "directory", f"{artifacts}/debug.jsonl", f"{root}/link")
            for args in (DAILY_ARGS, SESSION_ARGS):
                with self.subTest(report=args[0]):
                    report, stderr = run_json(fixture, args, env=self.pi_env(fixture))
                    self.assertEqual(stderr, "")
                    self.assertEqual(report["totals"]["inputTokens"], 100)
                    self.assert_money(report["totals"]["totalCost"], 1.0)

    def test_hard_linked_parent_is_charged_once_and_keeps_its_fork_references(self):
        with Fixture() as fixture:
            parent = "pi/sessions/a/agent_parent.jsonl"
            alias = "pi/other/b/agent_copy.jsonl"
            linked = "pi/sessions/linked.jsonl"
            self.write_session(fixture, parent, session_id="parent")
            self.link_transcript(fixture, "hardlink", parent, alias)
            self.link_transcript(fixture, "file", alias, linked)
            roots = [str(fixture.path(p)) for p in ("pi/sessions", "pi/other")]
            for reference, expected in (
                (fixture.path(parent), 300),
                (fixture.path(alias), 300),
                (fixture.path(linked), 300),
                ("parent", 300),
                ("missing", 400),
            ):
                fixture.write_records("pi/other/child.jsonl", [
                    session_record("child", "2026-01-02T11:00:00Z", parent=reference),
                    assistant_record("2026-01-02T10:00:00Z", 100, cost=1.0, entry_id="entry-1"),
                    assistant_record(
                        "2026-01-02T12:00:00Z", 200, cost=2.0,
                        entry_id="entry-2", parent_id="entry-1",
                    ),
                ])
                for paths in (roots, roots[::-1]):
                    store = ",".join(paths)
                    named = {"pi": {"stores": [{"name": "omp", "path": store}]}}
                    for config in (None, named):
                        source = str(fixture.path("empty")) if config else store
                        env = self.pi_env(fixture, {"PI_AGENT_DIR": source})
                        for args in (DAILY_ARGS, SESSION_ARGS):
                            with self.subTest(report=args[0], parent=reference, paths=paths, named=bool(config)):
                                report, stderr = run_json(fixture, args, env=env, config=config)
                                self.assertEqual(stderr, "")
                                self.assertEqual(report["totals"]["inputTokens"], expected)
                                self.assert_money(report["totals"]["totalCost"], expected / 100)

    def test_parent_reference_survives_a_linked_directory_taking_precedence(self):
        with Fixture() as fixture:
            parent = "outside/parent.jsonl"
            alias = "pi/sessions/a.jsonl"
            self.write_session(fixture, parent, session_id="parent")
            self.link_transcript(fixture, "file", parent, alias)
            fixture.path("public").symlink_to("outside", target_is_directory=True)
            fixture.path("pi/sessions/other.jsonl").symlink_to("../../public/parent.jsonl")
            self.link_transcript(fixture, "directory", parent, "pi/sessions/z-run")
            self.link_transcript(fixture, "directory", parent, "pi/sessions/zz")
            empty = str(fixture.path("omp/sessions"))
            named = {"pi": {"stores": [{"name": "omp", "path": empty}]}}
            for ref, expected in (
                (fixture.path(alias), 300),
                (fixture.path(parent), 300),
                (fixture.path("public/parent.jsonl"), 300),
                ("../a.jsonl", 300),
                ("../zz/parent.jsonl", 300),
                ("../unknown.jsonl", 400),
            ):
                fixture.write_records("outside/child.jsonl", [
                    session_record("child", "2026-01-02T11:00:00Z", parent=ref),
                    assistant_record("2026-01-02T10:00:00Z", 100, cost=1.0, entry_id="entry-1"),
                    assistant_record(
                        "2026-01-02T12:00:00Z", 200, cost=2.0,
                        entry_id="entry-2", parent_id="entry-1",
                    ),
                ])
                for config in (None, named):
                    for args in (DAILY_ARGS, SESSION_ARGS):
                        with self.subTest(report=args[0], parent=ref, named=config is not None):
                            report, stderr = run_json(
                                fixture, args, env=self.pi_env(fixture), config=config,
                            )
                            self.assertEqual(stderr, "")
                            self.assertEqual(report["totals"]["inputTokens"], expected)
                            self.assert_money(report["totals"]["totalCost"], expected / 100)

    def test_linked_session_directory_takes_precedence_over_debug_aliases(self):
        for kind in ("file", "directory"):
            for name in ("run-abc", "z-run"):
                with self.subTest(kind=kind, name=name), Fixture() as fixture:
                    root = "pi/sessions/project-a"
                    primary = "outside/primary/session.jsonl"
                    self.write_session(fixture, primary, session_id="primary")
                    self.link_transcript(fixture, "directory", primary, f"{root}/{name}")
                    ignored = f"{root}/subagent-artifacts"
                    alias = ignored if kind == "directory" else f"{ignored}/copy.jsonl"
                    self.link_transcript(fixture, kind, primary, alias)
                    for args in (DAILY_ARGS, SESSION_ARGS):
                        with self.subTest(report=args[0]):
                            report, stderr = run_json(fixture, args, env=self.pi_env(fixture))
                            self.assertEqual(stderr, "")
                            self.assertEqual(report["totals"]["inputTokens"], 100)
                            self.assert_money(report["totals"]["totalCost"], 1.0)

    def test_debug_aliases_are_excluded_in_both_orders_without_hiding_primary_sessions(self):
        for kind in ("file", "directory"):
            for alias in ("alias", "zz"):
                with self.subTest(kind=kind, alias=alias), Fixture() as fixture:
                    root = "pi/sessions/project-a"
                    primary = f"{root}/primary.jsonl"
                    artifacts = f"{root}/subagent-artifacts"
                    debug = "outside/artifacts/debug.jsonl"
                    other = "outside/other/linked.jsonl"
                    self.write_session(fixture, primary, session_id="primary")
                    self.write_session(fixture, debug, session_id="debug", input_tokens=400, cost=4.0)
                    self.write_session(fixture, other, session_id="other", input_tokens=200, cost=2.0)
                    self.link_transcript(fixture, "file", debug, f"{root}/{alias}.jsonl")
                    self.link_transcript(fixture, "directory", other, f"{root}/other")
                    if kind == "directory":
                        self.link_transcript(fixture, kind, debug, artifacts)
                    else:
                        self.link_transcript(fixture, kind, debug, f"{artifacts}/debug.jsonl")
                        self.link_transcript(fixture, kind, primary, f"{artifacts}/copy.jsonl")
                    for args in (DAILY_ARGS, SESSION_ARGS):
                        with self.subTest(report=args[0]):
                            report, stderr = run_json(fixture, args, env=self.pi_env(fixture))
                            self.assertEqual(stderr, "")
                            self.assertEqual(report["totals"]["inputTokens"], 300)
                            self.assert_money(report["totals"]["totalCost"], 3.0)

    def test_ignored_subagent_artifacts_link_does_not_create_collision(self):
        with Fixture() as fixture:
            source = "pi/sessions/project-a/agent_shared.jsonl"
            self.write_session(fixture, source)
            self.link_transcript(
                fixture,
                "file",
                source,
                "omp/sessions/project-o/root/subagent-artifacts/run1_agent_0_transcript.jsonl",
            )
            config = {
                "pi": {
                    "stores": [
                        {
                            "name": "omp",
                            "path": str(fixture.path("omp/sessions")),
                        }
                    ]
                }
            }
            daily, stderr = run_json(
                fixture,
                DAILY_ARGS,
                env=self.pi_env(fixture),
                config=config,
            )
            self.assertEqual(stderr, "")
            self.assertEqual(daily["totals"]["inputTokens"], 100)
            self.assert_money(daily["totals"]["totalCost"], 1.0)
            self.assertEqual(daily["daily"][0]["metadata"]["agents"], ["pi"])

            sessions, stderr = run_json(
                fixture,
                SESSION_ARGS,
                env=self.pi_env(fixture),
                config=config,
            )
            self.assertEqual(stderr, "")
            self.assertEqual(sessions["totals"]["inputTokens"], 100)
            self.assert_money(sessions["totals"]["totalCost"], 1.0)
            self.assertEqual(
                [
                    (row["agent"], row["period"], row["inputTokens"])
                    for row in sessions["session"]
                ],
                [("pi", "shared", 100)],
            )

    def test_two_paths_in_one_named_store_alias_count_once(self):
        for link_kind in ("file", "directory", "hardlink"):
            with self.subTest(link=link_kind), Fixture() as fixture:
                source = "omp/sessions/project-a/agent_shared.jsonl"
                self.write_session(fixture, source)
                self.link_transcript(
                    fixture,
                    link_kind,
                    source,
                    self.linked_store_path(
                        link_kind,
                        "omp/alias",
                        project="project-a",
                    ),
                )
                path = f"{fixture.path('omp/sessions')},{fixture.path('omp/alias')}"
                config = {"pi": {"stores": [{"name": "omp", "path": path}]}}

                daily, stderr = run_json(
                    fixture,
                    DAILY_ARGS,
                    env=self.pi_env(fixture),
                    config=config,
                )
                self.assertEqual(stderr, "")
                self.assertEqual(daily["totals"]["inputTokens"], 100)
                self.assert_money(daily["totals"]["totalCost"], 1.0)
                self.assertEqual(daily["daily"][0]["metadata"]["agents"], ["omp"])

                sessions, stderr = run_json(
                    fixture,
                    SESSION_ARGS,
                    env=self.pi_env(fixture),
                    config=config,
                )
                self.assertEqual(stderr, "")
                self.assertEqual(sessions["totals"]["inputTokens"], 100)
                self.assert_money(sessions["totals"]["totalCost"], 1.0)
                self.assertEqual(
                    [
                        (row["agent"], row["period"], row["inputTokens"])
                        for row in sessions["session"]
                    ],
                    [("omp", "shared", 100)],
                )

    def test_fork_through_configured_and_nested_directory_aliases(self):
        with Fixture() as fixture:
            root = fixture.path("direct/sessions")
            self.write_session(fixture, "direct/sessions/real/parent.jsonl", session_id="parent")
            alias = fixture.path("alias")
            alias.symlink_to(root.parent, target_is_directory=True)
            (root / "a").symlink_to(root / "real", target_is_directory=True)
            (root / "real" / "back").symlink_to(root, target_is_directory=True)
            for suffix in ("real/parent.jsonl", "a/back/a/parent.jsonl", "a/unknown.jsonl"):
                reference = alias / "sessions" / suffix
                fixture.write_records("direct/sessions/child.jsonl", [
                    session_record("child", "2026-01-02T11:00:00Z", parent=reference),
                    assistant_record("2026-01-02T10:00:00Z", 100, cost=1.0, entry_id="entry-1"),
                    assistant_record(
                        "2026-01-02T12:00:00Z", 200, cost=2.0,
                        entry_id="entry-2", parent_id="entry-1",
                    ),
                ])
                linked = alias / "sessions"
                for paths in ((root, linked), (linked, root), (root,)):
                    raw = ",".join(map(str, paths))
                    agents = ",".join(str(p.parent) for p in paths)
                    expected = 400 if linked not in paths or "unknown" in suffix else 300
                    named = {"pi": {"stores": [{"name": "omp", "path": raw}]}}
                    for flags, env, config in (
                        ([], raw, None),
                        (["--pi-agent-dir", agents], fixture.path("empty"), None),
                        ([], fixture.path("empty"), named),
                    ):
                        for args in (DAILY_ARGS, SESSION_ARGS):
                            with self.subTest(suffix=suffix, paths=paths, flags=flags, named=bool(config), report=args[0]):
                                report, stderr = run_json(
                                    fixture, ["pi", *args, *flags] if flags else args,
                                    env=self.pi_env(fixture, {"PI_AGENT_DIR": env}), config=config,
                                )
                                self.assertEqual(stderr, "")
                                self.assertEqual(report["totals"]["inputTokens"], expected)
                                self.assert_money(report["totals"]["totalCost"], expected / 100)

    def test_relative_parent_resolves_beside_linked_child_in_both_root_orders(self):
        parent_records = [
            session_record("parent", "2026-01-01T00:00:00Z"),
            assistant_record("2026-01-02T10:00:00Z", 100, cost=1.0, entry_id="entry-1"),
        ]
        child_records = [
            session_record("child", "2026-01-02T11:00:00Z", parent="parent.jsonl"),
            assistant_record("2026-01-02T10:00:00Z", 100, cost=1.0, entry_id="entry-1"),
            assistant_record(
                "2026-01-02T12:00:00Z",
                200,
                cost=2.0,
                entry_id="entry-2",
                parent_id="entry-1",
            ),
        ]
        for layout in ("ordinary", "hardlink", "symlink"):
            with self.subTest(layout=layout), Fixture() as fixture:
                fixture.write_records("left/parent.jsonl", parent_records)
                if layout == "ordinary":
                    fixture.write_records("left/child.jsonl", child_records)
                    fixture.path("right").mkdir(parents=True, exist_ok=True)
                elif layout == "hardlink":
                    fixture.write_records("left/child.jsonl", child_records)
                    self.link_transcript(
                        fixture,
                        "hardlink",
                        "left/child.jsonl",
                        "right/child.jsonl",
                    )
                else:
                    fixture.write_records("right/child.jsonl", child_records)
                    self.link_transcript(
                        fixture,
                        "file",
                        "right/child.jsonl",
                        "left/child.jsonl",
                    )
                roots = [str(fixture.path(root)) for root in ("left", "right")]
                for paths in (roots, roots[::-1]):
                    env = self.pi_env(fixture, {"PI_AGENT_DIR": ",".join(paths)})
                    for args in (DAILY_ARGS, SESSION_ARGS):
                        with self.subTest(layout=layout, paths=paths, report=args[0]):
                            report, stderr = run_json(fixture, args, env=env)
                            self.assertEqual(stderr, "")
                            self.assertEqual(report["totals"]["inputTokens"], 300)
                            self.assert_money(report["totals"]["totalCost"], 3.0)

    def test_equal_named_parents_in_separate_roots_stay_ambiguous(self):
        parent_records = {
            "left": [
                session_record("parent-left", "2026-01-01T00:00:00Z"),
                assistant_record("2026-01-02T10:00:00Z", 100, cost=1.0, entry_id="left-entry"),
            ],
            "right": [
                session_record("parent-right", "2026-01-01T00:00:00Z"),
                assistant_record("2026-01-02T10:30:00Z", 50, cost=0.5, entry_id="right-entry"),
            ],
        }
        child_records = {
            "left": [
                session_record("child", "2026-01-02T11:00:00Z", parent="parent.jsonl"),
                assistant_record("2026-01-02T10:00:00Z", 100, cost=1.0, entry_id="left-entry"),
                assistant_record(
                    "2026-01-02T12:00:00Z",
                    200,
                    cost=2.0,
                    entry_id="own-entry",
                    parent_id="left-entry",
                ),
            ],
            "right": [
                session_record("child", "2026-01-02T11:00:00Z", parent="parent.jsonl"),
                assistant_record("2026-01-02T10:30:00Z", 50, cost=0.5, entry_id="right-entry"),
                assistant_record(
                    "2026-01-02T12:00:00Z",
                    200,
                    cost=2.0,
                    entry_id="own-entry",
                    parent_id="right-entry",
                ),
            ],
        }
        for layout in ("hardlink", "symlink"):
            for copy_of in ("left", "right"):
                with self.subTest(layout=layout, copy_of=copy_of), Fixture() as fixture:
                    for root in ("left", "right"):
                        fixture.write_records(
                            f"{root}/parent.jsonl",
                            parent_records[root],
                        )
                    records = child_records[copy_of]
                    if layout == "hardlink":
                        fixture.write_records("left/child.jsonl", records)
                        self.link_transcript(
                            fixture,
                            "hardlink",
                            "left/child.jsonl",
                            "right/child.jsonl",
                        )
                    else:
                        fixture.write_records("right/child.jsonl", records)
                        self.link_transcript(
                            fixture,
                            "file",
                            "right/child.jsonl",
                            "left/child.jsonl",
                        )
                    expected = 100 + 50 + (100 + 200 if copy_of == "left" else 50 + 200)
                    roots = [str(fixture.path(root)) for root in ("left", "right")]
                    for paths in (roots, roots[::-1]):
                        env = self.pi_env(fixture, {"PI_AGENT_DIR": ",".join(paths)})
                        for args in (DAILY_ARGS, SESSION_ARGS):
                            with self.subTest(
                                layout=layout,
                                copy_of=copy_of,
                                paths=paths,
                                report=args[0],
                            ):
                                report, stderr = run_json(fixture, args, env=env)
                                self.assertEqual(stderr, "")
                                self.assertEqual(report["totals"]["inputTokens"], expected)
                                self.assert_money(
                                    report["totals"]["totalCost"],
                                    expected / 100,
                                )


if __name__ == "__main__":
    unittest.main()
