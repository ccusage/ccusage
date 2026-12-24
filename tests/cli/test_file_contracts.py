"""Black-box file discovery, recovery and mtime contracts for Claude and Codex."""

import datetime
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

try:
    BINARY = Path(os.environ["CCUSAGE_BIN"]).resolve(strict=True)
except (KeyError, FileNotFoundError) as exc:
    raise RuntimeError("CCUSAGE_BIN must point at a ccusage binary") from exc

HERMETIC_DIRS = (
    "cwd",
    "home",
    "xdg-config",
    "xdg-data",
    "xdg-cache",
    "tmp",
    "claude",
    "codex",
)
TEST_NOW = "2026-01-02T12:00:00Z"
EPOCH = datetime.datetime(1970, 1, 1, tzinfo=datetime.timezone.utc)
POSIX_SYMLINKS = os.name == "posix"
CLAUDE_DAILY = ["claude", "daily", "--offline", "--timezone", "UTC"]
CODEX_DAILY = ["codex", "daily", "--offline", "--timezone", "UTC"]


def compact_json(value):
    return json.dumps(value, separators=(",", ":"))


def instant(timestamp):
    return datetime.datetime.fromisoformat(timestamp.replace("Z", "+00:00"))


def set_modified(path, timestamp):
    delta = instant(timestamp) - EPOCH
    nanoseconds = (
        (delta.days * 86_400 + delta.seconds) * 1_000_000_000
        + delta.microseconds * 1_000
    )
    os.utime(path, ns=(nanoseconds, nanoseconds))


def claude_record(
    timestamp,
    *,
    session="session-a",
    identifier=None,
    input_tokens=100,
    output_tokens=20,
    cache_creation=0,
    cache_read=0,
    cost=1.0,
    model="claude-sonnet-4-20250514",
):
    message = {
        "role": "assistant",
        "model": model,
        "usage": {
            "input_tokens": input_tokens,
            "output_tokens": output_tokens,
            "cache_creation_input_tokens": cache_creation,
            "cache_read_input_tokens": cache_read,
        },
    }
    record = {
        "type": "assistant",
        "timestamp": timestamp,
        "sessionId": session,
        "version": "2.0.14",
        "message": message,
        "costUSD": cost,
    }
    if identifier is not None:
        message["id"] = identifier
        record["requestId"] = f"request-{identifier}"
    return compact_json(record)


def codex_usage(timestamp, *, input_tokens=100, output_tokens=20, model="gpt-5"):
    return compact_json({
        "timestamp": timestamp,
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": {
                "model": model,
                "last_token_usage": {
                    "input_tokens": input_tokens,
                    "cached_input_tokens": 0,
                    "output_tokens": output_tokens,
                    "reasoning_output_tokens": 0,
                    "total_tokens": input_tokens + output_tokens,
                },
            },
        },
    })


class FileContractFixture:
    def __init__(self):
        self._directory = tempfile.TemporaryDirectory(
            prefix="ccusage-file-contracts-"
        )
        self.root = Path(self._directory.name).resolve()
        for relative in HERMETIC_DIRS:
            (self.root / relative).mkdir(parents=True, exist_ok=True)

    def cleanup(self):
        self._directory.cleanup()

    def path(self, relative):
        path = self.root / relative
        if not path.resolve().is_relative_to(self.root):
            raise ValueError(f"invalid fixture path {relative}")
        return path

    def directory(self, relative):
        path = self.path(relative)
        path.mkdir(parents=True, exist_ok=True)
        return path.resolve()

    def write_text(self, relative, contents):
        path = self.path(relative)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(contents, encoding="utf-8")
        return path.resolve()

    def write_lines(self, relative, lines):
        return self.write_text(relative, "\n".join(lines))

    def symlink(self, relative, target_relative):
        link = self.root / relative
        target = self.path(target_relative)
        if not target.exists():
            raise ValueError(f"symlink target does not exist: {target_relative}")
        resolved_target = target.resolve(strict=True)
        if not resolved_target.is_relative_to(self.root):
            raise ValueError(
                f"symlink target escapes fixture root: {target_relative}"
            )
        if not link.resolve(strict=False).parent.is_relative_to(self.root):
            raise ValueError(f"symlink location escapes fixture root: {relative}")
        link.parent.mkdir(parents=True, exist_ok=True)
        os.symlink(str(resolved_target), str(link))
        return link


