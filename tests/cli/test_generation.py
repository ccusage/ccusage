"""The formatter runs each generator even when its input is unchanged."""

import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


class GenerationTests(unittest.TestCase):
    def test_current_outputs_keep_their_modification_time(self):
        cases = {
            "config_schema.py": "apps/ccusage/config-schema.json",
            "telemetry_schema.py": "telemetry/src/v1/ping-schema.gen.ts",
            "generate_help.py": "blood/help_data.blood",
        }
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            package = root / "blood"
            package.mkdir()
            for name in ["telemetry.blood", "cli-help.json", "cli-commands.json", *cases]:
                shutil.copyfile(ROOT / "blood" / name, package / name)
            for name, relative in cases.items():
                with self.subTest(generator=name):
                    output = root / relative
                    output.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(ROOT / relative, output)
                    os.utime(output, (946684800, 946684800))
                    stamp = output.stat().st_mtime_ns
                    subprocess.run([sys.executable, package / name], cwd=root, check=True)
                    self.assertEqual(output.stat().st_mtime_ns, stamp)
                    self.assertEqual(output.read_bytes(), (ROOT / relative).read_bytes())
