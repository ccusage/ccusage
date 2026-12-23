"""Generate isolated synthetic histories for every ccusage adapter."""

from __future__ import annotations

import argparse
import json
import os
import shutil
import sqlite3
import sys
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Any, Callable, Dict, Iterable, List, Optional, Sequence, Tuple

AGENTS: Tuple[str, ...] = (
    "claude",
    "codex",
    "opencode",
    "amp",
    "droid",
    "codebuff",
    "hermes",
    "pi",
    "goose",
    "openclaw",
    "kilo",
    "copilot",
    "gemini",
    "antigravity",
    "kimi",
    "qwen",
    "grok",
    "zcode",
    "cline",
    "dsh",
)

SOURCE_ENVIRONMENTS: Dict[str, str] = {
    "claude": "CLAUDE_CONFIG_DIR",
    "codex": "CODEX_HOME",
    "opencode": "OPENCODE_DATA_DIR",
    "amp": "AMP_DATA_DIR",
    "droid": "DROID_SESSIONS_DIR",
    "codebuff": "CODEBUFF_DATA_DIR",
    "hermes": "HERMES_HOME",
    "pi": "PI_AGENT_DIR",
    "goose": "GOOSE_PATH_ROOT",
    "openclaw": "OPENCLAW_DIR",
    "kilo": "KILO_DATA_DIR",
    "copilot": "COPILOT_HOME",
    "gemini": "GEMINI_DATA_DIR",
    "antigravity": "ANTIGRAVITY_DATA_DIR",
    "kimi": "KIMI_DATA_DIR",
    "qwen": "QWEN_DATA_DIR",
    "grok": "GROK_HOME",
    "zcode": "ZCODE_HOME",
    "cline": "CLINE_DATA_DIR",
    "dsh": "DSH_HOME",
}

MODEL = "claude-sonnet-4-20250514"
START = datetime(2025, 12, 30, 0, 0, 0, tzinfo=timezone.utc)
STEP_SECONDS = 60
FIXED_MTIME = datetime(2026, 1, 2, 11, 0, 0, tzinfo=timezone.utc).timestamp()
EPOCH = datetime(1970, 1, 1, tzinfo=timezone.utc)


def environment(root: Path) -> Dict[str, str]:
    """Return absolute source overrides for a generated fixture root."""
    base = Path(root).expanduser().resolve()
    return {SOURCE_ENVIRONMENTS[agent]: str(base / agent) for agent in AGENTS}


def _instant(index: int) -> datetime:
    return START + timedelta(seconds=STEP_SECONDS * index)


