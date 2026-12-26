import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from . import diff, history
from .cli import HarnessError, parse
from .models import Variant


class DiffTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(
            self.enterContext(tempfile.TemporaryDirectory(prefix="ccusage diff "))
        ).resolve()
        self.fixture = self.root / "fixture"
        self.fixture.mkdir()
        self.manifest = self.fixture / "golden-env.json"
        self.data = {
            "cwd": str(self.root),
            "env": {
                "HOME": str(self.root),
                "CCUSAGE_TEST_NOW": "20260101",
                "LOG_LEVEL": "0",
            },
            "seeded": ["HOME"],
            "window": {"since": "20260101", "until": "20260131"},
        }
        self.manifest.write_text(json.dumps(self.data))

    def test_cli(self):
        self.assertEqual(
            parse("diff-refs", ["HEAD", "--real", "HEAD"]).refs, ["HEAD"] * 2
        )
        for args in (
            ["a"],
            ["a", "b", "c"],
            ["--real", "--fixture", "a", "a", "b"],
            ["--jobs", "0", "a", "b"],
        ):
            with self.assertRaises(HarnessError):
                parse("diff-refs", args)

    def test_all_cli_reports(self):
        repo = Path(__file__).resolve().parents[4]
        cli = json.loads(
            (repo / "rust/crates/ccusage-cli-parser/src/cli-commands.json").read_text()
        )
        pages = {tuple(page["path"]): page.get("commands", []) for page in cli["pages"]}
        pages[()] = cli["root"]["commands"]
        expected = {
            p for p, children in pages.items() if not children and p[-1] != "statusline"
        }
        expected.update(
            (p[0], "weekly") for p in pages if len(p) == 2 and p[1] == "monthly"
        )

        def help_text(argv):
            names = [item["name"] for item in pages.get(tuple(argv[1:-1]), [])]
            if "monthly" in names and "weekly" not in names:
                names.append("weekly")
            return (
                ("COMMANDS:\n" + "\n".join(names) + "\n\nOPTIONS:").encode()
                if names
                else b"OPTIONS:"
            )

        with patch.object(diff, "checked", help_text):
            self.assertCountEqual(map(tuple, diff.commands("cli")), expected)

    def test_window_and_modes(self):
        with patch.object(diff, "commands", return_value=[["claude", "daily"]]):
            fixture = dict(diff.plan("cli", "20260101", "20260131", False))
            real = dict(diff.plan("cli", "20260101", "20260131", True))
        self.assertEqual(len(fixture), 7)
        self.assertEqual(
            fixture["claude-daily--table"],
            ["claude", "daily", "--offline", "--timezone", "UTC"],
        )
        self.assertEqual(
            fixture["claude-daily--json-window"][-4:],
            ["--since", "20260101", "--until", "20260131"],
        )
        self.assertTrue(all(a[-2:] == ["--until", "20260131"] for a in real.values()))
        self.assertIn("Asia/Tokyo", fixture["claude-daily--json-tz-tokyo"])
        for mode in ("calculate", "display"):
            self.assertEqual(
                fixture["claude-daily--json-mode-" + mode][-2:], ["--mode", mode]
            )

    def test_stale_fixture(self):
        self.assertEqual(diff.golden(self.fixture), self.data)
        for bad in (
            {"cwd": ""},
            {"seeded": []},
            {"window": {}},
            {"env": {"HOME": "/missing/ccusage-test-store"}},
        ):
            self.manifest.write_text(json.dumps(self.data | bad))
            with self.assertRaises(HarnessError):
                diff.golden(self.fixture)

    def test_clock_feature(self):
        for manifests, expected in [
            (["test-clock = []", None], ["test-clock"]),
            ([None, "test-clock = []"], ["ccusage-core/test-clock"]),
            ([None, None], []),
        ]:
            with patch.object(history, "git_file", side_effect=manifests):
                self.assertEqual(history.clock_feature(self.root, "HEAD"), expected)
        self.assertNotEqual(
            history.build_key("abc", ["ccusage-core/test-clock"]),
            history.build_key("abc", []),
        )

    def test_classification(self):
        a = diff.Run("a", 0, b"1", b"")
        b = diff.Run("b", 0, b"2", b"")
        self.assertEqual(diff.classify([a, a], [a, a], False)[0], "PASS")
        self.assertEqual(diff.classify([a, b], [b, b], False)[0], "UNSTABLE")
        self.assertEqual(diff.classify([a, a], [a, b], False)[0], "FAIL")

    def binary(self, name, body):
        path = self.root / name
        path.write_text(
            r"""#!/bin/sh
if [ "$1" = --help ]; then printf 'COMMANDS:\n  daily  Show\n  telemetry  Manage\n\n'; exit 0; fi
if [ "$2" = --help ]; then exit 0; fi
[ "$TZ" = UTC ] && [ "$COLUMNS" = 200 ] && [ -z "$LOG_LEVEL" ] && [ "$HOME" = "$PWD" ] || exit 28
"""
            + body
            + "\n"
        )
        path.chmod(0o700)
        return str(path)

    def compare(self, left, right, *flags, pinned=False):
        output = io.StringIO()
        variants = [
            Variant(
                name, self.binary(name, body), feature="test-clock" if pinned else ""
            )
            for name, body in [("base", left), ("head", right)]
        ]
        options = parse(
            "diff-refs",
            [
                "base",
                "head",
                "--fixture",
                str(self.fixture),
                "--output-dir",
                str(self.root / "results"),
                "--jobs",
                "2",
                *flags,
            ],
        )
        with (
            patch.object(diff, "resolve_variants", return_value=variants),
            contextlib.redirect_stdout(output),
        ):
            status = diff.diff(options)
        return status, output.getvalue()

    def test_pinned_clock(self):
        command = '[ "$CCUSAGE_TEST_NOW" = 20260101 ]'
        self.assertEqual(self.compare(command, command, pinned=True)[0], 0)

    def test_stderr_and_unpinned_clock(self):
        command = '[ -z "$CCUSAGE_TEST_NOW" ] || exit 29; echo ok'
        self.assertEqual(
            self.compare(command, command + "; echo noise >&2", "--allow-stderr-diff")[
                0
            ],
            0,
        )
        status, output = self.compare(command, command + "; echo noise >&2")
        self.assertEqual(status, 1)
        self.assertIn("stderr differs", output)

    def test_raw_difference_is_preserved(self):
        status, output = self.compare(
            """echo '{"a":1,"b":2}'""", """echo '{"b":2,"a":1}'"""
        )
        self.assertEqual(status, 1)
        self.assertIn("| 7 | 0 | 7 | 0 | 0 |", output)
        self.assertIn('-{"a":1', output)
        self.assertTrue((self.root / "results/daily--json/base-2.stdout").is_file())

    def test_repeated_failures(self):
        status, output = self.compare("exit 3", "exit 3")
        self.assertEqual(status, 2)
        self.assertIn("| 7 | 0 | 0 | 0 | 7 |", output)

    def test_unstable_reference(self):
        status, output = self.compare("echo $$", "echo ok")
        self.assertEqual(status, 2)
        self.assertIn("base-2.stdout", output)