def run_command(fixture, args, *, env=None):
    root = fixture.root
    environment = {
        "HOME": str(root / "home"),
        "USERPROFILE": str(root / "home"),
        "XDG_CONFIG_HOME": str(root / "xdg-config"),
        "XDG_DATA_HOME": str(root / "xdg-data"),
        "XDG_CACHE_HOME": str(root / "xdg-cache"),
        "TMPDIR": str(root / "tmp"),
        "CLAUDE_CONFIG_DIR": str(root / "claude"),
        "CODEX_HOME": str(root / "codex"),
        "TZ": "UTC",
        "NO_COLOR": "1",
        "DO_NOT_TRACK": "1",
        "CCUSAGE_TELEMETRY_DISABLED": "1",
        "CCUSAGE_TEST_NOW": TEST_NOW,
        "LOG_LEVEL": "0",
        "COLUMNS": "200",
    }
    if "TZDIR" in os.environ:
        environment["TZDIR"] = os.environ["TZDIR"]
    if env:
        for key, value in env.items():
            if value is None:
                environment.pop(key, None)
            else:
                environment[key] = str(value)
    return subprocess.run(
        [str(BINARY), *[str(arg) for arg in args]],
        cwd=root / "cwd",
        env=environment,
        input=b"",
        capture_output=True,
        timeout=30,
    )


def stdout_text(result):
    return result.stdout.decode("utf-8")


def stderr_text(result):
    return result.stderr.decode("utf-8", errors="replace")


class FileContractTestCase(unittest.TestCase):
    def fixture(self):
        fixture = FileContractFixture()
        self.addCleanup(fixture.cleanup)
        return fixture


