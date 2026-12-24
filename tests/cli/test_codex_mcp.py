"""End-to-end Codex statusline MCP tests ported from codex_statusline_mcp.rs."""

import json
import os
import queue
import subprocess
import sys
import threading
import time
import unittest
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from codex_cases.support import (  # noqa: E402
    DEFAULT_TEST_NOW,
    Fixture,
    binary,
    compact_json,
    hermetic_env,
    run_hermetic,
)

THREAD_UUID = "01a0bb8c-c7c0-7630-9d82-860b875930f0"
OTHER_THREAD_UUID = "01a0cc9d-d8d1-8741-ae93-971c986041a1"
REVERT_UUID = "01a0ddae-e9e2-9852-bf04-a21d097152b2"
LATE_REVERT_UUID = "01a0eebf-fa03-a963-c015-b32e208263c3"
LOADING_TEXT = "Codex | Loading usage..."
MILLIS_PER_DAY = 86_400_000
_MISSING = object()


def parse_utc_millis(text):
    parsed = datetime.fromisoformat(text.replace("Z", "+00:00"))
    return int(parsed.timestamp()) * 1000


def format_rfc3339_millis(millis):
    seconds, remainder = divmod(millis, 1000)
    parsed = datetime.fromtimestamp(seconds, tz=timezone.utc)
    return parsed.strftime("%Y-%m-%dT%H:%M:%S") + f".{remainder:03d}Z"


def rollout_stamp(timestamp):
    replaced = timestamp.replace(":", "-")
    suffix = ".000Z"
    if replaced.endswith(suffix):
        return replaced[:-len(suffix)]
    return timestamp


def usage(timestamp, input_tokens, output_tokens):
    return compact_json({
        "timestamp": timestamp,
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": {
                "model": "gpt-5",
                "last_token_usage": {
                    "input_tokens": input_tokens,
                    "output_tokens": output_tokens,
                    "total_tokens": input_tokens + output_tokens,
                },
            },
        },
    })


def rollout(thread_id, timestamp, usage_events):
    lines = [
        compact_json({
            "timestamp": timestamp,
            "type": "session_meta",
            "payload": {"id": thread_id},
        }),
        *usage_events,
    ]
    return "\n".join(lines)


