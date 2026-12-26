"""Dispatch the three benchmark and comparison entry points."""

from __future__ import annotations

import sys

from .cli import HarnessError, parse


def main(argv: list[str] | None = None) -> int:
    argv = list(sys.argv[1:] if argv is None else argv)
    if not argv:
        print(
            "Expected compare-pr-performance, bench-history or diff-refs",
            file=sys.stderr,
        )
        return 2
    tool, args = argv[0], argv[1:]
    try:
        options = parse(tool, args)
        if tool == "compare-pr-performance":
            from .performance import run

            run(options)
            return 0
        if tool == "bench-history":
            from .history import run

            run(options)
            return 0
        from .diff import diff

        return diff(options)
    except (HarnessError, OSError, ValueError) as error:
        print(str(error), file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
