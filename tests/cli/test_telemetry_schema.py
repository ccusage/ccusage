"""Contract tests for blood/telemetry_schema.py and its generated Worker schema."""

from __future__ import annotations

import importlib.util
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "blood" / "telemetry_schema.py"
CONTRACT = ROOT / "blood" / "telemetry.blood"
SCHEMA = ROOT / "telemetry" / "src" / "v1" / "ping-schema.gen.ts"

EXPECTED_SCHEMA_BODY = r"""export const pingJsonSchema = {
	$schema: 'http://json-schema.org/draft-07/schema#',
	title: 'Ping',
	description:
		'The one document the CLI sends, at most once per UTC day.\n\nThe collector strips unknown keys rather than rejecting them, so a field can be added here before the Worker is redeployed; removing or tightening one breaks older CLIs that are still sending it.',
	type: 'object',
	required: ['anonymousId', 'arch', 'command', 'event', 'os', 'version'],
	properties: {
		anonymousId: {
			description: 'Random 128-bit value as lowercase hex, generated once per install.',
			type: 'string',
			pattern: '^[0-9a-f]{32}$',
		},
		arch: {
			type: 'string',
			pattern: '^[\\w .+-]{1,64}$',
		},
		command: {
			description: 'The command as typed, without arguments or option values.',
			type: 'string',
			pattern: '^[\\w .+-]{1,64}$',
		},
		event: {
			type: 'string',
			enum: ['cli_daily_active'],
		},
		os: {
			type: 'string',
			pattern: '^[\\w .+-]{1,64}$',
		},
		version: {
			type: 'string',
			pattern: '^[\\w .+-]{1,64}$',
		},
	},
} as const;
"""


