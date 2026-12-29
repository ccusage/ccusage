"""Reproduce 28 daily and session comparisons on generated Linux histories.

Save beside compare-reports.py. Requires GNU time, Python 3.11+ and Linux.
Use --verify to compare each report once without recording timings.
"""

import argparse
import contextlib
import hashlib
import json
import random
import runpy
import sqlite3
import sys
import tempfile
import time
from pathlib import Path


def dump(s):
    return json.dumps(s, separators=(",", ":"))


def histories(root, sessions, messages):
    root.mkdir(exist_ok=False, parents=True)

    def where(p):
        dst = root / p
        dst.parent.mkdir(exist_ok=True, parents=True)
        return dst

    def logs(file, events):
        where(file).write_text("".join(dump(e) + "\n" for e in events))

    def table(file, ddl):
        db = sqlite3.connect(where(file))
        db.executescript(ddl)
        return db

    kilo = table(
        "kilo/kilo.db",
        "CREATE TABLE message (id TEXT, session_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT)",
    )
    goose = table(
        "goose/data/sessions/sessions.db",
        "CREATE TABLE sessions (id TEXT PRIMARY KEY,name TEXT,working_dir TEXT,model_config_json TEXT,provider_name TEXT,created_at TIMESTAMP,total_tokens INTEGER,input_tokens INTEGER,output_tokens INTEGER,accumulated_total_tokens INTEGER,accumulated_input_tokens INTEGER,accumulated_output_tokens INTEGER)",
    )
    hermes = table(
        "hermes/state.db",
        "CREATE TABLE sessions (id TEXT PRIMARY KEY,source TEXT NOT NULL,model TEXT,started_at REAL NOT NULL,message_count INTEGER DEFAULT 0,input_tokens INTEGER DEFAULT 0,output_tokens INTEGER DEFAULT 0,cache_read_tokens INTEGER DEFAULT 0,cache_write_tokens INTEGER DEFAULT 0,reasoning_tokens INTEGER DEFAULT 0,billing_provider TEXT,estimated_cost_usd REAL,actual_cost_usd REAL,title TEXT)",
    )
    zcode = table(
        "zcode/cli/db/db.sqlite",
        "CREATE TABLE model_usage (id TEXT,session_id TEXT,started_at INTEGER,model_id TEXT,status TEXT,input_tokens INTEGER,output_tokens INTEGER);CREATE TABLE session (id TEXT PRIMARY KEY,directory TEXT)",
    )
    where("kimi/config.json").write_text(
        '{"model":"kimi-k2-thinking","default_thinking":true}'
    )
    rand = random.Random(43)
    expected = 0
    for i in range(sessions):
        session_id = f"s-{i:05d}"
        uuid = f"aaaaaaaa-0000-4000-8000-{i + 1:012d}"
        amp = []
        openclaw = [{"type": "session", "id": session_id}]
        qwen = []
        kimi = []
        copilot = [
            {
                "type": "session.start",
                "id": "start-" + session_id,
                "timestamp": "2026-05-02T00:00:00Z",
                "data": {"sessionId": session_id},
            }
        ]
        zcode.execute("INSERT INTO session VALUES (?,?)", (session_id, "/example/project"))
        rand.randrange(200000)
        for j in range(messages):
            tick = rand.randrange(220000)
            t = 1777680000 + tick
            iso = time.strftime("%Y-%m-%dT%H:%M:%S.000Z", time.gmtime(t))
            message_id = f"m-{i}-{j}"
            amount = 1000 + j
            expected += amount + 20
            amp.append(
                {
                    "id": message_id,
                    "timestamp": iso,
                    "model": "gpt-5",
                    "tokens": {"input": amount, "output": 20},
                    "credits": 0.5,
                }
            )
            openclaw.append(
                {
                    "type": "message",
                    "id": message_id,
                    "message": {
                        "role": "assistant",
                        "model": "gpt-5",
                        "provider": "openai",
                        "usage": {"input": amount, "output": 20},
                        "timestamp": iso,
                    },
                }
            )
            qwen.append(
                {
                    "type": "assistant",
                    "sessionId": session_id,
                    "uuid": message_id,
                    "timestamp": iso,
                    "model": "qwen3-coder-plus",
                    "usageMetadata": {
                        "promptTokenCount": amount,
                        "candidatesTokenCount": 20,
                        "totalTokenCount": amount + 20,
                    },
                }
            )
            kimi.append(
                {
                    "timestamp": t,
                    "message": {
                        "type": "StatusUpdate",
                        "payload": {
                            "token_usage": {
                                "input_other": amount,
                                "output": 20,
                                "input_cache_read": 0,
                                "input_cache_creation": 0,
                            },
                            "message_id": message_id,
                        },
                    },
                }
            )
            copilot.append(
                {
                    "type": "session.usage_record",
                    "id": message_id,
                    "timestamp": iso,
                    "data": {
                        "usage": {
                            "model": "gpt-5",
                            "interactionType": "conversation-agent",
                            "inputTokens": amount,
                            "outputTokens": 20,
                        }
                    },
                }
            )
            hermes.execute(
                "INSERT INTO sessions VALUES (?, 'cli','gpt-5',?,1,?,20,0,0,0,'openai',NULL,NULL,NULL)",
                (message_id, t, amount),
            )
            kilo.execute(
                "INSERT INTO message VALUES (?,?,0,0,?)",
                (
                    message_id,
                    session_id,
                    dump(
                        {
                            "id": message_id,
                            "role": "assistant",
                            "providerID": "openai",
                            "modelID": "gpt-5",
                            "time": {"created": t * 1000, "completed": t * 1000 + 50},
                            "tokens": {
                                "input": amount,
                                "output": 20,
                                "cache": {"read": 0, "write": 0},
                            },
                            "cost": 0.5,
                            "agent": "build",
                            "mode": "code",
                        }
                    ),
                ),
            )
            goose.execute(
                "INSERT INTO sessions VALUES (?,?,'/example/project',?,'openai',?,?,?,20,NULL,NULL,NULL)",
                (
                    message_id,
                    message_id,
                    dump({"model_name": "gpt-5", "context_limit": 200000}),
                    t,
                    amount + 20,
                    amount,
                ),
            )
            zcode.execute(
                "INSERT INTO model_usage VALUES (?,?,?,'gpt-5','completed',?,20)",
                (message_id, session_id, t * 1000, amount),
            )
        where(f"amp/threads/T-{uuid}.json").write_text(
            dump(
                {
                    "id": "T-" + uuid,
                    "title": session_id,
                    "usageLedger": {"events": amp},
                    "messages": [],
                }
            )
        )
        logs(f"openclaw/agents/main/sessions/{session_id}.jsonl", openclaw)
        logs(f"qwen/projects/p/chats/{session_id}.jsonl", qwen)
        logs(f"kimi/sessions/p/{session_id}/wire.jsonl", kimi)
        logs(f"copilot/session-state/{session_id}/events.jsonl", copilot)
    for db in [hermes, goose, kilo, zcode]:
        db.commit()
        db.close()
    return expected


