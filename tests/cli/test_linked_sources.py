"""Linked agent sources must report the same usage as their direct paths."""

import contextlib
import errno
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

from matrix import invocation


@unittest.skipUnless(os.name == "posix", "requires Unix symlinks")
class LinkedSourceTests(unittest.TestCase):
    @contextlib.contextmanager
    def history(self, agent):
        binary = Path(os.environ["CCUSAGE_BIN"]).resolve(strict=True)
        with tempfile.TemporaryDirectory() as tmp, contextlib.ExitStack() as lifetime:
            root = Path(tmp).resolve()
            args, options = invocation(f"{agent}__daily__table", root, lifetime)

            def run(*extra):
                result = subprocess.run([binary, *args, *extra], capture_output=True, timeout=30, **options)
                self.assertEqual(result.returncode, 0, result.stderr)
                return result

            yield root, options["env"], run

    def test_linked_sources_preserve_daily_reports(self):
        for relative in (
            "claude/projects/-Users-dev-alpha/sess-alpha-1.jsonl",
            "cline/data/sessions/cli-beta",
            "cline/tasks/task-alpha",
            "codex/work",
            "codex/work/sessions",
            "codex/work/archived_sessions",
            "codex/work/sessions/2026/01/02/"
            "rollout-2026-01-02T09-00-00-88888888-8888-4888-8888-888888888888.jsonl.zst",
            "copilot/exporter/explicit.jsonl",
            "copilot/otel/cli/trace.jsonl",
            "copilot/session-state/session-alpha/events.jsonl",
            "dsh/home-a/sessions/--work-alpha--",
            "dsh/home-a/sessions/--work-alpha--/sess-alpha/session.v4.jsonl",
            "dsh/home-a/sessions/--work-beta--/sess-beta/session.v4.jsonl.zstd",
            "gemini/tmp",
            "gemini/tmp/proj-alpha/chats/session-bbbb2222.jsonl",
            "grok/sessions/%2Fwork%2Falpha/aaaaaaaa-0000-4000-8000-000000000001/updates.jsonl",
            "hermes/primary",
            "hermes/primary/state.db",
            "kimi/legacy",
            "kimi/legacy/sessions/group-a/session-old-1/wire.jsonl",
            "openclaw/state/agents/main/sessions/alpha.jsonl",
            "opencode/main/storage/message/ses-json-beta",
            "opencode/main/storage/message/ses-json-beta/msg-json-1.json",
            "pi/sessions",
            "pi/sessions/--Users-dev-lab--/lab-child-exact.jsonl",
            "qwen/primary/projects",
            "qwen/primary/projects/alpha/chats/session-a.jsonl",
        ):
            agent = relative.split("/", 1)[0]
            with self.subTest(path=relative), self.history(agent) as (root, env, run):
                if agent == "dsh":
                    env["DSH_HOME"] = str(root / "dsh/home-a")
                if relative == "copilot/exporter/explicit.jsonl":
                    (root / "copilot/otel/cli/trace.jsonl").unlink()

                expected_json = run("--json").stdout
                self.assertGreater(json.loads(expected_json)["totals"]["totalTokens"], 0)
                expected_table = run().stdout
                link = root / relative
                target = link.rename(root / "target")
                self.assertNotEqual(run("--json").stdout, expected_json)
                link.symlink_to(target, target_is_directory=target.is_dir())
                self.assertEqual(run("--json").stdout, expected_json)
                self.assertEqual(run().stdout, expected_table)

    def test_regular_compressed_log_precedes_linked_plain_copy(self):
        for agent, relative in (
            ("codex", "codex/work/sessions/2026/01/01/"
             "rollout-2026-01-01T05-00-00-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa.jsonl"),
            ("dsh", "dsh/home-a/sessions/--work-beta--/sess-beta/session.v4.jsonl"),
        ):
            with self.subTest(agent=agent), self.history(agent) as (root, _, run):
                plain = root / relative
                if agent == "dsh":
                    plain.write_text("{}\n", encoding="utf-8")
                both = run("--json").stdout
                target = plain.rename(root / "target")
                compressed = run("--json").stdout
                self.assertNotEqual(compressed, both)
                plain.symlink_to(target)
                self.assertEqual(run("--json").stdout, compressed)

    @contextlib.contextmanager
    def antigravity_layout(self):
        with self.history("antigravity") as (root, env, run):
            del env["ANTIGRAVITY_DATA_DIR"]
            env.update(ORCA_USER_DATA_PATH=str(root / "orca"), LOG_LEVEL="4")
            sessions = root / "orca/agy-sessions"
            sessions.parent.mkdir()

            def diagnostic(path=sessions):
                result = run("--json", "--debug")
                self.assertIn(b"antigravity: skipped 1 input (unreadable)", result.stderr)
                prefix = f"antigravity: unreadable: {path}: "
                lines = [s.removeprefix(prefix) for s in result.stderr.decode().splitlines() if s.startswith(prefix)]
                self.assertEqual(len(lines), 1, result.stderr)
                return lines[0]

            yield sessions, diagnostic

    def test_antigravity_reports_a_symlink_loop_in_a_wildcard_directory(self):
        with self.antigravity_layout() as (sessions, diagnostic):
            sessions.symlink_to(sessions, target_is_directory=True)
            line = diagnostic()
            self.assertTrue(line.startswith("cannot read directory: "), line)
            self.assertTrue(line.endswith(f"(os error {errno.ELOOP})"), line)
            self.assertIn("link", line.lower())

    def test_antigravity_reports_an_unreadable_wildcard_directory(self):
        if os.geteuid() == 0:
            self.skipTest("root ignores file permission bits")
        with self.antigravity_layout() as (sessions, diagnostic):
            slot = sessions / "slot"
            conversations = slot / "conversations"
            conversations.mkdir(parents=True)
            for directory in (sessions, sessions.parent, slot, conversations):
                with self.subTest(path=directory):
                    directory.chmod(0)
                    try:
                        line = diagnostic(conversations if directory in (slot, conversations) else sessions)
                    finally:
                        directory.chmod(0o700)
                    message = "cannot read directory"
                    if directory in (sessions.parent, slot):
                        message += ": Permission denied (os error 13)"
                    self.assertEqual(line, message)

    def test_configured_antigravity_root_reports_symlink_loop(self):
        with self.history("antigravity") as (root, env, run):
            loop = root / "loop"
            loop.symlink_to(loop, target_is_directory=True)
            env.update(ANTIGRAVITY_DATA_DIR=str(loop), LOG_LEVEL="4")
            stderr = run("--json", "--debug").stderr.decode()
            self.assertIn(f"antigravity: unreadable: {loop}: cannot read directory: ", stderr)
            self.assertIn(f"(os error {errno.ELOOP})", stderr)

    def test_invalid_configured_roots_are_reported_even_without_a_valid_directory(self):
        for agent, variable, valid in (("kilo", "KILO_DATA_DIR", "kilo/primary"), ("zcode", "ZCODE_HOME", "zcode/current")):
            with self.subTest(agent=agent), self.history(agent) as (root, env, run):
                bad = root / "file"
                bad.write_text("not a directory")
                missing = root / "missing"
                env.update({variable: str(root / valid), "LOG_LEVEL": "4"})
                expected = run("--json").stdout
                for mixed in (False, True):
                    paths = [missing, bad]
                    if mixed:
                        paths.insert(0, root / valid)
                    env[variable] = ",".join(map(str, paths))
                    result = run("--json", "--debug")
                    if mixed:
                        self.assertEqual(result.stdout, expected)
                    stderr = result.stderr.decode()
                    for path, reason in ((missing, "No such file or directory (os error 2)"), (bad, "not a directory")):
                        if agent == "kilo":
                            message = f"kilo: unreadable: {path}: Ignoring configured {variable} root: {reason}"
                        else:
                            message = f"Ignoring configured {variable} root {path}: {reason}"
                        self.assertEqual(stderr.splitlines().count(message), 1, stderr)
                    if agent == "kilo":
                        self.assertIn("WARN  kilo: skipped 2 inputs (unreadable)", stderr)
                    else:
                        self.assertNotIn("Ignoring configured", run("--json").stderr.decode())

    def test_zcode_reports_each_root_in_configuration_order_before_database_errors(self):
        with self.history("zcode") as (root, env, run):
            missing = root / "unknown"
            empty = root / "empty"
            empty.mkdir()
            folders = [root / "zcode" / name for name in ("dir-db", "no-session", "incomplete")]
            paths = [folders[0], missing, empty, missing, *folders[1:]]
            env.update(ZCODE_HOME=",".join(map(str, paths)), LOG_LEVEL="4")
            messages = run("--json", "--debug").stderr.decode().splitlines()
            reason = "No such file or directory (os error 2)"
            rejected = f"Ignoring configured ZCODE_HOME root {missing}: {reason}"
            self.assertEqual(messages[:4], [
                rejected, rejected,
                f"ZCode database is not a file: {folders[0]}/cli/db/db.sqlite",
                f"Unable to access ZCode database {empty}/cli/db/db.sqlite: {reason}",
            ])
            for folder, detail in zip(folders[1:], ("", ": missing model_usage: status")):
                prefix = f"zcode: unexpected shape: {folder}/cli/db/db.sqlite: "
                self.assertIn(f"{prefix}database schema is not supported{detail}", messages)


if __name__ == "__main__":
    unittest.main()