def native_usage_fixture(fixture):
    fixture.write_file("codex/sessions/.keep", "")
    now_ms = parse_utc_millis(DEFAULT_TEST_NOW)
    base = (now_ms // MILLIS_PER_DAY) * MILLIS_PER_DAY + 12 * 60 * 60 * 1000
    yesterday = base - MILLIS_PER_DAY
    today = base
    tomorrow = base + MILLIS_PER_DAY
    reverted = yesterday + 1000
    for timestamp in [yesterday, today, tomorrow]:
        date_start = (timestamp // MILLIS_PER_DAY) * MILLIS_PER_DAY
        for thread_id, hour in [(THREAD_UUID, 12), (OTHER_THREAD_UUID, 13)]:
            event_at = date_start + hour * 60 * 60 * 1000
            timestamp_text = format_rfc3339_millis(event_at)
            file_stamp = rollout_stamp(timestamp_text)
            event = usage(timestamp_text, 100, 50)
            fixture.write_file(
                f"codex/sessions/rollout-{file_stamp}-{thread_id}.jsonl",
                rollout(thread_id, timestamp_text, [event]),
            )
    reverted_text = format_rfc3339_millis(reverted)
    file_stamp = rollout_stamp(reverted_text)
    new_usage = usage(reverted_text, 100, 50)
    fixture.write_file(
        f"codex/sessions/rollout-{file_stamp}-{THREAD_UUID}_{REVERT_UUID}.jsonl",
        rollout(THREAD_UUID, reverted_text, [new_usage]),
    )


def read_resource(request_id, thread):
    return {
        "jsonrpc": "2.0",
        "id": request_id,
        "method": "resources/read",
        "params": {
            "uri": "ui://ccusage/codex-statusline",
            "_meta": {
                "com.openai/codex-statusline-state": {"thread": {"id": thread}}
            },
        },
    }


def read_resource_with_model(request_id, thread, model):
    return {
        "jsonrpc": "2.0",
        "id": request_id,
        "method": "resources/read",
        "params": {
            "uri": "ui://ccusage/codex-statusline",
            "_meta": {
                "com.openai/codex-statusline-state": {
                    "thread": {"id": thread, "model": model}
                }
            },
        },
    }


def run_mcp(fixture, requests):
    return run_mcp_raw(
        fixture,
        [compact_json(request) for request in requests],
        [],
    )


def run_mcp_raw(fixture, requests, args):
    argv = [
        "codex",
        "statusline",
        "--mcp",
        "--offline",
        "--timezone",
        "UTC",
        *args,
    ]
    output = run_hermetic(
        fixture,
        argv,
        env_extra={"CODEX_HOME": str(fixture.path("codex"))},
        input_bytes="".join(f"{request}\n" for request in requests).encode("utf-8"),
    )
    stderr = output.stderr.decode("utf-8", errors="replace")
    if output.returncode != 0:
        raise AssertionError(stderr)
    if output.stderr != b"":
        raise AssertionError(stderr)
    stdout = output.stdout.decode("utf-8")
    lines = stdout.split("\n")
    if lines and lines[-1] == "":
        lines.pop()
    replies = []
    for line in lines:
        if line.endswith("\r"):
            line = line[:-1]
        try:
            replies.append(json.loads(line))
        except ValueError as error:
            raise AssertionError("stdout must contain only JSON-RPC") from error
    return replies


class McpProcess:
    def __init__(self, fixture, args, stderr=subprocess.DEVNULL):
        env = hermetic_env(fixture, {"CODEX_HOME": str(fixture.path("codex"))})
        argv = [
            str(binary()),
            "codex",
            "statusline",
            "--mcp",
            "--offline",
            "--timezone",
            "UTC",
            *args,
        ]
        self.child = subprocess.Popen(
            argv,
            cwd=str(fixture.path("cwd")),
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=stderr,
            bufsize=0,
        )
        self.stdin = self.child.stdin
        self._stdout = queue.Queue()
        self._reader = threading.Thread(
            target=self._pump, args=(self.child.stdout,), daemon=True
        )
        self._reader.start()

    def _pump(self, stream):
        try:
            while True:
                raw = stream.readline()
                if not raw:
                    break
                if raw.endswith(b"\n"):
                    raw = raw[:-1]
                if raw.endswith(b"\r"):
                    raw = raw[:-1]
                try:
                    line = raw.decode("utf-8")
                except UnicodeDecodeError:
                    self._stdout.put(("error", None))
                    continue
                self._stdout.put(("line", line))
        except (OSError, ValueError):
            self._stdout.put(("error", None))
        finally:
            self._stdout.put(("eof", None))

    def _write_request(self, request):
        if self.stdin is None:
            raise AssertionError("MCP stdin is still open")
        data = (compact_json(request) + "\n").encode("utf-8")
        try:
            self.stdin.write(data)
            self.stdin.flush()
        except (BrokenPipeError, OSError) as error:
            raise AssertionError("write MCP request") from error

    def _next_line(self):
        try:
            kind, payload = self._stdout.get(timeout=5)
        except queue.Empty as error:
            raise TimeoutError(
                "MCP server did not reply within 5 seconds: Timeout"
            ) from error
        if kind != "line":
            raise AssertionError("MCP stdout could not be read")
        return payload

    def read_resource_value(self, request):
        self._write_request(request)
        line = self._next_line()
        try:
            reply = json.loads(line)
        except ValueError as error:
            raise AssertionError("stdout must contain JSON-RPC") from error
        if "error" in reply:
            raise AssertionError(f"unexpected MCP error: {reply}")
        try:
            text = reply["result"]["contents"][0]["text"]
        except (KeyError, IndexError, TypeError) as error:
            raise AssertionError(
                "resource read must return a text content block"
            ) from error
        if not isinstance(text, str):
            raise AssertionError("resource read must return a text content block")
        try:
            return json.loads(text)
        except ValueError as error:
            raise AssertionError("resource text must contain JSON") from error

    def read_resource_line(self, request_id, thread_id):
        return self.read_resource_line_with(request_id, thread_id)

    def read_resource_line_with(self, request_id, thread_id, model=_MISSING):
        started = time.monotonic()
        while True:
            if model is _MISSING:
                request = read_resource(request_id, thread_id)
            else:
                request = read_resource_with_model(request_id, thread_id, model)
            value = self.read_resource_value(request)
            if not isinstance(value, str):
                raise AssertionError(
                    f"expected a statusline string, got {compact_json(value)}"
                )
            if value != LOADING_TEXT:
                return value
            if time.monotonic() - started >= 5:
                raise AssertionError("Codex statusline remained in the loading state")
            time.sleep(0.01)

    def read_resource_line_until(self, request_id, thread_id, expected):
        started = time.monotonic()
        while True:
            value = self.read_resource_value(read_resource(request_id, thread_id))
            if not isinstance(value, str):
                raise AssertionError(
                    f"expected a statusline string, got {compact_json(value)}"
                )
            if value == LOADING_TEXT:
                raise AssertionError("A ready thread returned to the loading state")
            if value == expected:
                return value
            if time.monotonic() - started >= 5:
                raise AssertionError(
                    f"Codex statusline did not reach expected output {expected!r}; "
                    f"latest output: {value!r}"
                )
            time.sleep(0.01)

    def read_resource_line_with_model(self, request_id, thread_id, model):
        return self.read_resource_line_with(request_id, thread_id, model=model)

    def stdout_disconnected(self):
        try:
            kind, _payload = self._stdout.get(timeout=5)
        except queue.Empty:
            return False
        return kind == "eof"

    def finish(self):
        if self.stdin is not None:
            try:
                self.stdin.close()
            except OSError:
                pass
            self.stdin = None
        started = time.monotonic()
        while True:
            status = self.child.poll()
            if status is not None:
                if status != 0:
                    raise AssertionError(
                        f"MCP server exited with exit status: {status}"
                    )
                return
            if time.monotonic() - started >= 5:
                raise AssertionError("MCP server did not exit within 5 seconds")
            time.sleep(0.01)

    def close(self):
        if self.stdin is not None:
            try:
                self.stdin.close()
            except OSError:
                pass
            self.stdin = None
        if self.child.poll() is None:
            self.child.kill()
        try:
            self.child.wait(timeout=5)
        except subprocess.TimeoutExpired:
            pass
        self._reader.join(timeout=5)
        if self.child.stdout is not None:
            try:
                self.child.stdout.close()
            except OSError:
                pass


class CodexStatuslineMcpTests(unittest.TestCase):
    def test_native_resource_keeps_valid_usage_when_another_rollout_is_corrupt(self):
        with Fixture() as fixture:
            native_usage_fixture(fixture)
            fixture.write_file("codex/sessions/bad.jsonl.zst", "corrupt-rollout-canary")
            process = McpProcess(fixture, ["--no-cost"])
            try:
                self.assertEqual(
                    process.read_resource_line(1, THREAD_UUID),
                    "Codex | Session: 600 tokens | Today: 300 tokens",
                )
                process.finish()
            finally:
                process.close()

    def test_native_fork_parent_warning_stays_off_stdout(self):
        with Fixture() as fixture:
            fixture.write_file(
                "codex/sessions/unrelated.jsonl.zst", "corrupt rollout"
            )
            fixture.write_file(
                f"codex/sessions/rollout-2000-01-01T12-00-00-{THREAD_UUID}.jsonl",
                "\n".join([
                    compact_json({
                        "type": "session_meta",
                        "timestamp": "2000-01-01T12:00:00Z",
                        "payload": {
                            "id": THREAD_UUID,
                            "forked_from_id": OTHER_THREAD_UUID,
                        },
                    }),
                    usage("2000-01-01T11:59:00Z", 100, 50),
                    usage("2000-01-01T12:01:00Z", 100, 50),
                ]),
            )
            fixture.write_file(
                f"codex/sessions/rollout-2000-01-01T11-00-00-{OTHER_THREAD_UUID}.jsonl.zst",
                "corrupt parent",
            )
            stderr_path = fixture.path("stderr.log")
            with open(stderr_path, "wb") as stderr_file:
                process = McpProcess(fixture, ["--no-cost"], stderr=stderr_file)
                try:
                    self.assertEqual(
                        process.read_resource_line(1, THREAD_UUID),
                        "Codex | Session: 300 tokens | Today: 0 tokens",
                    )
                    process.finish()
                    self.assertTrue(process.stdout_disconnected())
                finally:
                    process.close()
            stderr = stderr_path.read_text(encoding="utf-8")
            warning = (
                "WARN  codex: could not read the parent rollout for 1 forked session. "
                "Replayed usage may be counted twice."
            )
            self.assertEqual(
                sum(1 for line in stderr.splitlines() if line == warning),
                1,
                stderr,
            )

    def test_native_resource_emits_warnings_when_they_change(self):
        with Fixture() as fixture:
            native_usage_fixture(fixture)
            corrupt = fixture.write_file(
                "codex/sessions/bad.jsonl.zst", "corrupt rollout"
            )
            stderr_path = fixture.path("stderr.log")
            with open(stderr_path, "wb") as stderr_file:
                process = McpProcess(fixture, ["--no-cost"], stderr=stderr_file)
                try:
                    process.read_resource_line(1, THREAD_UUID)
                    process.read_resource_line(2, OTHER_THREAD_UUID)
                    first_warnings = stderr_path.read_text(encoding="utf-8")
                    self.assertEqual(
                        first_warnings.count("WARN  codex: skipped "),
                        1,
                        first_warnings,
                    )
                    corrupt.unlink()
                    process.read_resource_line(3, REVERT_UUID)
                    corrupt.write_text("corrupt rollout", encoding="utf-8")
                    process.read_resource_line(4, LATE_REVERT_UUID)
                    process.finish()
                finally:
                    process.close()
            stderr = stderr_path.read_text(encoding="utf-8")
            self.assertEqual(stderr.count("WARN  codex: skipped "), 2, stderr)

    def test_advertises_a_native_codex_statusline_resource_over_stdio(self):
        with Fixture() as fixture:
            fixture.write_file("codex/sessions/.keep", "")
            replies = run_mcp(
                fixture,
                [
                    {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "initialize",
                        "params": {
                            "protocolVersion": "2025-06-18",
                            "capabilities": {},
                            "clientInfo": {"name": "codex-test", "version": "1"},
                        },
                    },
                    {"jsonrpc": "2.0", "method": "notifications/initialized"},
                    {
                        "jsonrpc": "2.0",
                        "id": "tools",
                        "method": "tools/list",
                        "params": {},
                    },
                    {"jsonrpc": "2.0", "id": 3, "method": "ping"},
                ],
            )
            self.assertEqual(len(replies), 3, "notifications must not produce replies")
            self.assertEqual(replies[0]["result"]["protocolVersion"], "2025-06-18")
            self.assertEqual(
                replies[0]["result"]["capabilities"],
                {"tools": {}, "resources": {}},
            )
            self.assertEqual(replies[1]["id"], "tools")
            tools = replies[1]["result"]["tools"]
            self.assertEqual(len(tools), 1)
            self.assertEqual(tools[0]["name"], "ccusage_codex_statusline")
            self.assertEqual(tools[0]["_meta"]["ui"]["visibility"], ["app"])
            self.assertEqual(
                tools[0]["_meta"]["openai/ui"]["entrypoints"],
                [
                    {
                        "type": "statusline",
                        "resourceUri": "ui://ccusage/codex-statusline",
                    }
                ],
            )
            self.assertEqual(replies[2], {"jsonrpc": "2.0", "id": 3, "result": {}})

    def test_reports_protocol_errors_and_keeps_serving_valid_requests(self):
        with Fixture() as fixture:
            fixture.write_file("codex/sessions/.keep", "")
            replies = run_mcp_raw(
                fixture,
                [
                    "{broken-json}",
                    compact_json({"jsonrpc": "2.0", "id": 1, "method": "unknown"}),
                    compact_json({
                        "jsonrpc": "2.0",
                        "id": 2,
                        "method": "resources/read",
                        "params": {"uri": "file:///private"},
                    }),
                    compact_json(read_resource(3, "not-a-thread-uuid")),
                    compact_json(
                        {"jsonrpc": "2.0", "method": "notifications/cancelled"}
                    ),
                    compact_json(
                        {"jsonrpc": "2.0", "id": "still-running", "method": "ping"}
                    ),
                ],
                [],
            )
            self.assertEqual(len(replies), 5)
            for reply, code in zip(replies, [-32700, -32601, -32602, -32602]):
                self.assertEqual(reply["error"]["code"], code)
            self.assertEqual(replies[0]["id"], None)
            self.assertEqual(
                replies[4],
                {"jsonrpc": "2.0", "id": "still-running", "result": {}},
            )

    def test_rejects_unknown_tools_as_invalid_params(self):
        with Fixture() as fixture:
            fixture.write_file("codex/sessions/.keep", "")
            replies = run_mcp(
                fixture,
                [
                    {
                        "jsonrpc": "2.0",
                        "id": "bad-tool",
                        "method": "tools/call",
                        "params": {"name": "unknown"},
                    }
                ],
            )
            self.assertEqual(replies[0]["id"], "bad-tool")
            self.assertEqual(replies[0]["error"]["code"], -32602)

    def test_native_resources_show_logical_session_and_global_today_usage(self):
        with Fixture() as fixture:
            native_usage_fixture(fixture)
            config = fixture.write_file(
                "ccusage.json",
                """{"codex":{"commands":{"statusline":{
            "pricingOverrides":{"gpt-5":{"inputCostPerToken":0.01,"outputCostPerToken":0.02}}
        }}}}""",
            )
            process = McpProcess(
                fixture,
                [
                    "--config",
                    str(config),
                    "--since",
                    "20990101",
                    "--until",
                    "20990101",
                ],
            )
            try:
                self.assertEqual(
                    process.read_resource_line(1, THREAD_UUID),
                    "Codex | Est. $8.00 session / $4.00 today | 600 tokens",
                )
                self.assertEqual(
                    process.read_resource_line(2, OTHER_THREAD_UUID),
                    "Codex | Est. $6.00 session / $4.00 today | 450 tokens",
                )
                self.assertEqual(
                    process.read_resource_value(read_resource(3, None)),
                    None,
                )
                process.finish()
            finally:
                process.close()

    def test_native_resource_keeps_last_usage_through_append_and_delete(self):
        stamp = "2000-01-01T12:00:00Z"
        first = "Codex | Session: 150 tokens | Today: 0 tokens"
        appended = "Codex | Session: 450 tokens | Today: 0 tokens"
        empty = "Codex | Session: 0 tokens | Today: 0 tokens"
        with Fixture() as fixture:
            path = fixture.write_file(
                f"codex/sessions/rollout-2000-01-01T12-00-00-{THREAD_UUID}.jsonl",
                rollout(THREAD_UUID, stamp, [usage(stamp, 100, 50)]),
            )
            process = McpProcess(fixture, ["--no-cost"])
            try:
                def assert_ready(start, expected):
                    for index in range(start, start + 25):
                        request = read_resource(index, THREAD_UUID)
                        self.assertEqual(process.read_resource_value(request), expected)

                self.assertEqual(
                    process.read_resource_value(read_resource(1, THREAD_UUID)), LOADING_TEXT
                )
                self.assertEqual(process.read_resource_line(2, THREAD_UUID), first)
                assert_ready(3, first)
                with path.open("a", encoding="utf-8") as handle:
                    handle.write("\n" + usage("2000-01-01T13:00:00Z", 200, 100) + "\n")
                process.read_resource_line_until(30, THREAD_UUID, appended)
                assert_ready(31, appended)
                path.unlink()
                process.read_resource_line_until(60, THREAD_UUID, empty)
                assert_ready(61, empty)
                process.finish()
            finally:
                process.close()

    def test_today_filters_stale_files_without_filtering_the_requested_session(self):
        with Fixture() as fixture:
            stamp = "2026-11-19T12:00:00Z"
            for name, thread_id, tokens, fresh in [
                ("2000/01/01", THREAD_UUID, 110, False),
                ("undated", OTHER_THREAD_UUID, 220, False),
                ("archive", OTHER_THREAD_UUID, 330, True),
                ("2026/11/19", OTHER_THREAD_UUID, 440, False),
                ("2100/01/01", OTHER_THREAD_UUID, 550, True),
            ]:
                path = fixture.write_file(
                    f"codex/sessions/{name}/rollout-2026-11-19T12-00-00-{thread_id}.jsonl",
                    rollout(thread_id, stamp, [usage(stamp, tokens, 0)]),
                )
                modified = parse_utc_millis(stamp if fresh else "2000-01-01T00:00:00Z") // 1000
                os.utime(path, (modified, modified))

            process = McpProcess(fixture, ["--no-cost"])
            try:
                self.assertEqual(
                    process.read_resource_line(1, THREAD_UUID),
                    "Codex | Session: 110 tokens | Today: 770 tokens",
                )
                process.finish()
            finally:
                process.close()

    def test_native_resource_keeps_ready_lines_for_alternating_threads(self):
        with Fixture() as fixture:
            native_usage_fixture(fixture)
            process = McpProcess(fixture, ["--no-cost"])
            try:
                self.assertEqual(
                    process.read_resource_line(1, THREAD_UUID),
                    "Codex | Session: 600 tokens | Today: 300 tokens",
                )
                self.assertEqual(
                    process.read_resource_line(2, OTHER_THREAD_UUID),
                    "Codex | Session: 450 tokens | Today: 300 tokens",
                )
                self.assertEqual(
                    process.read_resource_value(read_resource(3, THREAD_UUID)),
                    "Codex | Session: 600 tokens | Today: 300 tokens",
                )
                process.finish()
            finally:
                process.close()

    def test_native_resource_refreshes_cached_usage_after_a_new_revert_rollout(self):
        with Fixture() as fixture:
            native_usage_fixture(fixture)
            process = McpProcess(fixture, ["--no-cost"])
            try:
                self.assertEqual(
                    process.read_resource_line(1, THREAD_UUID),
                    "Codex | Session: 600 tokens | Today: 300 tokens",
                )
                now_ms = parse_utc_millis(DEFAULT_TEST_NOW)
                date_start = (now_ms // MILLIS_PER_DAY) * MILLIS_PER_DAY
                timestamp = date_start + 14 * 60 * 60 * 1000
                timestamp_text = format_rfc3339_millis(timestamp)
                file_stamp = rollout_stamp(timestamp_text)
                new_usage = usage(timestamp_text, 200, 100)
                fixture.write_file(
                    f"codex/sessions/rollout-{file_stamp}-{THREAD_UUID}_{LATE_REVERT_UUID}.jsonl",
                    rollout(THREAD_UUID, timestamp_text, [new_usage]),
                )
                expected = "Codex | Session: 900 tokens | Today: 600 tokens"
                self.assertEqual(
                    process.read_resource_line_until(2, THREAD_UUID, expected),
                    expected,
                )
                process.finish()
            finally:
                process.close()

    def test_native_resource_refreshes_cached_cost_after_the_configured_tier_changes(self):
        timestamp = "2000-01-01T12:00:00Z"
        event = compact_json({
            "timestamp": timestamp,
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": {
                    "model": "gpt-5.6-sol",
                    "last_token_usage": {
                        "input_tokens": 10000,
                        "total_tokens": 10000,
                    },
                },
            },
        })
        with Fixture() as fixture:
            fixture.write_file("codex/config.toml", "service_tier = 'standard'")
            fixture.write_file(
                f"codex/sessions/rollout-2000-01-01T12-00-00-{THREAD_UUID}.jsonl",
                rollout(THREAD_UUID, timestamp, [event]),
            )
            process = McpProcess(fixture, [])
            try:
                self.assertEqual(
                    process.read_resource_line(1, THREAD_UUID),
                    "Codex | Est. $0.04 session / $0.00 today | 10,000 tokens",
                )
                fixture.write_file("codex/config.toml", "service_tier = 'fast'")
                expected = (
                    "Codex | Est. $0.08 session / $0.00 today | 10,000 tokens"
                )
                self.assertEqual(
                    process.read_resource_line_until(2, THREAD_UUID, expected),
                    expected,
                )
                process.finish()
            finally:
                process.close()

    def test_native_resources_support_no_cost_and_empty_usage(self):
        with Fixture() as fixture:
            native_usage_fixture(fixture)
            process = McpProcess(fixture, ["--no-cost"])
            try:
                self.assertEqual(
                    process.read_resource_line(1, THREAD_UUID),
                    "Codex | Session: 600 tokens | Today: 300 tokens",
                )
                process.finish()
            finally:
                process.close()
        with Fixture() as empty:
            empty.write_file("codex/sessions/.keep", "")
            process = McpProcess(empty, [])
            try:
                self.assertEqual(
                    process.read_resource_line(1, THREAD_UUID),
                    "Codex | Est. $0.00 session / $0.00 today | 0 tokens",
                )
                process.finish()
            finally:
                process.close()
            process = McpProcess(empty, ["--no-cost"])
            try:
                self.assertEqual(
                    process.read_resource_line(1, THREAD_UUID),
                    "Codex | Session: 0 tokens | Today: 0 tokens",
                )
                process.finish()
            finally:
                process.close()

    def test_native_resource_prefixes_the_sanitized_model_and_reasoning_level(self):
        with Fixture() as fixture:
            native_usage_fixture(fixture)
            process = McpProcess(fixture, ["--no-cost"])
            try:
                self.assertEqual(
                    process.read_resource_line_with_model(
                        1,
                        THREAD_UUID,
                        {
                            "display_name": "GPT-5\ninjected",
                            "reasoning_level": "high",
                        },
                    ),
                    "🤖 GPT-5\\ninjected (high) | Session: 600 tokens | Today: 300 tokens",
                )
                process.finish()
            finally:
                process.close()

    def test_stops_waiting_when_the_provider_sends_no_reply(self):
        with Fixture() as fixture:
            fixture.write_file("codex/sessions/.keep", "")
            process = McpProcess(fixture, [])
            try:
                with self.assertRaises(TimeoutError) as caught:
                    process.read_resource_value(
                        {"jsonrpc": "2.0", "method": "notifications/initialized"}
                    )
                self.assertIn(
                    "MCP server did not reply within 5 seconds: Timeout",
                    str(caught.exception),
                )
            finally:
                process.close()


if __name__ == "__main__":
    unittest.main()