def _format_instant(value: datetime) -> str:
    return value.astimezone(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


def _iso(index: int) -> str:
    return _format_instant(_instant(index))


def _seconds(index: int) -> int:
    delta = _instant(index) - EPOCH
    return delta.days * 86_400 + delta.seconds


def _epoch_ms(index: int) -> int:
    delta = _instant(index) - EPOCH
    return (delta.days * 86_400 + delta.seconds) * 1_000 + delta.microseconds // 1_000


def _tokens(index: int) -> Dict[str, int]:
    return {
        "input": 1_000 + index % 97,
        "output": 200 + index % 53,
        "cache_read": 300 + index % 41,
        "cache_create": 40 + index % 17,
        "reasoning": 10 + index % 23,
    }


def _cost(index: int) -> float:
    return round(0.01 + 0.001 * (index % 100), 6)


def _credits(index: int) -> float:
    return round(1.0 + 0.01 * (index % 100), 2)


def _write_text(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("x", encoding="utf-8", newline="\n") as handle:
        handle.write(text)
    os.utime(path, (FIXED_MTIME, FIXED_MTIME))


def _json_text(value: Any) -> str:
    return json.dumps(value, ensure_ascii=True, separators=(",", ":"))


def _write_json(path: Path, value: Any) -> None:
    _write_text(path, _json_text(value) + "\n")


def _write_jsonl(path: Path, rows: Iterable[Any]) -> None:
    _write_text(path, "\n".join(_json_text(row) for row in rows) + "\n")


def _run_database(path: Path, schema: Sequence[str], inserts: Sequence[Tuple[str, Sequence[Tuple[Any, ...]]]]) -> None:
    if path.exists():
        raise FileExistsError(f"refusing to overwrite existing database: {path}")
    path.parent.mkdir(parents=True, exist_ok=True)
    connection = sqlite3.connect(str(path))
    try:
        for statement in schema:
            connection.execute(statement)
        for statement, rows in inserts:
            connection.executemany(statement, rows)
        connection.commit()
    finally:
        connection.close()
    os.utime(path, (FIXED_MTIME, FIXED_MTIME))


def _uuid(index: int) -> str:
    value = index + 1
    return f"{value:08x}-0000-4000-8000-{value:012x}"


def _amp(source: Path, count: int) -> None:
    thread_id = "T-10000000-0000-4000-8000-000000000001"
    messages = []
    for index in range(count):
        tokens = _tokens(index)
        messages.append(
            {
                "role": "assistant",
                "messageId": index + 1,
                "usage": {
                    "model": MODEL,
                    "inputTokens": tokens["input"],
                    "outputTokens": tokens["output"],
                    "cacheCreationInputTokens": tokens["cache_create"],
                    "cacheReadInputTokens": tokens["cache_read"],
                    "credits": _credits(index),
                    "timestamp": _iso(index),
                },
            }
        )
    thread = {"id": thread_id, "title": "Synthetic benchmark thread", "messages": messages}
    _write_json(source / "threads" / f"{thread_id}.json", thread)


def _encode_varint(value: int, output: bytearray) -> None:
    while value >= 0x80:
        output.append((value & 0x7F) | 0x80)
        value >>= 7
    output.append(value)


def _varint_field(number: int, value: int) -> bytes:
    output = bytearray()
    _encode_varint(number << 3, output)
    _encode_varint(value, output)
    return bytes(output)


def _bytes_field(number: int, value: bytes) -> bytes:
    output = bytearray()
    _encode_varint((number << 3) | 2, output)
    _encode_varint(len(value), output)
    output.extend(value)
    return bytes(output)


def _antigravity_blob(index: int) -> bytes:
    tokens = _tokens(index)
    usage = b"".join(
        (
            _varint_field(1, 246),
            _varint_field(2, tokens["input"]),
            _varint_field(3, tokens["output"]),
            _varint_field(5, tokens["cache_read"]),
            _bytes_field(11, f"antigravity-resp-{index:06d}".encode("ascii")),
        )
    )
    timestamp = _varint_field(1, _seconds(index)) + _varint_field(2, 0)
    generation_info = _bytes_field(4, timestamp)
    chat_model = b"".join(
        (
            _varint_field(3, 246),
            _bytes_field(4, usage),
            _bytes_field(9, generation_info),
            _bytes_field(19, b"gemini-2.5-pro"),
        )
    )
    return _bytes_field(1, chat_model)


def _antigravity(source: Path, count: int) -> None:
    rows = [(index, _antigravity_blob(index)) for index in range(count)]
    _run_database(
        source / "conversations" / "antigravity-session.db",
        ("CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB NOT NULL)",),
        (("INSERT INTO gen_metadata (idx, data) VALUES (?, ?)", rows),),
    )


def _claude(source: Path, count: int) -> None:
    rows = []
    for index in range(count):
        tokens = _tokens(index)
        rows.append(
            {
                "type": "assistant",
                "timestamp": _iso(index),
                "sessionId": "claude-session-1",
                "version": "2.0.14",
                "requestId": f"claude-req-{index:06d}",
                "message": {
                    "role": "assistant",
                    "id": f"claude-msg-{index:06d}",
                    "model": MODEL,
                    "usage": {
                        "input_tokens": tokens["input"],
                        "output_tokens": tokens["output"],
                        "cache_creation_input_tokens": tokens["cache_create"],
                        "cache_read_input_tokens": tokens["cache_read"],
                    },
                },
                "costUSD": _cost(index),
                "uuid": f"claude-uuid-{index:06d}",
            }
        )
    _write_jsonl(source / "projects" / "-Users-dev-alpha" / "claude-session-1.jsonl", rows)


def _cline(source: Path, count: int) -> None:
    session_id = "cline-session-1"
    messages = []
    for index in range(count):
        tokens = _tokens(index)
        cache_read = tokens["cache_read"]
        cache_write = tokens["cache_create"]
        messages.append(
            {
                "role": "assistant",
                "ts": _epoch_ms(index),
                "id": f"cline-msg-{index:06d}",
                "modelInfo": {"id": MODEL, "provider": "anthropic"},
                "metrics": {
                    "inputTokens": tokens["input"] + cache_read + cache_write,
                    "outputTokens": tokens["output"],
                    "cacheReadTokens": cache_read,
                    "cacheWriteTokens": cache_write,
                    "cost": _cost(index),
                },
            }
        )
    _write_json(
        source / "sessions" / session_id / f"{session_id}.messages.json",
        {"version": 1, "messages": messages},
    )


def _codebuff(source: Path, count: int) -> None:
    messages = []
    for index in range(count):
        tokens = _tokens(index)
        messages.append(
            {
                "id": f"codebuff-msg-{index:06d}",
                "role": "assistant",
                "timestamp": _iso(index),
                "metadata": {
                    "model": MODEL,
                    "usage": {
                        "inputTokens": tokens["input"],
                        "outputTokens": tokens["output"],
                        "cacheCreationInputTokens": tokens["cache_create"],
                        "cacheReadInputTokens": tokens["cache_read"],
                    },
                },
                "credits": _credits(index),
            }
        )
    _write_json(
        source / "projects" / "project-codebuff" / "chats" / "2025-12-30T00-00-00.000Z" / "chat-messages.json",
        messages,
    )


def _codex(source: Path, count: int) -> None:
    for index in range(count):
        tokens = _tokens(index)
        cached_input = tokens["cache_read"]
        input_tokens = tokens["input"] + cached_input
        output_tokens = tokens["output"]
        total_tokens = input_tokens + output_tokens
        usage = {
            "input_tokens": input_tokens,
            "cached_input_tokens": cached_input,
            "output_tokens": output_tokens,
            "reasoning_output_tokens": tokens["reasoning"],
            "total_tokens": total_tokens,
        }
        session_id = _uuid(index)
        rows = [
            {
                "timestamp": _iso(index),
                "type": "session_meta",
                "payload": {"id": session_id, "cli_version": "0.144.0"},
            },
            {
                "timestamp": _iso(index),
                "type": "turn_context",
                "payload": {"model": "gpt-5"},
            },
            {
                "timestamp": _iso(index),
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": {"last_token_usage": usage, "total_token_usage": usage},
                },
            },
        ]
        name = f"rollout-2025-12-30T00-00-00-{session_id}.jsonl"
        _write_jsonl(source / "sessions" / "2025" / "12" / "30" / name, rows)


def _copilot(source: Path, count: int) -> None:
    session_id = "copilot-session-1"
    rows = [
        {
            "type": "session.start",
            "id": "copilot-start-1",
            "timestamp": _format_instant(START - timedelta(seconds=1)),
            "data": {"sessionId": session_id},
        }
    ]
    for index in range(count):
        tokens = _tokens(index)
        cache_read = tokens["cache_read"]
        cache_write = tokens["cache_create"]
        rows.append(
            {
                "type": "session.usage_record",
                "id": f"copilot-usage-{index:06d}",
                "timestamp": _iso(index),
                "data": {
                    "usage": {
                        "model": MODEL,
                        "interactionType": "conversation-agent",
                        "inputTokens": tokens["input"] + cache_read + cache_write,
                        "outputTokens": tokens["output"],
                        "cacheReadTokens": cache_read,
                        "cacheWriteTokens": cache_write,
                        "accounting": {
                            "sourceSessionId": session_id,
                            "sequence": index + 1,
                            "usageId": f"copilot-call-{index:06d}",
                        },
                        "apiCallId": f"copilot-api-{index:06d}",
                        "serviceRequestId": f"copilot-svc-{index:06d}",
                        "copilotUsage": {
                            "totalNanoAiu": (1 + index % 5) * 1_000_000_000,
                        },
                    }
                },
            }
        )
    _write_jsonl(source / "session-state" / session_id / "events.jsonl", rows)


def _droid(source: Path, count: int) -> None:
    for index in range(count):
        tokens = _tokens(index)
        document = {
            "model": MODEL,
            "providerLock": "anthropic",
            "providerLockTimestamp": _iso(index),
            "tokenUsage": {
                "inputTokens": tokens["input"],
                "outputTokens": tokens["output"],
                "cacheCreationTokens": tokens["cache_create"],
                "cacheReadTokens": tokens["cache_read"],
                "thinkingTokens": tokens["reasoning"],
            },
        }
        _write_json(
            source / "sessions" / "project-droid" / f"droid-{index:06d}.settings.json",
            document,
        )


def _dsh(source: Path, count: int) -> None:
    session_id = "dsh-session-1"
    rows: List[Dict[str, Any]] = [
        {
            "type": "session",
            "version": 4,
            "createdAt": _epoch_ms(0),
            "id": session_id,
            "cwd": "/work/dsh",
            "isSeeded": False,
            "delegationDepth": 0,
        },
        {
            "type": "request/header",
            "seq": 1,
            "time": _epoch_ms(0) - 1_000,
            "data": {
                "header": {
                    "config": {"provider": "anthropic", "model": MODEL},
                    "tools": [],
                },
                "reason": "initial",
            },
        },
    ]
    for index in range(count):
        tokens = _tokens(index)
        rows.append(
            {
                "type": "assistant/message",
                "seq": index + 2,
                "time": _epoch_ms(index),
                "data": {
                    "turn": 1,
                    "step": index + 1,
                    "message": {"role": "assistant", "content": []},
                    "stream": [],
                    "usage": {
                        "inputTokens": tokens["input"],
                        "outputTokens": tokens["output"],
                        "cacheReadTokens": tokens["cache_read"],
                        "cacheWriteTokens": tokens["cache_create"],
                        "totalTokens": tokens["input"]
                        + tokens["output"]
                        + tokens["cache_read"]
                        + tokens["cache_create"],
                    },
                },
            }
        )
    _write_jsonl(
        source / "sessions" / "--work-dsh--" / session_id / "session.v4.jsonl",
        rows,
    )


def _gemini(source: Path, count: int) -> None:
    messages = []
    for index in range(count):
        tokens = _tokens(index)
        messages.append(
            {
                "id": f"gemini-msg-{index:06d}",
                "type": "gemini",
                "timestamp": _iso(index),
                "model": "gemini-2.5-pro",
                "tokens": {
                    "input": tokens["input"],
                    "output": tokens["output"],
                    "total": tokens["input"] + tokens["output"],
                },
            }
        )
    document = {
        "sessionId": "gemini-session-1",
        "projectHash": "project-alpha",
        "startTime": _iso(0),
        "lastUpdated": _iso(count - 1),
        "messages": messages,
    }
    _write_json(source / "project-alpha" / "chats" / "session-gemini.json", document)


def _goose(source: Path, count: int) -> None:
    rows = []
    model_config = _json_text({"model_name": MODEL})
    for index in range(count):
        tokens = _tokens(index)
        total = tokens["input"] + tokens["output"]
        rows.append(
            (
                f"goose-session-{index:06d}",
                "synthetic",
                "/work/goose",
                model_config,
                "anthropic",
                _iso(index),
                None,
                None,
                None,
                total,
                tokens["input"],
                tokens["output"],
            )
        )
    schema = (
        """CREATE TABLE sessions (
            id TEXT PRIMARY KEY,
            name TEXT,
            working_dir TEXT,
            model_config_json TEXT,
            provider_name TEXT,
            created_at TIMESTAMP,
            total_tokens INTEGER,
            input_tokens INTEGER,
            output_tokens INTEGER,
            accumulated_total_tokens INTEGER,
            accumulated_input_tokens INTEGER,
            accumulated_output_tokens INTEGER
        )""",
    )
    insert = """INSERT INTO sessions (
        id, name, working_dir, model_config_json, provider_name, created_at,
        total_tokens, input_tokens, output_tokens,
        accumulated_total_tokens, accumulated_input_tokens, accumulated_output_tokens
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"""
    _run_database(
        source / "data" / "sessions" / "sessions.db",
        schema,
        ((insert, rows),),
    )


def _grok(source: Path, count: int) -> None:
    rows = []
    for index in range(count):
        tokens = _tokens(index)
        input_tokens = tokens["input"] + tokens["cache_read"] + tokens["cache_create"]
        usage = {
            "inputTokens": input_tokens,
            "outputTokens": tokens["output"],
            "cachedReadTokens": tokens["cache_read"],
            "cacheCreationTokens": tokens["cache_create"],
            "reasoningTokens": tokens["reasoning"],
            "totalTokens": input_tokens + tokens["output"],
            "costUsdTicks": 100_000_000 + 10_000_000 * (index % 50),
        }
        rows.append(
            {
                "timestamp": _seconds(index),
                "method": "_x.ai/session/update",
                "params": {
                    "sessionId": "session-grok-1",
                    "update": {
                        "sessionUpdate": "turn_completed",
                        "usage": {"modelUsage": {"grok-4.5-build": usage}},
                    },
                    "_meta": {
                        "eventId": f"grok-event-{index:06d}",
                        "agentTimestampMs": _epoch_ms(index),
                    },
                },
            }
        )
    _write_jsonl(
        source / "sessions" / "project-alpha" / "session-grok-1" / "updates.jsonl",
        rows,
    )


def _hermes(source: Path, count: int) -> None:
    rows = []
    for index in range(count):
        tokens = _tokens(index)
        rows.append(
            (
                f"hermes-session-{index:06d}",
                "cli",
                MODEL,
                float(_seconds(index)),
                1,
                tokens["input"],
                tokens["output"],
                tokens["cache_read"],
                tokens["cache_create"],
                tokens["reasoning"],
                "anthropic",
                _cost(index),
                None,
                "synthetic",
            )
        )
    schema = (
        """CREATE TABLE sessions (
            id TEXT PRIMARY KEY,
            source TEXT NOT NULL,
            model TEXT,
            started_at REAL NOT NULL,
            message_count INTEGER DEFAULT 0,
            input_tokens INTEGER DEFAULT 0,
            output_tokens INTEGER DEFAULT 0,
            cache_read_tokens INTEGER DEFAULT 0,
            cache_write_tokens INTEGER DEFAULT 0,
            reasoning_tokens INTEGER DEFAULT 0,
            billing_provider TEXT,
            estimated_cost_usd REAL,
            actual_cost_usd REAL,
            title TEXT
        )""",
    )
    insert = """INSERT INTO sessions (
        id, source, model, started_at, message_count, input_tokens, output_tokens,
        cache_read_tokens, cache_write_tokens, reasoning_tokens,
        billing_provider, estimated_cost_usd, actual_cost_usd, title
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"""
    _run_database(source / "state.db", schema, ((insert, rows),))


def _kilo(source: Path, count: int) -> None:
    rows = []
    for index in range(count):
        tokens = _tokens(index)
        timestamp = _epoch_ms(index)
        data = {
            "id": f"kilo-msg-{index:06d}",
            "role": "assistant",
            "modelID": MODEL,
            "providerID": "anthropic",
            "time": {"created": timestamp, "completed": timestamp + 500},
            "tokens": {
                "input": tokens["input"],
                "output": tokens["output"],
                "reasoning": tokens["reasoning"],
                "cache": {"read": tokens["cache_read"], "write": tokens["cache_create"]},
            },
            "cost": _cost(index),
        }
        rows.append(
            (
                f"kilo-row-{index:06d}",
                "kilo-session-1",
                timestamp,
                timestamp,
                _json_text(data),
            )
        )
    schema = (
        "CREATE TABLE message (id TEXT, session_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT)",
    )
    insert = "INSERT INTO message (id, session_id, time_created, time_updated, data) VALUES (?, ?, ?, ?, ?)"
    _run_database(source / "kilo.db", schema, ((insert, rows),))


def _kimi(source: Path, count: int) -> None:
    _write_json(source / "config.json", {"model": MODEL})
    rows = []
    for index in range(count):
        tokens = _tokens(index)
        rows.append(
            {
                "timestamp": _seconds(index),
                "message": {
                    "type": "StatusUpdate",
                    "payload": {
                        "token_usage": {
                            "input_other": tokens["input"],
                            "output": tokens["output"],
                            "input_cache_read": tokens["cache_read"],
                            "input_cache_creation": tokens["cache_create"],
                        },
                        "message_id": f"kimi-msg-{index:06d}",
                    },
                },
            }
        )
    _write_jsonl(
        source / "sessions" / "group-kimi" / "session-kimi-1" / "wire.jsonl",
        rows,
    )


def _openclaw(source: Path, count: int) -> None:
    session_id = "openclaw-session-1"
    rows: List[Dict[str, Any]] = [{"type": "session", "id": session_id}]
    for index in range(count):
        tokens = _tokens(index)
        message_id = f"openclaw-msg-{index:06d}"
        rows.append(
            {
                "type": "message",
                "id": message_id,
                "message": {
                    "id": message_id,
                    "role": "assistant",
                    "model": MODEL,
                    "modelId": MODEL,
                    "provider": "anthropic",
                    "usage": {
                        "input": tokens["input"],
                        "output": tokens["output"],
                        "cacheRead": tokens["cache_read"],
                        "cacheWrite": tokens["cache_create"],
                        "cost": {"total": _cost(index)},
                    },
                    "timestamp": _iso(index),
                },
            }
        )
    _write_jsonl(source / "agents" / "main" / "sessions" / f"{session_id}.jsonl", rows)


def _opencode(source: Path, count: int) -> None:
    rows = []
    for index in range(count):
        tokens = _tokens(index)
        timestamp = _epoch_ms(index)
        message_id = f"opencode-msg-{index:06d}"
        data = {
            "id": message_id,
            "role": "assistant",
            "modelID": MODEL,
            "providerID": "anthropic",
            "time": {"created": timestamp},
            "tokens": {
                "input": tokens["input"],
                "output": tokens["output"],
                "reasoning": tokens["reasoning"],
                "cache": {"read": tokens["cache_read"], "write": tokens["cache_create"]},
            },
            "cost": _cost(index),
        }
        rows.append((message_id, "opencode-session-1", timestamp, _json_text(data)))
    schema = (
        "CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT)",
    )
    insert = "INSERT INTO message (id, session_id, time_created, data) VALUES (?, ?, ?, ?)"
    _run_database(source / "opencode.db", schema, ((insert, rows),))


def _pi(source: Path, count: int) -> None:
    rows: List[Dict[str, Any]] = [
        {
            "type": "session",
            "version": 3,
            "id": "pi-session-1",
            "timestamp": _iso(0),
        }
    ]
    previous: Optional[str] = None
    for index in range(count):
        tokens = _tokens(index)
        message_id = f"pi-msg-{index:06d}"
        total_tokens = (
            tokens["input"]
            + tokens["output"]
            + tokens["cache_read"]
            + tokens["cache_create"]
        )
        cost = _cost(index)
        rows.append(
            {
                "type": "message",
                "id": message_id,
                "parentId": previous,
                "timestamp": _iso(index),
                "message": {
                    "role": "assistant",
                    "model": MODEL,
                    "usage": {
                        "input": tokens["input"],
                        "output": tokens["output"],
                        "cacheRead": tokens["cache_read"],
                        "cacheWrite": tokens["cache_create"],
                        "totalTokens": total_tokens,
                        "cost": {
                            "input": round(cost * 0.4, 6),
                            "output": round(cost * 0.6, 6),
                            "total": cost,
                        },
                    },
                },
            }
        )
        previous = message_id
    _write_jsonl(
        source / "project-pi" / "2025-12-30T00-00-00-000Z_session-pi-1.jsonl",
        rows,
    )


def _qwen(source: Path, count: int) -> None:
    rows = []
    for index in range(count):
        tokens = _tokens(index)
        cache_read = tokens["cache_read"]
        prompt = tokens["input"] + cache_read
        rows.append(
            {
                "type": "assistant",
                "sessionId": f"qwen-session-{index:06d}",
                "timestamp": _iso(index),
                "model": MODEL,
                "usageMetadata": {
                    "promptTokenCount": prompt,
                    "candidatesTokenCount": tokens["output"],
                    "cachedContentTokenCount": cache_read,
                    "totalTokenCount": prompt + tokens["output"],
                },
            }
        )
    _write_jsonl(
        source / "projects" / "project-qwen" / "chats" / "session-qwen.jsonl",
        rows,
    )


def _zcode(source: Path, count: int) -> None:
    usage_rows = []
    for index in range(count):
        tokens = _tokens(index)
        cache_read = tokens["cache_read"]
        cache_create = tokens["cache_create"]
        input_tokens = tokens["input"] + cache_read + cache_create
        output_tokens = tokens["output"]
        usage_rows.append(
            (
                f"zcode-usage-{index:06d}",
                "zcode-session-1",
                _epoch_ms(index),
                "GLM-5.2",
                "builtin:zai-coding-plan",
                "completed",
                input_tokens,
                output_tokens,
                cache_create,
                cache_read,
                input_tokens + output_tokens,
                None,
                None,
            )
        )
    schema = (
        """CREATE TABLE model_usage (
            id TEXT, session_id TEXT, started_at INTEGER, model_id TEXT, provider_id TEXT,
            status TEXT, input_tokens INTEGER, output_tokens INTEGER,
            cache_creation_input_tokens INTEGER, cache_read_input_tokens INTEGER,
            computed_total_tokens INTEGER, raw_usage TEXT, prompt TEXT
        )""",
        "CREATE TABLE session (id TEXT, directory TEXT, version TEXT, title TEXT)",
    )
    usage_insert = """INSERT INTO model_usage (
        id, session_id, started_at, model_id, provider_id, status,
        input_tokens, output_tokens, cache_creation_input_tokens,
        cache_read_input_tokens, computed_total_tokens, raw_usage, prompt
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"""
    session_insert = "INSERT INTO session (id, directory, version, title) VALUES (?, ?, ?, ?)"
    _run_database(
        source / "cli" / "db" / "db.sqlite",
        schema,
        (
            (usage_insert, usage_rows),
            (session_insert, (("zcode-session-1", "/work/zcode", "0.16.3", "Synthetic"),)),
        ),
    )


_GENERATORS: Dict[str, Callable[[Path, int], None]] = {
    "amp": _amp,
    "antigravity": _antigravity,
    "claude": _claude,
    "cline": _cline,
    "codebuff": _codebuff,
    "codex": _codex,
    "copilot": _copilot,
    "droid": _droid,
    "dsh": _dsh,
    "gemini": _gemini,
    "goose": _goose,
    "grok": _grok,
    "hermes": _hermes,
    "kilo": _kilo,
    "kimi": _kimi,
    "openclaw": _openclaw,
    "opencode": _opencode,
    "pi": _pi,
    "qwen": _qwen,
    "zcode": _zcode,
}


def generate(root: Path, scale: int = 1) -> Dict[str, str]:
    """Generate the fixture tree under root and return its source overrides."""
    if isinstance(scale, bool) or not isinstance(scale, int) or scale < 1:
        raise ValueError("scale must be a positive integer")
    base = Path(root).expanduser().resolve()
    if base.exists() and not base.is_dir():
        raise FileExistsError(f"output path is not a directory: {base}")
    conflicts = [base / agent for agent in AGENTS if (base / agent).exists()]
    if conflicts:
        raise FileExistsError(f"refusing to overwrite existing fixture directory: {conflicts[0]}")
    base.mkdir(parents=True, exist_ok=True)
    created: List[Path] = []
    try:
        for agent in AGENTS:
            path = base / agent
            path.mkdir()
            created.append(path)
        for agent in AGENTS:
            _GENERATORS[agent](base / agent, scale)
    except BaseException:
        for path in created:
            if path.exists():
                shutil.rmtree(path)
        raise
    return environment(base)


def _positive_int(value: str) -> int:
    try:
        number = int(value)
    except ValueError as error:
        raise argparse.ArgumentTypeError("scale must be a positive integer") from error
    if number < 1:
        raise argparse.ArgumentTypeError("scale must be a positive integer")
    return number


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, type=Path, help="directory to create")
    parser.add_argument("--scale", type=_positive_int, default=1, help="events per source")
    args = parser.parse_args(argv)
    try:
        generate(args.out, args.scale)
    except (FileExistsError, ValueError, OSError) as error:
        print(f"all_agents: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