def gemini(base, files, entries):
    folder = base / "gemini" / "normal" / "project" / "chats"
    folder.mkdir(parents=True, exist_ok=True)
    rng = random.Random(7)

    def ts(n):
        return (
            f"2026-05-{1 + n // 864000 % 26:02d}T{n // 36000 % 24:02d}:"
            f"{n // 600 % 60:02d}:{n // 10 % 60:02d}.{n % 10 * 100:03d}Z"
        )

    tokens = {
        "input": 15327,
        "output": 23,
        "cached": 11526,
        "thoughts": 919,
        "tool": 7,
        "total": 16276,
    }

    def line(row):
        return dump(row) + "\n"

    for i in range(files):
        first = rng.randint(0, 2300000)
        seq = [first + 23 * j for j in range(entries)]
        loc = folder / f"s-{i:05d}.jsonl"
        with loc.open("w") as output:
            output.write(
                line(
                    {
                        "sessionId": f"s-{i:05d}",
                        "projectHash": "project-a",
                        "startTime": ts(first),
                    }
                )
            )
            for j, t in enumerate(seq):
                output.write(
                    line(
                        {
                            "id": f"msg-{i}-{j}",
                            "timestamp": ts(t),
                            "type": "gemini",
                            "model": "gemini-3-flash-preview",
                            "tokens": tokens,
                        }
                    )
                )


def message_files(root, sessions, messages):
    root.mkdir(parents=True)

    def path(rel):
        dest = root / rel
        dest.parent.mkdir(parents=True, exist_ok=True)
        return dest

    rng = random.Random(27)
    total = 0
    droid_total = 0
    for i in range(sessions):
        name = f"s-{i:05d}"
        uuid = f"aaaaaaaa-0000-4000-8000-{i + 1:012d}"
        codebuff = []
        cline = []
        pi = [
            {
                "type": "session",
                "version": 3,
                "id": uuid,
                "timestamp": "2026-05-01T00:00:00.000Z",
            }
        ]
        rng.randrange(220000)
        for j in range(messages):
            k = rng.randrange(220000)
            t = 1777680000 + k
            iso = time.strftime("%Y-%m-%dT%H:%M:%S.000Z", time.gmtime(t))
            amount = 1000 + j
            message_id = f"m-{i}-{j}"
            total += amount + 20
            codebuff.append(
                {
                    "id": message_id,
                    "role": "assistant",
                    "timestamp": iso,
                    "metadata": {
                        "model": "gpt-5",
                        "usage": {"inputTokens": amount, "outputTokens": 20},
                    },
                }
            )
            pi.append(
                {
                    "id": message_id,
                    "type": "message",
                    "timestamp": iso,
                    "message": {
                        "role": "assistant",
                        "model": "gpt-5",
                        "usage": {
                            "input": amount,
                            "output": 20,
                            "cacheRead": 0,
                            "cacheWrite": 0,
                            "totalTokens": amount + 20,
                        },
                    },
                }
            )
            cline.append(
                {
                    "ts": t * 1000,
                    "type": "say",
                    "say": "api_req_started",
                    "modelInfo": {
                        "modelId": "claude-sonnet-4-20250514",
                        "providerId": "anthropic",
                        "mode": "act",
                    },
                    "text": dump(
                        {
                            "requestId": message_id,
                            "tokensIn": amount,
                            "tokensOut": 20,
                            "cacheReads": 0,
                            "cacheWrites": 0,
                        }
                    ),
                }
            )
            if j < 24:
                path(f"droid/alpha/{message_id}.settings.json").write_text(
                    dump(
                        {
                            "model": "claude-opus-4-20250514",
                            "providerLock": "claude",
                            "providerLockTimestamp": iso,
                            "tokenUsage": {"inputTokens": amount, "outputTokens": 20},
                        }
                    )
                )
                droid_total += amount + 20
        path(f"cline/tasks/{name}/ui_messages.json").write_text(dump(cline))
        path(f"pi/group/{uuid}.jsonl").write_text("".join(dump(e) + "\n" for e in pi))
        path(f"codebuff/projects/p/chats/{name}/chat-messages.json").write_text(
            dump(codebuff)
        )
    return total, droid_total


