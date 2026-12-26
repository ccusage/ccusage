import contextlib
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from . import common, history, measure, performance
from .cli import HarnessError, Options, parse

SCRIPTS = Path(__file__).resolve().parents[1]
TOOL = "compare-pr-performance"


def sample(wall=100, cpu=100, rss=1024, instructions=None):
    return {"wall": wall, "cpu": cpu, "rss": rss, "instructions": instructions}


class PerformanceTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.args = [
            "--base-bin",
            "base",
            "--head-bin",
            "head",
            "--fixture-dir",
            str(self.root),
            "--codex-fixture-dir",
            str(self.root),
        ]
        self.variants = [
            {"label": name, "bin": name, "commit": ""} for name in ("base", "PR")
        ]

    def test_entrypoints_outside_repo(self):
        for tool in (TOOL, "bench-history", "diff-refs"):
            output = subprocess.check_output(
                [sys.executable, "-B", SCRIPTS / tool, "--help"],
                cwd=self.root,
                text=True,
            )
            self.assertIn(tool, output)

    def test_defaults_and_limits(self):
        opts = parse(TOOL, self.args)
        self.assertEqual(
            (opts.runs, opts.warmup, opts.threshold, opts.wall_threshold),
            (11, 2, 0.1, 0.08),
        )
        for args in (
            ["--runs", "2"],
            ["--wall-threshold", "0"],
            ["--threshold", "1"],
            ["--warmup", "-1"],
        ):
            with self.assertRaises(HarnessError):
                parse(TOOL, self.args + args)
        with self.assertRaises(HarnessError):
            parse(TOOL, [])

    def test_history_arguments(self):
        self.assertEqual(
            parse("bench-history", ["main", "--real", "HEAD"]).refs, ["main", "HEAD"]
        )
        for args in (
            ["main", "main"],
            ["--fixture-dir", "a", "main"],
            ["--grok-fixture-dir", "g", "main"],
            ["--runs", "1", "main"],
        ):
            with self.assertRaises(HarnessError):
                parse("bench-history", args)

    def test_formatting(self):
        self.assertEqual(common.duration(1000), "1.00s")
        self.assertEqual(common.duration(999), "999ms")
        self.assertEqual(performance.format_size(1536), "1.50 KiB")
        self.assertEqual(
            common.spread(common.summarize([1, 0.9, 1.2]), False), "1.00 (0.90–1.20)"
        )

    def test_fixture_isolation_and_spaces(self):
        env = common.fixture_env("a b", "c", "g", "tmp")
        argv = measure.env_argv(
            env, True, measure.measured_argv("/bin/a b", "claude daily")
        )
        self.assertEqual(argv[:2], ["env", "-i"])
        self.assertIn("CLAUDE_CONFIG_DIR=a b", argv)
        self.assertIn("GROK_HOME=g", argv)
        self.assertEqual(
            argv[-5:], ["/bin/a b", "claude", "daily", "--offline", "--json"]
        )

    def test_statistics(self):
        self.assertEqual(
            common.summarize([9, 1, 2, 4]),
            {"median": 3, "min": 1, "max": 9, "samples": 4},
        )
        self.assertEqual(common.summarize([9, 1, 2, 4, 7])["median"], 4)

    def test_consensus(self):
        for ratios, expected in [
            ([1.2] * 4 + [0.9], "regression"),
            ([0.7] * 5, "improvement"),
            ([1.3] * 4 + [0.9] * 3, "unchanged"),
            ([1] * 10 + [3], "unchanged"),
        ]:
            self.assertEqual(common.classify(ratios, 0.1), expected)

    def test_paired_ratios_and_wall_threshold(self):
        samples = [
            [sample(x) for x in group] for group in ([100, 200, 300], [109, 327, 218])
        ]
        result = common.compare(samples, 0, 1, Options(TOOL))
        self.assertAlmostEqual(result["wall"]["summary"]["median"], 1.09)
        self.assertEqual(result["wall"]["verdict"], "unchanged")
        samples[1] = [sample(x) for x in [109, 218, 327]]
        result = common.compare(samples, 0, 1, Options(TOOL))
        self.assertEqual(result["wall"]["verdict"], "regression")
        self.assertIsNone(result["instructions"])
        with self.assertRaises(HarnessError):
            common.compare([[], []], 0, 1, Options(TOOL))

    def test_fork_equivalence_and_skipped_work(self):
        shapes = {
            n: {"forks": 200, "label": n, "env": {}}
            for n in ("before", "indexed", "through")
        }

        def response(total, other):
            return subprocess.CompletedProcess(
                [],
                0,
                json.dumps({"totals": {"totalTokens": total, "inputTokens": other}}),
            )

        good = response(956800, 1)
        for bad in (response(0, 1), response(956800, 0)):
            with (
                patch.object(subprocess, "run", side_effect=[good, good, bad]),
                self.assertRaises(HarnessError),
            ):
                performance.fork_validation(self.variants, shapes, "home")

    def test_instructions_match_names_and_allow_missing_counters(self):
        rows = [
            {"name": "PR", "measurements": [{}]},
            {"name": "base", "measurements": [{"instructions": {"value": 42}}]},
        ]

        def export(argv, **kw):
            Path(argv[argv.index("--export-json") + 1]).write_text(
                json.dumps({"schema_version": 2, "results": rows})
            )
            return subprocess.CompletedProcess(argv, 0)

        with patch.object(subprocess, "run", side_effect=export):
            self.assertEqual(
                measure.instructions(self.variants, "daily", {}, True, "test"),
                [42, None],
            )
            rows.append(rows[0])
            with self.assertRaises(HarnessError):
                measure.instructions(self.variants, "daily", {}, True, "test")

    def test_timing_and_failed_command(self):
        result = measure.timed(["bash", "-c", "echo ok"], "sample")
        self.assertGreater(result["wall"], 0)
        self.assertGreater(result["rss"], 0)
        with self.assertRaisesRegex(HarnessError, "broken"):
            measure.timed(["bash", "-c", "echo broken >&2; exit 3"], "sample")

    def test_interleaving_and_warmup(self):
        order = []

        def run(argv, label):
            order.append(argv[2])
            return sample()

        with (
            patch.object(measure, "timed", run),
            patch.object(measure, "instructions", return_value=[42, None]) as counts,
        ):
            report = measure.run_measurement(
                self.variants,
                "daily",
                {},
                True,
                Options(TOOL, runs=3, warmup=1),
                "test",
            )
        counts.assert_called_once()
        self.assertEqual(
            order, ["base", "PR", "base", "PR", "PR", "base", "base", "PR"]
        )
        self.assertEqual([s["instructions"] for s in report["samples"][0]], [42] * 3)

    def test_report_and_github_warning(self):
        calls = []

        def run(variants, command, env, *args):
            calls.append((command, env.get("OPENCODE_DATA_DIR")))
            return {"command": command, "samples": [[sample()] * 3, [sample(120)] * 3]}

        for index in range(3):
            path = self.root / f"{index}.jsonl"
            path.touch()
            os.utime(path, (0, 86400 * index))
        args = self.args + [
            "--head-sha",
            "2" * 40,
            "--base-sha",
            "1" * 40,
            "--output",
            str(self.root / "report"),
        ]
        for option in {row["option"] for row in performance.fixtures()}:
            args.extend(["--" + option, str(self.root)])
        stdout = io.StringIO()
        with (
            patch.object(performance, "run_measurement", run),
            patch.object(performance, "fork_validation"),
            patch.dict(os.environ, GITHUB_ACTIONS="true"),
            contextlib.redirect_stdout(stdout),
        ):
            performance.run(parse(TOOL, args))
        report = (self.root / "report").read_text()
        self.assertTrue(
            report.startswith(
                (SCRIPTS / "testdata/perf-comment-header.txt").read_text()
            )
        )
        self.assertTrue(
            stdout.getvalue().startswith("::warning title=ccusage performance::")
        )
        self.assertIn("200 forks, through", report)
        self.assertIn("### Binary size", report)
        self.assertIn(("claude daily --since 19700102", None), calls)
        self.assertEqual(len(calls), 26)
        self.assertEqual(
            len({p for _, p in calls if p and p != str(self.root.resolve())}), 14
        )

    def test_history_counters(self):
        for count in (None, 42):
            result = {
                "command": "daily",
                "samples": [[sample(instructions=count)] * 3] * 2,
            }
            report = history.render_history(
                result, self.variants, Options("bench-history")
            )
            self.assertEqual("Instructions vs prev" in report, count is not None)

    def test_legacy_layout(self):
        self.assertEqual(
            history.compatibility(self.root, self.variants, None)[0], "legacy"
        )
        path = self.root / "archived_sessions/rollout-a.jsonl.zst"
        path.parent.mkdir()
        path.touch()
        warning = history.compatibility(self.root, self.variants, self.root)[2]
        self.assertIn("archived sessions", warning)
        self.assertIn("zstd", warning)

    def test_cache_lock_excludes_another_process(self):
        path = self.root / "lock"
        with history.file_lock(path):
            result = subprocess.run(
                [
                    sys.executable,
                    "-c",
                    "import fcntl,sys; fcntl.flock(open(sys.argv[1], 'a'), fcntl.LOCK_EX | fcntl.LOCK_NB)",
                    path,
                ],
                capture_output=True,
                check=False,
            )
            self.assertIn(b"BlockingIOError", result.stderr)
