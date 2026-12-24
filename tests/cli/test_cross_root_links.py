"""Cross-root symlink aliases must not double-count agent usage."""

import json
import os
import unittest

from test_reporting_contracts import ReportingFixture, run_command, stderr_text

NOW = "2026-06-01T12:00:00Z"
DSH_CASE = (
    "dsh",
    "DSH_HOME",
    "sessions/p/sample/session.v4.jsonl",
    "sessions/p/alias/session.v4.jsonl",
    (
        '{"type":"session","version":4,"createdAt":1767312000000,"cwd":"/work/p"}',
        '{"type":"request/header","seq":1,"time":1767312000000,"data":{"header":{"config":{"model":"deepseek-v4-pro"}},"reason":"initial"}}',
        '{"type":"assistant/message","seq":2,"time":1767312001000,"data":{"turn":1,"step":1,"message":{"role":"assistant","content":[]},"usage":{"inputTokens":100,"outputTokens":50,"totalTokens":150}}}',
    ),
)
DSH_OLD = (
    '{"type":"session","version":3,"createdAt":1767312000000,"cwd":"/work/p"}',
    '{"type":"assistant/message","seq":90,"time":1767312009000,"data":{"usage":{"inputTokens":9999,"outputTokens":9999,"totalTokens":19998}}}',
)
DROID_CASE = (
    "droid",
    "DROID_SESSIONS_DIR",
    "current.settings.json",
    "previous.settings.json",
    (
        '{"model":"gpt-5","providerLockTimestamp":"2026-05-01T01:02:03Z","tokenUsage":{"inputTokens":100,"outputTokens":50}}',
    ),
)
CASES = (
    DROID_CASE,
    (
        "amp",
        "AMP_DATA_DIR",
        "threads/t.json",
        "threads/t.json",
        (
            '{"id":"t1","messages":[{"role":"assistant","model":"gpt-5","timestamp":"2026-05-01T01:02:03Z","usage":{"inputTokens":100,"outputTokens":50}}]}',
        ),
    ),
    (
        "gemini",
        "GEMINI_DATA_DIR",
        "chats/a.jsonl",
        "chats/a.jsonl",
        (
            '{"type":"gemini","timestamp":"2026-05-17T11:07:32.000Z","model":"gemini-3-flash-preview","tokens":{"input":100,"output":20}}',
        ),
    ),
    (
        "claude",
        "CLAUDE_CONFIG_DIR",
        "projects/p/a.jsonl",
        "projects/p/a.jsonl",
        (
            '{"timestamp":"2026-05-01T01:02:03.000Z","sessionId":"s1","message":{"model":"claude-sonnet-4-20250514","usage":{"input_tokens":100,"output_tokens":50}}}',
        ),
    ),
    (
        "opencode",
        "OPENCODE_DATA_DIR",
        "storage/message/s/a.json",
        "storage/message/s/a.json",
        (
            '{"sessionID":"s1","providerID":"openai","modelID":"gpt-5","time":{"created":1767312000000},"tokens":{"input":100,"output":20}}',
        ),
    ),
    (
        "codebuff",
        "CODEBUFF_DATA_DIR",
        "projects/p/chats/2026-05-01T01-02-03.000Z/chat-messages.json",
        "projects/p/chats/2026-05-01T01-02-03.000Z/chat-messages.json",
        (
            '[{"id":"m","role":"assistant","timestamp":"2026-05-01T01:02:03Z","metadata":{"model":"gpt-5","usage":{"inputTokens":100,"outputTokens":50}}}]',
        ),
    ),
    (
        "qwen",
        "QWEN_DATA_DIR",
        "projects/sample/chats/a.jsonl",
        "projects/alias/chats/a.jsonl",
        (
            '{"type":"assistant","timestamp":"2026-05-01T01:02:03Z","model":"gpt-5","usageMetadata":{"promptTokenCount":100,"candidatesTokenCount":50,"totalTokenCount":150}}',
        ),
    ),
    (
        "kimi",
        "KIMI_DATA_DIR",
        "sessions/p/sample/wire.jsonl",
        "sessions/p/alias/wire.jsonl",
        (
            '{"timestamp":1767312000,"message":{"type":"StatusUpdate","payload":{"token_usage":{"input_other":100,"output":50},"message_id":"m"}}}',
        ),
    ),
    DSH_CASE,
    (
        "openclaw",
        "OPENCLAW_DIR",
        "agents/main/sessions/sample.jsonl",
        "agents/main/sessions/alias.jsonl",
        (
            '{"type":"message","id":"m","message":{"id":"m","role":"assistant","model":"gpt-5","provider":"openai","usage":{"input":100,"output":50},"timestamp":"2026-05-01T01:02:03Z"}}',
        ),
    ),
)


