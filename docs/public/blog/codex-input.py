"""Generate the 64-file control for the ccusage Codex comparison (Python 3.11+).

Pass a new directory. This writes about 214 MB of synthetic data.
"""
from datetime import datetime, timedelta, timezone
import json
from pathlib import Path
import sys
from uuid import UUID


def identifier(index):
    return str(UUID(int=index + 1, version=4))


def events(file_number, session, start):
    def row(tick, kind, payload):
        at = start + timedelta(milliseconds=10 * tick)
        return {"timestamp": at.isoformat(timespec="milliseconds").replace("+00:00", "Z"),
                "type": kind, "payload": payload}

    cwd = "/example/playground"
    yield row(0, "session_meta", dict(
        id=session, session_id=session, cwd=cwd, originator="codex_cli_rs",
        source="cli", cli_version="0.200.0", model_provider="openai",
    ))
    total = {}
    for turn in range(256):
        index = file_number * 256 + turn
        inputs = 2000 + index
        outputs = 200 + index % 97
        usage = dict(input_tokens=inputs, cached_input_tokens=100 + index % 359,
                     output_tokens=outputs, reasoning_output_tokens=index % 103,
                     total_tokens=inputs + outputs)
        total = {key: total.get(key, 0) + value for key, value in usage.items()}
        tick = 4 * turn
        yield row(tick + 1, "turn_context", dict(
            turn_id=identifier(index + 1_000_000), model="gpt-5", cwd=cwd,
        ))
        yield row(tick + 2, "response_item", dict(
            type="function_call_output", call_id=f"test{index}", output="a" * 12288,
        ))
        yield row(tick + 4, "event_msg", dict(type="token_count", info=dict(
            last_token_usage=usage, total_token_usage=total,
            last_usage_includes_reasoning=True, model_context_window=272000,
        )))


def main(directory):
    directory.mkdir(mode=0o700)
    target = directory / "sessions/2026/03/12"
    target.mkdir(parents=True)
    size = 0
    tokens = 0
    for number in range(64):
        session = identifier(number)
        start = datetime(2026, 3, 12, tzinfo=timezone.utc) + timedelta(seconds=number * 640)
        path = target / f"rollout-{start:%Y-%m-%dT%H-%M-%S}-{session}.jsonl"
        with path.open("xb") as output:
            for event in events(number, session, start):
                raw = json.dumps(event, separators=(",", ":")).encode("ascii")
                size += output.write(raw + b"\n")
                if event["type"] == "event_msg":
                    tokens += event["payload"]["info"]["last_token_usage"]["total_tokens"]
    if (size, tokens) != (213_814_149, 171_040_372):
        raise ValueError("Generated input differs from the benchmark")
    print(f"{size:,} bytes, {tokens:,} tokens")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Usage: python3 codex-input.py NEW_DIRECTORY")
    main(Path(sys.argv[1]))
