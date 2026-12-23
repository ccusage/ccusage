"""Run controlled compiler experiments without modifying the package."""

import argparse
import re
import subprocess
import tempfile
from pathlib import Path

PACKAGE = Path(__file__).resolve().parent
INTERFACE = {"Scan": "std.json.Pull", "Fields": "std.json.Cursor", "key_is": "std.json.key_eq"}


def build_standard(work, output):
    for path in work.glob("*.blood"):
        if path.name in {"scanner.blood", "fields.blood"}:
            path.unlink()
            continue
        source = re.sub(r"\b(Scan|Fields|key_is)\b", lambda m: INTERFACE[m[0]], path.read_text())
        path.write_text(source)
    subprocess.run(["blood", "test"], cwd=work, check=True)
    subprocess.run(
        ["blood", "build", "--release", "--opt", "3", "--lto", "full", "-o", output.resolve()],
        cwd=work, check=True,
    )


def check_effects(work):
    source = work / "negative.blood"
    for diagnostic, effect, body in [
        ("service_wiring", "Prices", "fn f() { let _ = aggregate([], Options {}) }"),
        ("service_wiring", "std.sys.Fs", "fn f() fails { std.sys.IoError } { let _ = read_amp(File { path: \"\", relative: \"\" })? }"),
        ("unhandled_failure", "std.sys.IoError", "fn f() needs { std.sys.Fs } { let _ = std.sys.Fs.read(\"\")? }"),
    ]:
        source.write_text(f"namespace ccusage\n\npriv {body}\n")
        result = subprocess.run(["blood", "check"], cwd=work, capture_output=True, text=True)
        errors = result.stdout + result.stderr
        if result.returncode == 0 or diagnostic not in errors or effect not in errors:
            raise RuntimeError(f"missing {diagnostic} for {effect}\n{errors}")
        print(f"{effect} rejected with {diagnostic}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("experiment", choices=("standard", "effects"))
    parser.add_argument("output", nargs="?", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        for source in PACKAGE.glob("*.blood"):
            if source.is_file():
                (work / source.name).write_bytes(source.read_bytes())
        if args.experiment == "effects":
            check_effects(work)
        elif args.output:
            build_standard(work, args.output)
        else:
            parser.error("standard needs an output binary path")


if __name__ == "__main__":
    main()