def load_generator():
    spec = importlib.util.spec_from_file_location("telemetry_schema_under_test", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


telemetry_schema = load_generator()
CONTRACT_TEXT = CONTRACT.read_text(encoding="utf-8")


class TelemetrySchemaTests(unittest.TestCase):
    def test_generated_module_keeps_original_schema_body_byte_for_byte(self) -> None:
        module = telemetry_schema.generate_module()
        lines = module.splitlines()
        self.assertEqual(
            lines[:2],
            [
                "// Generated from `blood/telemetry.blood` by `just telemetry::generate-schema`.",
                "// Do not edit; change the Blood telemetry contract instead.",
            ],
        )
        self.assertEqual(module.split("\n", 2)[2], EXPECTED_SCHEMA_BODY)
        self.assertEqual(SCHEMA.read_text(encoding="utf-8"), module)

    def test_schema_object_matches_wire_contract(self) -> None:
        contract = telemetry_schema.parse_contract(CONTRACT_TEXT)
        schema = telemetry_schema.build_schema(contract)
        self.assertEqual(schema["$schema"], "http://json-schema.org/draft-07/schema#")
        self.assertEqual(schema["title"], "Ping")
        self.assertEqual(
            schema["required"],
            ["anonymousId", "arch", "command", "event", "os", "version"],
        )
        properties = schema["properties"]
        self.assertEqual(list(properties), schema["required"])
        self.assertNotIn("additionalProperties", schema)
        self.assertEqual(
            properties["anonymousId"],
            {
                "description": "Random 128-bit value as lowercase hex, generated once per install.",
                "type": "string",
                "pattern": r"^[0-9a-f]{32}$",
            },
        )
        self.assertEqual(
            properties["command"],
            {
                "description": "The command as typed, without arguments or option values.",
                "type": "string",
                "pattern": r"^[\w .+-]{1,64}$",
            },
        )
        self.assertEqual(
            properties["event"],
            {"type": "string", "enum": ["cli_daily_active"]},
        )
        for field in ("arch", "os", "version"):
            self.assertEqual(
                properties[field],
                {"type": "string", "pattern": r"^[\w .+-]{1,64}$"},
            )

    def test_generated_patterns_preserve_public_wire_format(self) -> None:
        schema = telemetry_schema.build_schema(
            telemetry_schema.parse_contract(CONTRACT_TEXT)
        )
        properties = schema["properties"]
        anonymous = re.compile(properties["anonymousId"]["pattern"], re.ASCII)
        self.assertIsNotNone(anonymous.fullmatch("4fd4c40cb4140e0e8952ceb2b3502e07"))
        self.assertIsNone(anonymous.fullmatch("4FD4C40CB4140E0E8952CEB2B3502E07"))
        self.assertIsNone(anonymous.fullmatch("0" * 31))
        self.assertIsNone(anonymous.fullmatch("0" * 33))
        self.assertIsNone(anonymous.fullmatch("g" * 32))
        short = re.compile(properties["command"]["pattern"], re.ASCII)
        for value in ("codex monthly", "x" * 64, "a_b.c+-"):
            self.assertIsNotNone(short.fullmatch(value))
        for value in ("", "x" * 65, "bad/char", "café", "tab\t"):
            self.assertIsNone(short.fullmatch(value))

    def test_parser_derives_patterns_from_blood_validators(self) -> None:
        shorter = CONTRACT_TEXT.replace(
            "if n < 1 || n > 64", "if n < 2 || n > 12"
        )
        self.assertNotEqual(shorter, CONTRACT_TEXT)
        schema = telemetry_schema.build_schema(
            telemetry_schema.parse_contract(shorter)
        )
        self.assertEqual(
            schema["properties"]["version"]["pattern"],
            r"^[\w .+-]{2,12}$",
        )
        narrowed = CONTRACT_TEXT.replace(" || byte == '-'", "")
        self.assertNotEqual(narrowed, CONTRACT_TEXT)
        schema = telemetry_schema.build_schema(
            telemetry_schema.parse_contract(narrowed)
        )
        self.assertEqual(
            schema["properties"]["command"]["pattern"],
            r"^[\w .+]{1,64}$",
        )
        changed = CONTRACT_TEXT.replace(
            "if value.len() != 32 { return false }",
            "if value.len() != 16 { return false }",
        )
        self.assertNotEqual(changed, CONTRACT_TEXT)
        schema = telemetry_schema.build_schema(
            telemetry_schema.parse_contract(changed)
        )
        self.assertEqual(
            schema["properties"]["anonymousId"]["pattern"],
            r"^[0-9a-f]{16}$",
        )

    def test_parser_rejects_disagreement_between_sender_and_validator(self) -> None:
        event_drift = CONTRACT_TEXT.replace(
            'if value != "cli_daily_active" { return false }',
            'if value != "cli_daily_other" { return false }',
        )
        self.assertNotEqual(event_drift, CONTRACT_TEXT)
        with self.assertRaisesRegex(telemetry_schema.ContractError, "validation requires"):
            telemetry_schema.parse_contract(event_drift)
        missing_field = CONTRACT_TEXT.replace(
            '    writer.field_str("command", command)\n', ""
        )
        self.assertNotEqual(missing_field, CONTRACT_TEXT)
        with self.assertRaisesRegex(telemetry_schema.ContractError, "disagree"):
            telemetry_schema.parse_contract(missing_field)

    def test_cli_check_and_regenerate_in_isolated_tree(self) -> None:
        expected = telemetry_schema.generate_module()
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            script = root / "blood" / "telemetry_schema.py"
            script.parent.mkdir()
            shutil.copy2(SCRIPT, script)
            shutil.copy2(CONTRACT, script.parent / "telemetry.blood")
            output = root / "telemetry" / "src" / "v1" / "ping-schema.gen.ts"
            output.parent.mkdir(parents=True)
            output.write_text(expected, encoding="utf-8")
            environment = {**os.environ, "PYTHONDONTWRITEBYTECODE": "1"}

            def run(*arguments: str) -> subprocess.CompletedProcess:
                return subprocess.run(
                    [sys.executable, str(script), *arguments],
                    cwd=root,
                    env=environment,
                    capture_output=True,
                    text=True,
                    check=False,
                )

            self.assertEqual(run("--check").returncode, 0)
            output.write_text(expected.replace("Blood telemetry contract", "stale"), encoding="utf-8")
            stale = run("--check")
            self.assertNotEqual(stale.returncode, 0)
            self.assertIn("out of date", stale.stderr)
            self.assertIn("stale", output.read_text(encoding="utf-8"))
            self.assertEqual(run().returncode, 0)
            self.assertEqual(output.read_text(encoding="utf-8"), expected)
            self.assertEqual(run("--check").returncode, 0)
            output.unlink()
            missing = run("--check")
            self.assertNotEqual(missing.returncode, 0)
            self.assertIn("cannot read", missing.stderr)

    def test_owned_recipe_and_readme_point_at_the_blood_contract(self) -> None:
        justfile = (ROOT / "telemetry" / "justfile").read_text(encoding="utf-8")
        self.assertIn("python3 blood/telemetry_schema.py", justfile)
        self.assertNotIn("nix run .#generate", justfile)
        readme = (ROOT / "telemetry" / "README.md").read_text(encoding="utf-8")
        self.assertIn("blood/telemetry.blood", readme)
        self.assertNotIn("telemetry.rs", readme)


if __name__ == "__main__":
    unittest.main()
