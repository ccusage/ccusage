"""Check the streamed updates and cross-file replays emitted by Claude Code."""

import json
import os
import unittest

from test_reporting_contracts import ReportingFixture, claude_record, run_command, stderr_text


def event(second, tokens, *, request=None, side=False, session="session-a", **extra):
    row = json.loads(claude_record(
        f"2026-01-02T10:00:{second:02d}.000Z", session=session, message="gateway",
        input_tokens=tokens, output_tokens=2, cache_creation=0, cache_read=0,
    ))
    if request is None:
        del row["requestId"]
    else:
        row["requestId"] = request
    row["isSidechain"] = side
    return json.dumps({**row, **extra})


class ClaudeReplayTests(unittest.TestCase):
    def setUp(self):
        self.fixture = ReportingFixture()
        self.addCleanup(self.fixture.cleanup)

    def write(self, *rows, name="project/session-a.jsonl"):
        self.fixture.write_records("claude/projects/" + name, rows)

    def report(self, command="daily", *flags):
        result = run_command(self.fixture, ["claude", command, "--offline", "--json", "--mode", "display", *flags])
        self.assertEqual(result.returncode, 0, stderr_text(result))
        return json.loads(result.stdout)

    def test_timestamp_and_chain_link_two_previous_records(self):
        self.write(
            event(0, 100, uuid="a1", parentUuid=None),
            event(1, 100),
            event(1, 100, uuid="a2", parentUuid="a1"),
        )
        self.assertEqual(self.report()["totals"]["totalTokens"], 102)

    def test_discarded_sidechain_does_not_claim_the_request_in_another_session(self):
        self.write(
            event(1, 100, session="session-b"),
            event(1, 200, request="one", side=True, session="session-b"),
            event(1, 200, request="one", side=True),
        )
        self.assertEqual(self.report()["totals"]["totalTokens"], 304)

    def test_requestless_winner_can_still_be_absorbed_by_its_parent(self):
        self.write(event(2, 100, side=True), event(1, 10), event(3, 200, request="one"))
        self.assertEqual(self.report()["totals"]["totalTokens"], 202)

    def test_request_copy_bridges_an_independent_replay(self):
        self.write(
            event(1, 100, request="one", session="session-b"),
            event(2, 200, request="two", side=True),
            event(3, 10, request="one"),
            event(4, 20, request="two", side=True),
        )
        self.assertEqual(self.report()["totals"]["totalTokens"], 102)

    def test_adjacent_blocks_remain_addressable_by_both_timestamps(self):
        self.write(
            event(0, 100, uuid="a1", parentUuid=None),
            event(1, 100, uuid="a2", parentUuid="a1"),
            event(1, 101),
        )
        self.assertEqual(self.report()["totals"]["totalTokens"], 103)

    def test_transcript_below_projects_without_a_directory(self):
        self.write(event(1, 10), name="loose.jsonl")
        session, = self.report("session")["sessions"]
        self.assertEqual((session["sessionId"], session["projectPath"]), ("loose.jsonl", "Unknown Project"))
        self.assertEqual(list(self.report("daily", "--instances")["projects"]), ["loose.jsonl"])

    def test_deeply_nested_session_uses_the_parent_directory(self):
        self.write(event(1, 10), name="project/a/b/session.jsonl")
        session, = self.report("session")["sessions"]
        self.assertEqual((session["sessionId"], session["projectPath"]), ("b", os.path.join("project", "a")))
        self.assertEqual(list(self.report("daily", "--instances")["projects"]), ["project"])

    def test_subagents_keep_the_parent_session_in_nested_projects(self):
        self.write(event(1, 10), name="project/a/b/subagents/nested/agent.jsonl")
        session, = self.report("session")["sessions"]
        self.assertEqual((session["sessionId"], session["projectPath"]), ("b", os.path.join("project", "a")))