@unittest.skipUnless(POSIX_SYMLINKS, "requires Unix symlinks")
class SymlinkTraversalContractTests(FileContractTestCase):
    def test_claude_follows_symlinked_files_and_directories_once(self):
        fixture = self.fixture()
        fixture.write_lines(
            "claude/projects/project-a/session-main.jsonl",
            [claude_record(
                "2026-01-02T10:00:00.000Z",
                session="session-main",
                input_tokens=100,
                output_tokens=20,
            )],
        )
        fixture.write_lines(
            "tmp/claude-store/linked-file-target.jsonl",
            [claude_record(
                "2026-01-02T10:01:00.000Z",
                session="session-file",
                input_tokens=200,
                output_tokens=30,
            )],
        )
        fixture.write_lines(
            "tmp/claude-store/tree/session-tree.jsonl",
            [claude_record(
                "2026-01-02T10:02:00.000Z",
                session="session-tree",
                input_tokens=300,
                output_tokens=40,
            )],
        )
        fixture.symlink(
            "claude/projects/project-a/alias-file.jsonl",
            "tmp/claude-store/linked-file-target.jsonl",
        )
        fixture.symlink(
            "claude/projects/project-a/alias-file-copy.jsonl",
            "tmp/claude-store/linked-file-target.jsonl",
        )
        fixture.symlink(
            "claude/projects/project-a/linked-tree",
            "tmp/claude-store/tree",
        )
        fixture.symlink(
            "claude/projects/project-b/linked-tree-copy",
            "tmp/claude-store/tree",
        )
        result = run_command(fixture, CLAUDE_DAILY + ["--json"])
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        report = json.loads(stdout_text(result))
        self.assertEqual(report["totals"]["totalTokens"], 690)
        self.assertEqual(report["totals"]["inputTokens"], 600)
        self.assertEqual(report["totals"]["outputTokens"], 90)
        self.assertEqual(
            [(row["date"], row["totalTokens"]) for row in report["daily"]],
            [("2026-01-02", 690)],
        )

    def test_claude_repeated_alias_roots_are_deduplicated(self):
        fixture = self.fixture()
        fixture.write_lines(
            "claude/projects/project-a/session-root.jsonl",
            [claude_record(
                "2026-01-02T10:00:00.000Z",
                session="session-root",
                input_tokens=400,
                output_tokens=50,
            )],
        )
        fixture.symlink("tmp/claude-alias", "claude")
        root = fixture.root
        claude_alias = root / "tmp" / "claude-alias"
        config_dirs = " , ".join([
            str(root / "claude"),
            str(root / "claude" / "./"),
            str(root / "claude" / "projects"),
            str(claude_alias),
            str(root / "claude"),
            "",
        ])
        result = run_command(
            fixture,
            CLAUDE_DAILY + ["--json"],
            env={"CLAUDE_CONFIG_DIR": config_dirs},
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        report = json.loads(stdout_text(result))
        self.assertEqual(report["totals"]["totalTokens"], 450)
        self.assertEqual(report["totals"]["inputTokens"], 400)
        self.assertEqual(report["totals"]["outputTokens"], 50)

    def test_claude_symlink_loops_terminate_without_duplicates(self):
        fixture = self.fixture()
        fixture.write_lines(
            "claude/projects/project-a/session-loop.jsonl",
            [claude_record(
                "2026-01-02T10:00:00.000Z",
                session="session-loop",
                input_tokens=10,
                output_tokens=2,
            )],
        )
        fixture.directory("claude/projects/project-b")
        fixture.symlink("claude/projects/project-a/back", "claude/projects")
        fixture.symlink(
            "claude/projects/project-a/self", "claude/projects/project-a"
        )
        fixture.symlink(
            "claude/projects/project-a/to-b", "claude/projects/project-b"
        )
        fixture.symlink(
            "claude/projects/project-b/to-a", "claude/projects/project-a"
        )
        result = run_command(
            fixture,
            CLAUDE_DAILY + ["--json"],
            env={"LOG_LEVEL": "3"},
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        report = json.loads(stdout_text(result))
        self.assertEqual(report["totals"]["totalTokens"], 12)
        self.assertEqual(report["totals"]["inputTokens"], 10)
        self.assertEqual(report["totals"]["outputTokens"], 2)

    def test_codex_follows_symlinked_files_and_directories_once(self):
        fixture = self.fixture()
        fixture.write_lines(
            "codex/sessions/2026/01/02/rollout-main.jsonl",
            [codex_usage(
                "2026-01-02T10:00:00.000Z",
                input_tokens=100,
                output_tokens=20,
            )],
        )
        fixture.write_lines(
            "tmp/codex-store/rollout-target.jsonl",
            [codex_usage(
                "2026-01-02T10:01:00.000Z",
                input_tokens=200,
                output_tokens=30,
            )],
        )
        fixture.write_lines(
            "tmp/codex-store/tree/2026/01/02/rollout-tree.jsonl",
            [codex_usage(
                "2026-01-02T10:02:00.000Z",
                input_tokens=300,
                output_tokens=40,
            )],
        )
        fixture.symlink(
            "codex/sessions/2026/01/02/rollout-alias.jsonl",
            "tmp/codex-store/rollout-target.jsonl",
        )
        fixture.symlink(
            "codex/sessions/2026/01/02/rollout-alias-copy.jsonl",
            "tmp/codex-store/rollout-target.jsonl",
        )
        fixture.symlink(
            "codex/sessions/linked-tree",
            "tmp/codex-store/tree",
        )
        fixture.symlink(
            "codex/sessions/linked-tree-copy",
            "tmp/codex-store/tree",
        )
        result = run_command(fixture, CODEX_DAILY + ["--json"])
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        report = json.loads(stdout_text(result))
        self.assertEqual(report["totals"]["totalTokens"], 690)
        self.assertEqual(report["totals"]["inputTokens"], 600)
        self.assertEqual(report["totals"]["outputTokens"], 90)
        self.assertEqual(
            [(row["date"], row["totalTokens"]) for row in report["daily"]],
            [("2026-01-02", 690)],
        )

    def test_codex_repeated_alias_roots_are_deduplicated(self):
        fixture = self.fixture()
        fixture.write_lines(
            "codex/sessions/2026/01/02/rollout-main.jsonl",
            [codex_usage(
                "2026-01-02T10:00:00.000Z",
                input_tokens=400,
                output_tokens=50,
            )],
        )
        fixture.write_lines(
            "codex/archived_sessions/2026/01/02/rollout-archived.jsonl",
            [codex_usage(
                "2026-01-02T10:01:00.000Z",
                input_tokens=200,
                output_tokens=30,
            )],
        )
        fixture.symlink("tmp/codex-alias", "codex")
        root = fixture.root
        codex_alias = root / "tmp" / "codex-alias"
        codex_homes = " , ".join([
            str(root / "codex"),
            str(root / "codex" / "./"),
            str(root / "codex" / "sessions"),
            str(root / "codex" / "archived_sessions"),
            str(codex_alias),
            str(root / "codex"),
            "",
        ])
        result = run_command(
            fixture,
            CODEX_DAILY + ["--json"],
            env={"CODEX_HOME": codex_homes},
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        report = json.loads(stdout_text(result))
        self.assertEqual(report["totals"]["totalTokens"], 680)
        self.assertEqual(report["totals"]["inputTokens"], 600)
        self.assertEqual(report["totals"]["outputTokens"], 80)

    def test_codex_symlink_loops_terminate_without_duplicates(self):
        fixture = self.fixture()
        fixture.write_lines(
            "codex/sessions/2026/01/02/rollout-loop.jsonl",
            [codex_usage(
                "2026-01-02T10:00:00.000Z",
                input_tokens=10,
                output_tokens=2,
            )],
        )
        fixture.symlink(
            "codex/sessions/2026/01/02/back", "codex/sessions"
        )
        fixture.symlink(
            "codex/sessions/2026/01/02/self",
            "codex/sessions/2026/01/02",
        )
        result = run_command(
            fixture,
            CODEX_DAILY + ["--json"],
            env={"LOG_LEVEL": "3"},
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        report = json.loads(stdout_text(result))
        self.assertEqual(report["totals"]["totalTokens"], 12)
        self.assertEqual(report["totals"]["inputTokens"], 10)
        self.assertEqual(report["totals"]["outputTokens"], 2)


class MalformedRecordRecoveryContractTests(FileContractTestCase):
    def test_claude_recovers_after_malformed_and_partially_complete_records(self):
        fixture = self.fixture()
        partial_usage = compact_json({
            "timestamp": "2026-01-02T10:01:30.000Z",
            "sessionId": "session-malformed",
            "message": {
                "role": "assistant",
                "id": "message-partial",
                "model": "claude-sonnet-4-20250514",
                "usage": {"input_tokens": 40},
            },
        })
        transcript = fixture.write_lines(
            "claude/projects/project-a/session-malformed.jsonl",
            [
                claude_record(
                    "2026-01-02T10:00:00.000Z",
                    session="session-malformed",
                    identifier="message-before",
                    input_tokens=100,
                    output_tokens=20,
                ),
                claude_record(
                    "not-a-timestamp",
                    session="session-bad-timestamp",
                    identifier="message-bad-timestamp",
                    input_tokens=999,
                    output_tokens=1,
                ),
                claude_record(
                    "2026-01-02T10:01:00.000Z",
                    session="session-bad-usage",
                    identifier="message-bad-usage",
                    input_tokens="bad",
                    output_tokens=5,
                ),
                '{"message":{"usage":{"input_tokens":10}}',
                partial_usage,
                claude_record(
                    "2026-01-02T10:02:00.000Z",
                    session="session-malformed",
                    identifier="message-after",
                    input_tokens=300,
                    output_tokens=40,
                ),
                '{"timestamp":"2026-01-02T10:03:00.000Z","message":{"usage":{"input_tok',
            ],
        )
        expected_warnings = (
            "WARN  claude: skipped 1 record in 1 input (invalid timestamp)\n"
            "WARN  claude: skipped 4 records in 1 input (invalid data)\n"
        )
        for log_level, expected_stderr in (
            ("3", expected_warnings),
            ("0", ""),
        ):
            with self.subTest(log_level=log_level):
                result = run_command(
                    fixture,
                    CLAUDE_DAILY + ["--json"],
                    env={"LOG_LEVEL": log_level},
                )
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(stderr_text(result), expected_stderr)
                report = json.loads(stdout_text(result))
                self.assertEqual(report["totals"]["totalTokens"], 460)
                self.assertEqual(report["totals"]["inputTokens"], 400)
                self.assertEqual(report["totals"]["outputTokens"], 60)
                self.assertEqual(
                    [
                        (row["date"], row["totalTokens"])
                        for row in report["daily"]
                    ],
                    [("2026-01-02", 460)],
                )
        self.assertTrue(transcript.exists())

    def test_codex_recovers_after_malformed_and_partially_complete_records(self):
        fixture = self.fixture()
        recovered = compact_json({
            "type": "event_msg",
            "timestamp": "2026-01-02T10:02:00.000Z",
            "payload": {
                "type": "token_count",
                "model": {},
                "model_name": 7,
                "metadata": "x",
                "info": {
                    "model": [],
                    "last_token_usage": {
                        "input_tokens": 300,
                        "output_tokens": 40,
                    },
                },
            },
        })
        fixture.write_lines(
            "codex/sessions/2026/01/02/rollout-malformed.jsonl",
            [
                codex_usage(
                    "2026-01-02T10:00:00.000Z",
                    input_tokens=100,
                    output_tokens=20,
                ),
                '{"type" :',
                '{"type":"event_msg","payload":{"type":"token_count","info":{"secret":',
                recovered,
                '{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":999',
            ],
        )
        expected_warnings = (
            "WARN  codex: skipped 2 records in 1 input (invalid data)\n"
        )
        for log_level, expected_stderr in (
            ("3", expected_warnings),
            ("0", ""),
        ):
            with self.subTest(log_level=log_level):
                result = run_command(
                    fixture,
                    CODEX_DAILY + ["--json"],
                    env={"LOG_LEVEL": log_level},
                )
                self.assertEqual(result.returncode, 0, stderr_text(result))
                self.assertEqual(stderr_text(result), expected_stderr)
                report = json.loads(stdout_text(result))
                self.assertEqual(report["totals"]["totalTokens"], 460)
                self.assertEqual(report["totals"]["inputTokens"], 400)
                self.assertEqual(report["totals"]["outputTokens"], 60)
                self.assertEqual(
                    [
                        (row["date"], row["totalTokens"])
                        for row in report["daily"]
                    ],
                    [("2026-01-02", 460)],
                )

    def test_codex_recovers_headless_usage_with_malformed_optional_fields(self):
        fixture = self.fixture()
        fixture.write_lines(
            "codex/sessions/2026/01/02/rollout-headless.jsonl",
            [compact_json({
                "type": "turn.completed",
                "timestamp": False,
                "model": {"name": "unexpected"},
                "usage": {
                    "input_tokens": 120,
                    "cached_input_tokens": 20,
                    "output_tokens": 30,
                    "total_tokens": 150,
                },
            })],
        )
        result = run_command(fixture, CODEX_DAILY + ["--json"])
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        report = json.loads(stdout_text(result))
        self.assertEqual(report["totals"]["totalTokens"], 150)
        self.assertEqual(report["totals"]["inputTokens"], 100)
        self.assertEqual(report["totals"]["outputTokens"], 30)
        self.assertEqual(report["totals"]["cacheReadTokens"], 20)


class MtimeBoundaryContractTests(FileContractTestCase):
    def test_restored_claude_usage_survives_nested_and_exact_tail_boundaries(self):
        fixture = self.fixture()
        old = "2025-12-20T00:00:00.000Z"
        current = "2026-01-02T10:00:00.000Z"
        old_line = compact_json({"sessionId": "session-a", "timestamp": old}) + "\n"
        line = claude_record(current, identifier="live")
        wrapper = compact_json({
            "type": "progress", "sessionId": "session-a", "timestamp": old,
            "data": {"message": json.loads(line)},
        }).replace('"data"', r'"d\u0061ta"').replace('"usage"', r'"us\u0061ge"')
        tail = line + "\n" + old_line
        for suffix in (
            wrapper, tail.ljust(16_385), tail.ljust(65_540),
            tail.ljust(16_386), tail.ljust(16_385 + len(line) // 2),
            (wrapper + "\r\n" + old_line).ljust(16_385 + len(wrapper) - 1),
        ):
            file = fixture.write_text("claude/projects/a/session-a.jsonl", old_line + suffix)
            set_modified(file, old)
            for report in ("daily", "session"):
                with self.subTest(report=report, tail=len(suffix)):
                    result = run_command(fixture, [
                        "claude", report, "--since", "20260102", "--timezone", "UTC",
                        "--offline", "--json",
                    ])
                    self.assertEqual(result.returncode, 0, stderr_text(result))
                    self.assertEqual(json.loads(result.stdout)["totals"]["totalTokens"], 120)

    def test_progress_fork_copies_do_not_revive_stale_transcripts(self):
        fixture = self.fixture()
        old = "2025-12-20T00:00:00.000Z"
        message = json.loads(claude_record("2026-01-02T10:00:00.000Z", identifier="live"))
        for explicit in (True, False):
            effective = "explicit" if explicit else "child"
            for parent in ("other", effective):
                with self.subTest(explicit=explicit, parent=parent):
                    wrapper = {
                        "type": "progress", "timestamp": old, "data": {"message": message},
                        "forkedFrom": {"sessionId": parent},
                    }
                    if explicit:
                        wrapper["sessionId"] = effective
                    file = fixture.write_lines("claude/projects/a/child.jsonl", [
                        compact_json({"sessionId": "child", "timestamp": old}),
                        compact_json(wrapper),
                        '{"message":{"usage":{"input_tokens":10}}',
                        "{}",
                    ])
                    set_modified(file, old)
                    result = run_command(fixture, [
                        "claude", "daily", "--since", "20260102", "--timezone", "UTC",
                        "--offline", "--json", "--debug",
                    ], env={"LOG_LEVEL": "0"})
                    self.assertEqual(result.returncode, 0, stderr_text(result))
                    expected = 120 if parent == effective else 0
                    self.assertEqual(json.loads(result.stdout)["totals"]["totalTokens"], expected)
                    self.assertEqual("child.jsonl:3" in stderr_text(result), parent == effective)

    def test_claude_since_margin_and_stale_tail_boundaries(self):
        fixture = self.fixture()
        malformed_line = '{"message":{"usage":{"input_tokens":10}}'
        projects = "claude/projects/project-a"
        exact_threshold = "2026-01-01T00:00:00.000Z"
        before_threshold = "2025-12-31T23:59:59.999Z"

        live_exact = fixture.write_lines(
            f"{projects}/live-exact.jsonl",
            [claude_record(
                "2026-01-02T10:00:00.000Z",
                session="session-live-exact",
                identifier="message-live-exact",
                input_tokens=100,
                output_tokens=20,
            )],
        )
        set_modified(live_exact, exact_threshold)

        stale_in_window = fixture.write_lines(
            f"{projects}/stale-in-window.jsonl",
            [claude_record(
                "2026-01-02T10:01:00.000Z",
                session="session-stale-window",
                identifier="message-stale-window",
                input_tokens=200,
                output_tokens=30,
            )],
        )
        set_modified(stale_in_window, before_threshold)

        boundary_read = fixture.write_lines(
            f"{projects}/boundary-read.jsonl",
            [
                claude_record(
                    "2025-12-31T12:00:00.000Z",
                    session="session-boundary-read",
                    identifier="message-boundary-read",
                    input_tokens=1,
                    output_tokens=1,
                ),
                malformed_line,
            ],
        )
        set_modified(boundary_read, exact_threshold)

        boundary_pruned = fixture.write_lines(
            f"{projects}/boundary-pruned.jsonl",
            [
                claude_record(
                    "2025-12-31T12:00:00.000Z",
                    session="session-boundary-pruned",
                    identifier="message-boundary-pruned",
                    input_tokens=1,
                    output_tokens=1,
                ),
                malformed_line,
            ],
        )
        set_modified(boundary_pruned, before_threshold)

        stale_tail_threshold = fixture.write_lines(
            f"{projects}/stale-tail-threshold.jsonl",
            [
                claude_record(
                    "2026-01-01T00:00:00.000Z",
                    session="session-tail-threshold",
                    identifier="message-tail-threshold",
                    input_tokens=1,
                    output_tokens=1,
                ),
                malformed_line,
            ],
        )
        set_modified(stale_tail_threshold, before_threshold)

        bounded = CLAUDE_DAILY + [
            "--since", "20260102",
            "--until", "20260102",
            "--json",
        ]
        debug = run_command(
            fixture,
            bounded + ["--debug"],
            env={"LOG_LEVEL": "0"},
        )
        self.assertEqual(debug.returncode, 0, stderr_text(debug))
        debug_stderr = stderr_text(debug)
        self.assertIn(
            f"claude: invalid data: {boundary_read}:2:",
            debug_stderr,
        )
        self.assertIn(
            f"claude: invalid data: {stale_tail_threshold}:2:",
            debug_stderr,
        )
        self.assertNotIn(str(boundary_pruned), debug_stderr)
        self.assertEqual(len(debug_stderr.splitlines()), 2, debug_stderr)
        report = json.loads(stdout_text(debug))
        self.assertEqual(report["totals"]["totalTokens"], 350)
        self.assertEqual(report["totals"]["inputTokens"], 300)
        self.assertEqual(report["totals"]["outputTokens"], 50)
        self.assertEqual(
            [(row["date"], row["totalTokens"]) for row in report["daily"]],
            [("2026-01-02", 350)],
        )

        warned = run_command(
            fixture,
            bounded,
            env={"LOG_LEVEL": "3"},
        )
        self.assertEqual(warned.returncode, 0, stderr_text(warned))
        self.assertEqual(
            stderr_text(warned),
            "WARN  claude: skipped 2 records in 2 inputs (invalid data)\n",
        )
        self.assertEqual(
            json.loads(stdout_text(warned))["totals"]["totalTokens"],
            350,
        )

        quiet = run_command(
            fixture,
            bounded,
            env={"LOG_LEVEL": "0"},
        )
        self.assertEqual(quiet.returncode, 0, stderr_text(quiet))
        self.assertEqual(stderr_text(quiet), "")
        self.assertEqual(
            json.loads(stdout_text(quiet))["totals"]["totalTokens"],
            350,
        )

    def test_codex_since_mtime_boundaries_and_resumed_dated_paths(self):
        fixture = self.fixture()
        dated = fixture.write_lines(
            "codex/sessions/2026/01/02/rollout-dated.jsonl",
            [codex_usage(
                "2026-01-02T10:00:00.000Z",
                input_tokens=100,
                output_tokens=20,
            )],
        )
        set_modified(dated, "2025-01-01T00:00:00.000Z")

        undated_boundary = fixture.write_lines(
            "codex/sessions/custom-at-boundary.jsonl",
            [codex_usage(
                "2026-01-02T10:01:00.000Z",
                input_tokens=200,
                output_tokens=30,
            )],
        )
        set_modified(undated_boundary, "2026-01-02T00:00:00.000Z")

        undated_before = fixture.write_lines(
            "codex/sessions/custom-before-boundary.jsonl",
            [codex_usage(
                "2026-01-02T10:02:00.000Z",
                input_tokens=300,
                output_tokens=40,
            )],
        )
        set_modified(undated_before, "2026-01-01T23:59:59.999Z")

        resumed_boundary = fixture.write_lines(
            "codex/sessions/2026/01/01/rollout-resumed.jsonl",
            [codex_usage(
                "2026-01-02T10:03:00.000Z",
                input_tokens=400,
                output_tokens=50,
            )],
        )
        set_modified(resumed_boundary, "2026-01-02T00:00:00.000Z")

        resumed_before = fixture.write_lines(
            "codex/sessions/2026/01/01/rollout-resumed-before.jsonl",
            [codex_usage(
                "2026-01-02T10:04:00.000Z",
                input_tokens=500,
                output_tokens=60,
            )],
        )
        set_modified(resumed_before, "2026-01-01T23:59:59.999Z")

        result = run_command(
            fixture,
            CODEX_DAILY + [
                "--since", "20260102",
                "--until", "20260102",
                "--json",
            ],
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        report = json.loads(stdout_text(result))
        self.assertEqual(report["totals"]["totalTokens"], 800)
        self.assertEqual(report["totals"]["inputTokens"], 700)
        self.assertEqual(report["totals"]["outputTokens"], 100)
        self.assertEqual(
            [(row["date"], row["totalTokens"]) for row in report["daily"]],
            [("2026-01-02", 800)],
        )

    def test_codex_until_path_date_slack_boundary(self):
        fixture = self.fixture()
        fixture.write_lines(
            "codex/sessions/2026/01/02/rollout-day.jsonl",
            [codex_usage(
                "2026-01-02T10:00:00.000Z",
                input_tokens=100,
                output_tokens=0,
            )],
        )
        fixture.write_lines(
            "codex/sessions/2026/01/03/rollout-next-day.jsonl",
            [codex_usage(
                "2026-01-02T10:01:00.000Z",
                input_tokens=10,
                output_tokens=0,
            )],
        )
        fixture.write_lines(
            "codex/sessions/2026/01/04/rollout-too-late.jsonl",
            [codex_usage(
                "2026-01-02T10:02:00.000Z",
                input_tokens=700,
                output_tokens=0,
            )],
        )
        result = run_command(
            fixture,
            CODEX_DAILY + [
                "--since", "20260102",
                "--until", "20260102",
                "--json",
            ],
        )
        self.assertEqual(result.returncode, 0, stderr_text(result))
        self.assertEqual(stderr_text(result), "")
        report = json.loads(stdout_text(result))
        self.assertEqual(report["totals"]["totalTokens"], 110)
        self.assertEqual(report["totals"]["inputTokens"], 110)
        self.assertEqual(
            [(row["date"], row["totalTokens"]) for row in report["daily"]],
            [("2026-01-02", 110)],
        )


if __name__ == "__main__":
    unittest.main()