@unittest.skipUnless(os.name == "posix", "requires Unix symlinks")
class CrossRootLinkTests(unittest.TestCase):
    maxDiff = None

    def load(self, fixture, agent, env_var, roots, kind):
        result = run_command(
            fixture,
            [agent, kind, "--json", "--offline"],
            env={
                env_var: ",".join(map(str, roots)),
                "CCUSAGE_TEST_NOW": NOW,
            },
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        return json.loads(result.stdout)

    def assert_nonempty_report(self, report, kind):
        rows = report["daily" if kind == "daily" else "sessions"]
        self.assertEqual(len(rows), 1)
        self.assertEqual(report["totals"]["inputTokens"], 100)
        self.assertGreater(report["totals"]["outputTokens"], 0)

    def check_cross_root_links(self, case, extra_alias_files=()):
        agent, env_var, real_relative, alias_relative, lines = case
        fixture = ReportingFixture()
        self.addCleanup(fixture.cleanup)
        root_a = fixture.directory(f"{agent}/root-a")
        root_b = fixture.directory(f"{agent}/root-b")
        real_path = root_b / real_relative
        real_path.parent.mkdir(parents=True, exist_ok=True)
        real_path.write_text("\n".join(lines) + "\n", encoding="utf-8")
        for relative, extra_lines in extra_alias_files:
            extra_path = root_a / relative
            extra_path.parent.mkdir(parents=True, exist_ok=True)
            extra_path.write_text("\n".join(extra_lines) + "\n", encoding="utf-8")
        alias_path = root_a / alias_relative
        alias_path.parent.mkdir(parents=True, exist_ok=True)
        alias_path.symlink_to(real_path)
        for kind in ("daily", "session"):
            baseline = self.load(fixture, agent, env_var, [root_b], kind)
            self.assert_nonempty_report(baseline, kind)
            standalone_alias = self.load(fixture, agent, env_var, [root_a], kind)
            self.assert_nonempty_report(standalone_alias, kind)
            self.assertEqual(standalone_alias["totals"], baseline["totals"], f"{agent} {kind} alias totals")
            for roots in ((root_b, root_a), (root_a, root_b)):
                actual = self.load(fixture, agent, env_var, roots, kind)
                self.assertEqual(actual, baseline, f"{agent} {kind} roots {roots}")

    def test_linked_real_files_count_once_in_either_root_order(self):
        for case in CASES:
            with self.subTest(agent=case[0]):
                self.check_cross_root_links(case)

    def test_droid_metadata_cannot_hide_a_settings_link(self):
        fixture = ReportingFixture()
        self.addCleanup(fixture.cleanup)
        agent, key, filename, _, lines = DROID_CASE
        base = fixture.directory("droid")
        fixture.write_records("droid/archive.json", lines)
        (base / filename).symlink_to(base / "archive.json")
        for kind in ("daily", "session"):
            with self.subTest(report=kind):
                self.assert_nonempty_report(self.load(fixture, agent, key, [base], kind), kind)

    def test_only_eligible_directory_routes_own_sessions(self):
        for agent, hidden, visible, leaf in (
            ("kimi", "sessions/a/too", "sessions/z", "sample/wire.jsonl"),
            ("qwen", "projects/p/backup", "projects/p/chats", "session.jsonl"),
            ("qwen", "projects/p/backup", "projects/p/chats/archive", "session.jsonl"),
        ):
            _, key, _, _, lines = next(item for item in CASES if item[0] == agent)
            for first_link in (False, True):
                fixture = ReportingFixture()
                self.addCleanup(fixture.cleanup)
                base = fixture.directory("source")
                first = base / hidden
                alias = base / visible
                target = fixture.directory("target") if first_link else first
                if first_link:
                    first.parent.mkdir(parents=True, exist_ok=True)
                    first.symlink_to(target, target_is_directory=True)
                log = target / leaf
                log.parent.mkdir(parents=True, exist_ok=True)
                log.write_text("\n".join(lines) + "\n", encoding="utf-8")
                alias.parent.mkdir(parents=True, exist_ok=True)
                alias.symlink_to(target, target_is_directory=True)
                for kind in ("daily", "session"):
                    with self.subTest(agent=agent, visible=visible, first_link=first_link, report=kind):
                        self.assert_nonempty_report(self.load(fixture, agent, key, [base], kind), kind)

    def test_a_directory_cycle_cannot_turn_unrelated_files_into_sessions(self):
        for agent, parent, alias, leaf in (
            ("kimi", "sessions", "sessions/p", "sample/wire.jsonl"),
            ("qwen", "projects/p", "projects/p/chats", "session.jsonl"),
        ):
            _, key, _, _, lines = next(item for item in CASES if item[0] == agent)
            fixture = ReportingFixture()
            self.addCleanup(fixture.cleanup)
            base = fixture.directory("source")
            target = fixture.directory("source/" + parent)
            fixture.write_records("source/" + parent + "/" + leaf, lines)
            (base / alias).symlink_to(target, target_is_directory=True)
            for kind in ("daily", "session"):
                with self.subTest(agent=agent, report=kind):
                    report = self.load(fixture, agent, key, [base], kind)
                    self.assertEqual(report["daily" if kind == "daily" else "sessions"], [])

    def test_kimi_back_edge_is_a_valid_agent_from_a_different_parent(self):
        fixture = ReportingFixture()
        self.addCleanup(fixture.cleanup)
        _, key, _, _, lines = next(item for item in CASES if item[0] == "kimi")
        sessions = fixture.directory("store/sessions")
        (sessions.parent / "config.json").write_text('{"model":"gpt-5"}', encoding="utf-8")
        first = fixture.directory("first/x")
        second = fixture.directory("second/u")
        shared = fixture.directory("shared")
        fixture.write_records("first/wire.jsonl", lines)
        for path, target in (
            (sessions / "a", first.parent),
            (first / "agents", shared),
            (second / "agents", shared),
            (shared / "back", first.parent),
        ):
            path.symlink_to(target, target_is_directory=True)
        self.assertEqual(self.load(fixture, "kimi", key, [sessions.parent], "session")["sessions"], [])
        (sessions / "b").symlink_to(second.parent, target_is_directory=True)
        for kind in ("daily", "session"):
            with self.subTest(report=kind):
                report = self.load(fixture, "kimi", key, [sessions.parent], kind)
                self.assert_nonempty_report(report, kind)
                self.assertEqual(report["totals"]["outputTokens"], 50)
                self.assertAlmostEqual(report["totals"]["totalCost"], 0.000625, places=12)
                if kind == "session":
                    self.assertEqual(report["sessions"][0]["sessionId"], "u")

    def test_kimi_group_named_agents_uses_the_configured_store_price(self):
        fixture = ReportingFixture()
        self.addCleanup(fixture.cleanup)
        _, key, _, _, lines = next(item for item in CASES if item[0] == "kimi")
        store = fixture.directory("store")
        (store / "config.json").write_text('{"model":"gpt-5"}', encoding="utf-8")
        fixture.write_records("store/sessions/agents/task/wire.jsonl", lines)
        report = self.load(fixture, "kimi", key, [store], "session")
        self.assert_nonempty_report(report, "session")
        self.assertEqual(report["sessions"][0]["sessionId"], "task")
        self.assertEqual(report["sessions"][0]["modelsUsed"], ["gpt-5"])
        self.assertAlmostEqual(report["totals"]["totalCost"], (100 * 1.25 + 50 * 10) / 1e6, places=12)

    def test_qwen_hidden_file_without_a_stem_only_counts_via_a_valid_name(self):
        _, key, _, _, lines = next(item for item in CASES if item[0] == "qwen")
        for directory in ("chats", "chats/archive"):
            with self.subTest(directory=directory):
                fixture = ReportingFixture()
                self.addCleanup(fixture.cleanup)
                base = fixture.directory("source")
                relative = "projects/p/" + directory
                hidden = base / relative / ".jsonl"
                fixture.write_records("source/" + relative + "/.jsonl", lines)
                self.assertEqual(self.load(fixture, "qwen", key, [base], "daily")["daily"], [])
                alias = hidden.with_name("sample.jsonl")
                alias.symlink_to(hidden)
                self.assert_nonempty_report(self.load(fixture, "qwen", key, [base], "daily"), "daily")

    def test_cline_session_name_is_checked_before_alias_deduplication(self):
        fixture = ReportingFixture()
        self.addCleanup(fixture.cleanup)
        base = fixture.directory("source")
        target = fixture.directory("source/sessions/backup")
        message = {
            "role": "assistant",
            "ts": 1767312000000,
            "id": "m",
            "modelInfo": {"id": "gpt-5", "provider": "openai"},
            "metrics": {
                "inputTokens": 100,
                "outputTokens": 50,
                "cacheReadTokens": 0,
                "cacheWriteTokens": 0,
                "cost": 0.01,
            },
        }
        (target / "valid.messages.json").write_text(
            json.dumps({"version": 1, "messages": [message]}), encoding="utf-8"
        )
        (base / "sessions/valid").symlink_to(target, target_is_directory=True)
        for kind in ("daily", "session"):
            with self.subTest(report=kind):
                self.assert_nonempty_report(self.load(fixture, "cline", "CLINE_DATA_DIR", [base], kind), kind)

    def test_cline_direct_task_owns_usage_across_roots_and_layouts(self):
        fixture = ReportingFixture()
        self.addCleanup(fixture.cleanup)
        owner = fixture.directory("owner")
        linked = fixture.directory("linked")
        usage = {"request": "first", "tokensIn": 100, "tokensOut": 50, "cacheReads": 0, "cacheWrites": 0, "cost": 0.01}
        messages = [
            {"ts": 1767088700000, "type": "say", "say": "text", "text": "fixture"},
            {
                "ts": 1767088800000,
                "type": "say",
                "say": "api_req_started",
                "modelInfo": {"modelId": "claude-sonnet-4-20250514", "providerId": "anthropic", "mode": "act"},
                "text": json.dumps(usage),
            },
        ]
        path = fixture.write_records("owner/tasks/real/ui_messages.json", [json.dumps(messages)])
        expected = {kind: self.load(fixture, "cline", "CLINE_DATA_DIR", [owner], kind) for kind in ("daily", "session")}
        self.assert_nonempty_report(expected["session"], "session")
        self.assertEqual(expected["session"]["sessions"][0]["sessionId"], "task:real")
        self.assertEqual(expected["session"]["totals"]["totalCost"], 0.01)
        (fixture.directory("linked/data/tasks") / "alias").symlink_to(path.parent, target_is_directory=True)
        (fixture.directory("owner/data/sessions/a") / "a.messages.json").symlink_to(path)
        for roots in ([linked, owner], [owner, linked], [owner]):
            for kind, report in expected.items():
                with self.subTest(roots=roots, report=kind):
                    self.assertEqual(self.load(fixture, "cline", "CLINE_DATA_DIR", roots, kind), report)

    def test_kimi_uses_config_of_the_store_containing_the_session(self):
        fixture = ReportingFixture()
        self.addCleanup(fixture.cleanup)
        _, key, _, _, lines = next(item for item in CASES if item[0] == "kimi")
        owner = fixture.directory("owner")
        alias = fixture.directory("alias")
        (owner / "config.json").write_text('{"model":"model-b"}', encoding="utf-8")
        (alias / "config.json").write_text('{"model":"model-a"}', encoding="utf-8")
        fixture.write_records("owner/sessions/project/session/wire.jsonl", lines)
        (fixture.directory("alias/sessions") / "group").symlink_to(
            owner / "sessions/project", target_is_directory=True
        )
        bridge = fixture.directory("bridge")
        (bridge / "inner").symlink_to(owner, target_is_directory=True)
        outer = fixture.path("outer")
        outer.symlink_to(bridge, target_is_directory=True)
        for kind in ("daily", "session"):
            expected = self.load(fixture, "kimi", key, [owner], kind)
            self.assert_nonempty_report(expected, kind)
            rows = "daily" if kind == "daily" else "sessions"
            self.assertEqual(expected[rows][0]["modelsUsed"], ["model-b"])
            linked = self.load(fixture, "kimi", key, [alias], kind)
            self.assertEqual(linked[rows][0]["modelsUsed"], ["model-a"])
            for roots in ([alias, outer / "inner"], [outer / "inner", alias]):
                with self.subTest(report=kind, first=roots[0]):
                    self.assertEqual(self.load(fixture, "kimi", key, roots, kind), expected)

    def test_kimi_prefers_the_shorter_chain_inside_the_configured_stores(self):
        fixture = ReportingFixture()
        self.addCleanup(fixture.cleanup)
        _, key, _, _, lines = next(item for item in CASES if item[0] == "kimi")
        first = fixture.directory("first")
        second = fixture.directory("second")
        (first / "config.json").write_text('{"model":"gpt-4o"}', encoding="utf-8")
        (second / "config.json").write_text('{"model":"gpt-5"}', encoding="utf-8")
        fixture.write_records("other/group/session/wire.jsonl", lines)
        group = fixture.path("other/group")
        bridge = fixture.directory("bridge")
        (bridge / "session").symlink_to(group / "session", target_is_directory=True)
        (fixture.directory("first/sessions") / "group").symlink_to(bridge, target_is_directory=True)
        (fixture.directory("second/sessions") / "group").symlink_to(group, target_is_directory=True)
        for kind in ("daily", "session"):
            expected = self.load(fixture, "kimi", key, [second], kind)
            self.assert_nonempty_report(expected, kind)
            rows = "daily" if kind == "daily" else "sessions"
            self.assertEqual(expected[rows][0]["modelsUsed"], ["gpt-5"])
            self.assertEqual(self.load(fixture, "kimi", key, [first], kind)[rows][0]["modelsUsed"], ["gpt-4o"])
            for roots in ([first, second], [second, first]):
                with self.subTest(report=kind, first=roots[0]):
                    self.assertEqual(self.load(fixture, "kimi", key, roots, kind), expected)

    def test_filtering_claude_by_project_never_reassigns_a_linked_transcript(self):
        fixture = ReportingFixture()
        self.addCleanup(fixture.cleanup)
        _, env, relative, _, lines = next(case for case in CASES if case[0] == "claude")
        root = fixture.directory("claude/native")
        original = root / relative
        original.parent.mkdir(parents=True)
        original.write_text("\n".join(lines) + "\n", encoding="utf-8")
        (root / "projects/alias").symlink_to(original.parent, target_is_directory=True)
        linked_dir = fixture.directory("claude/other/projects/by-file")
        (linked_dir / "alias.jsonl").symlink_to(original)
        for mode in ("daily", "session"):
            for project, expected in (("p", 100), ("alias", 0), ("by-file", 0)):
                with self.subTest(project=project, mode=mode):
                    result = run_command(
                        fixture, ["claude", mode, "--offline", "--json", "--project", project],
                        env={env: f"{linked_dir.parent.parent},{root}", "CCUSAGE_TEST_NOW": NOW},
                    )
                    self.assertEqual(result.returncode, 0, stderr_text(result))
                    self.assertEqual(json.loads(result.stdout)["totals"]["inputTokens"], expected)

    def test_dsh_superseded_generation_in_alias_directory_is_ignored(self):
        old = ("sessions/p/alias/session.v3.jsonl", DSH_OLD)
        self.check_cross_root_links(DSH_CASE, [old])


if __name__ == "__main__":
    unittest.main()