def compare(root, release, candidate, dest, masks, runner):
    base = root / "release-wide"
    expected = histories(base, 1000, 96)
    gemini(base, 1500, 80)
    others, droid = message_files(root / "messages", 500, 180)
    if (expected, others, droid) != (102480000, 99855000, 12378000):
        raise ValueError("Unexpected token counts in the generated inputs")
    dirs = {
        "amp": "AMP_DATA_DIR",
        "qwen": "QWEN_DATA_DIR",
        "kimi": "KIMI_DATA_DIR",
        "copilot": "COPILOT_HOME",
        "openclaw": "OPENCLAW_DIR",
        "zcode": "ZCODE_HOME",
        "goose": "GOOSE_PATH_ROOT",
        "hermes": "HERMES_HOME",
        "kilo": "KILO_DATA_DIR",
    }

    local = {val: str(base / key) for key, val in dirs.items()}
    local.update(GEMINI_DATA_DIR=str(base / "gemini/normal"))
    extras = {
        "codebuff": "CODEBUFF_DATA_DIR",
        "droid": "DROID_SESSIONS_DIR",
        "pi": "PI_AGENT_DIR",
        "cline": "CLINE_DATA_DIR",
    }
    local.update(
        {key: str(root / "messages" / agent) for agent, key in extras.items()}
    )
    agents = [*dirs, "gemini", *extras]
    for folder in local.values():
        if not Path(folder).is_dir():
            raise FileNotFoundError(folder)

    counts = dict.fromkeys(dirs, expected)
    counts.update(dict.fromkeys(extras, others))
    counts.update(gemini=1953120000, droid=droid)
    commands = {
        f"{agent} {kind}": counts[agent]
        for agent in agents
        for kind in ("daily", "session")
    }
    digests = {}
    for mask in masks:
        runner["pin_cpus"](mask)
        n = len(mask)
        with tempfile.TemporaryDirectory() as tmp, contextlib.chdir(tmp):
            result = runner["run_reports"](
                local, commands, release, candidate, Path(tmp), use_timer=True, verify=dest is None
            )
        for name, rows in result["reports"].items():
            for row in rows:
                if row["tokens"] != commands[name]:
                    raise ValueError(f"Unexpected token count for {name} on {n} CPUs")
                if digests.setdefault(name, row["outputSha256"]) != row["outputSha256"]:
                    raise ValueError(f"Different output for {name} on {n} CPUs")
        if dest is not None:
            target = dest / f"more-reports-{n}.csv"
            with target.open("x") as file, contextlib.redirect_stdout(file):
                runner["write_results"](result)
            print(target.name, hashlib.sha256(target.read_bytes()).hexdigest(), flush=True)


if __name__ == "__main__":
    if not sys.platform.startswith("linux"):
        raise SystemExit("This generator requires Linux for CPU affinity")
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("release", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("directory", type=Path, nargs="?")
    parser.add_argument(
        "--verify", action="store_true", help="Compare outputs once without writing timing CSVs"
    )
    parser.add_argument("--cpus", nargs="+", type=int, default=[32, 8])
    args = parser.parse_args()
    release = args.release.resolve(strict=True)
    candidate = args.candidate.resolve(strict=True)
    runner = runpy.run_path(str(Path(__file__).resolve().with_name("compare-reports.py")))
    masks = runner["cpu_masks"](args.cpus)
    dest = None
    if not args.verify:
        if args.directory is None:
            parser.error("Choose a new result directory or use --verify")
        dest = args.directory.resolve()
        dest.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory() as data:
        compare(Path(data), release, candidate, dest, masks, runner)
    print("All 28 reports matched.")
