"""Repeat the small Linux Codex experiment, using generated inputs only.

python3 -I compare-codex.py GENERATED_DIRECTORY NPM RELEASE CURRENT > codex-runs.csv
Requires Linux, Python 3.11 or later, a C compiler (cc) and an executable TMPDIR.
"""
import csv
import hashlib
import itertools
import json
from pathlib import Path
import random
import shutil
import subprocess
import sys
import tempfile

TIMER = r"""
#include <unistd.h>
#include <time.h>
#include <sys/wait.h>
#include <sys/resource.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>

extern char **environ;

int main(int argc, char **argv) {
    if (argc < 2) return 1;
    struct timespec a, b;
    struct rusage ru;
    int status = 0;
    pid_t pid = 0;
    if (clock_gettime(CLOCK_MONOTONIC, &a)) return 2;
    if (posix_spawn(&pid, argv[1], NULL, NULL, argv + 1, environ)) return 3;
    if (wait4(pid, &status, 0, &ru) != pid || status) return 4;
    if (clock_gettime(CLOCK_MONOTONIC, &b)) return 5;
    fprintf(stderr, "%.6f %.3f %ld\n",
            (b.tv_sec-a.tv_sec)*1000. + (b.tv_nsec-a.tv_nsec)/1e6,
            (ru.ru_utime.tv_sec+ru.ru_stime.tv_sec)*1000. +
            (ru.ru_utime.tv_usec+ru.ru_stime.tv_usec)/1e3, ru.ru_maxrss);
    return 0;
}
"""


def measure(timer, binary, home, fixtures, single):
    env = {
        "HOME": str(home), "XDG_CACHE_HOME": str(home / "cache"),
        "XDG_CONFIG_HOME": str(home / "config"), "XDG_DATA_HOME": str(home / "data"),
        "TZ": "UTC", "TMPDIR": str(home), "CODEX_HOME": str(fixtures),
        "CCUSAGE_TELEMETRY_DISABLED": "1", "DO_NOT_TRACK": "1",
        "CCUSAGE_BUN_AUTO_RUN": "0", "LOG_LEVEL": "0", "NO_COLOR": "1",
        "COLUMNS": "200", "LANG": "C.UTF-8", "PATH": "/usr/bin:/bin",
    }
    args = [timer, binary, "codex", "daily", "--offline", "--json"]
    if single:
        args.append("--single-thread")
    with tempfile.TemporaryFile(dir=home) as output, tempfile.TemporaryFile(dir=home) as err:
        subprocess.run(args, stdout=output, stderr=err, env=env, cwd=home, check=True)
        err.seek(0)
        wall, cpu, peak = err.read().decode().split()
        output.seek(0)
        data = output.read()
    if json.loads(data)["totals"]["totalTokens"] != 171_040_372:
        raise ValueError("Unexpected token count for the generated data")
    return wall, cpu, peak, hashlib.sha256(data).hexdigest()


def compare(work, fixtures, npm, release, current):
    timer = work / "time-command"
    subprocess.run(["cc", "-Wall", "-Werror", "-O2", "-x", "c", "-", "-o", timer], input=TIMER.encode(), check=True)
    copy = work / "control"
    shutil.copy2(current, copy)
    if current.read_bytes() != copy.read_bytes():
        raise ValueError("Control does not match the current build")
    binaries = {"npm": npm, "release": release, "current": current, "copy": copy}
    for tag in binaries:
        (work / tag).mkdir(mode=0o700)
    order = list(itertools.permutations(binaries))
    random.Random(1227).shuffle(order)
    results = []
    for mode in ("default", "single"):
        for i, group in enumerate(order[-2:] + order, -2):
            for j, tag in enumerate(group):
                row = measure(timer, binaries[tag], work / tag, fixtures, mode == "single")
                if i >= 0:
                    results.append((mode, i, j, tag, *row))
    if len({row[-1] for row in results}) != 1:
        raise ValueError("The four executables or two thread settings returned different reports")
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(("threads", "round", "position", "build", "wallMs", "cpuMs",
                     "rssKiB", "outputSha256"))
    writer.writerows(results)


if __name__ == "__main__":
    if len(sys.argv) != 5:
        raise SystemExit("Usage: python3 compare-codex.py GENERATED_DIRECTORY NPM RELEASE CURRENT")
    if not sys.platform.startswith("linux"):
        raise SystemExit("This script records Linux wait4 peak RSS in KiB")
    paths = [Path(arg).resolve(strict=True) for arg in sys.argv[1:]]
    with tempfile.TemporaryDirectory() as directory:
        compare(Path(directory).resolve(), *paths)
