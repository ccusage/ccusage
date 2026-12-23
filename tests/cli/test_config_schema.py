"""Tests for the Python configuration schema generator."""

import copy
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GENERATOR_PATH = ROOT / "blood" / "config_schema.py"
SCHEMA_PATH = ROOT / "apps" / "ccusage" / "config-schema.json"
EXAMPLE_PATH = ROOT / "ccusage.example.json"
REPORTS = ["daily", "weekly", "monthly", "session"]
AGENTS = [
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
]


def load_generator():
    spec = importlib.util.spec_from_file_location(
        "config_schema_generator", GENERATOR_PATH
    )
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


GENERATOR = load_generator()


def schema_node(schema, path):
    node = schema["definitions"]["ccusage-config"]
    for segment in path:
        node = node["properties"][segment]
    return node


def schema_property(schema, path):
    parent, leaf = path[:-1], path[-1]
    return schema_node(schema, parent)["properties"].get(leaf)


def property_default(schema, path):
    prop = schema_property(schema, path)
    return prop.get("default") if prop is not None else None


def schema_properties(schema, path):
    return set(schema_node(schema, path)["properties"])


def pointer(root, reference):
    node = root
    for part in reference.lstrip("#/").split("/"):
        part = part.replace("~1", "/").replace("~0", "~")
        node = node[part]
    return node


def resolve_schema(schema, root):
    reference = schema.get("$ref")
    return pointer(root, reference) if reference else schema


def merge_all_of(schema, root):
    items = schema.get("allOf")
    if not isinstance(items, list):
        return schema
    merged = copy.deepcopy(schema)
    properties = merged.setdefault("properties", {})
    for item in items:
        resolved = resolve_schema(item, root)
        for key, value in resolved.get("properties", {}).items():
            properties[key] = copy.deepcopy(value)
    return merged


def allowed_additional_property(schema):
    additional = schema.get("additionalProperties")
    if isinstance(additional, dict):
        return additional
    if additional is not None and additional is not False:
        return additional
    return None


def assert_value_keys_allowed(value, schema, root):
    if not isinstance(value, dict):
        return
    schema = merge_all_of(resolve_schema(schema, root), root)
    properties = schema.get("properties")
    for key, child in value.items():
        if isinstance(properties, dict):
            if key in properties:
                child_schema = properties[key]
            else:
                child_schema = allowed_additional_property(schema)
                if child_schema is None:
                    raise AssertionError(f"schema does not allow config key {key}")
        else:
            child_schema = allowed_additional_property(schema)
            if child_schema is None:
                raise AssertionError(f"schema node has no properties: {schema!r}")
        assert_value_keys_allowed(child, child_schema, root)


def unknown_fields(value, schema, root, path, warnings):
    reference = schema.get("$ref")
    if isinstance(reference, str) and reference.startswith("#"):
        try:
            resolved = pointer(root, reference)
        except (KeyError, TypeError):
            resolved = None
        if resolved is not None:
            unknown_fields(value, resolved, root, path, warnings)
            return
    if isinstance(value, dict) and isinstance(schema.get("properties"), dict):
        properties = schema["properties"]
        for key, child in value.items():
            child_path = f"{path}.{key}"
            if key in properties:
                unknown_fields(child, properties[key], root, child_path, warnings)
            else:
                warnings.append(f"Unknown ccusage config key: {child_path}")
    elif isinstance(value, dict) and isinstance(
        schema.get("additionalProperties"), dict
    ):
        for key, child in value.items():
            unknown_fields(
                child,
                schema["additionalProperties"],
                root,
                f"{path}.{key}",
                warnings,
            )
    elif isinstance(value, list) and isinstance(schema.get("items"), dict):
        for index, child in enumerate(value):
            unknown_fields(
                child, schema["items"], root, f"{path}[{index}]", warnings
            )


def run_generator(args, cwd=ROOT):
    environment = {
        "PATH": os.environ.get("PATH", ""),
        "PYTHONUTF8": "1",
    }
    return subprocess.run(
        [sys.executable, str(GENERATOR_PATH), *args],
        cwd=str(cwd),
        env=environment,
        capture_output=True,
        text=True,
    )


class ConfigSchemaTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.text = GENERATOR.generate_config_schema_json()
        cls.schema = json.loads(cls.text)

    def test_generated_schema_matches_published_artifact_byte_for_byte(self):
        self.assertEqual(self.text.encode("utf-8"), SCHEMA_PATH.read_bytes())
        self.assertTrue(SCHEMA_PATH.read_bytes().endswith(b"\n"))

    def test_check_mode_accepts_published_artifact(self):
        result = run_generator(["--check"])
        self.assertEqual(result.returncode, 0, result.stderr)
        result = run_generator(["--check", "--output", str(SCHEMA_PATH)])
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_check_mode_fails_on_drift_without_rewriting(self):
        drifted = self.text.replace(
            '"title": "ccusage Configuration"',
            '"title": "drifted Configuration"',
        ).encode("utf-8")
        self.assertNotEqual(drifted, SCHEMA_PATH.read_bytes())
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "config-schema.json"
            path.write_bytes(drifted)
            result = run_generator(["--check", "--output", str(path)])
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("out of date", result.stderr)
            self.assertEqual(path.read_bytes(), drifted)

    def test_check_mode_fails_when_output_is_missing(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "missing.json"
            result = run_generator(["--check", "--output", str(path)])
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(path.exists())

    def test_output_option_writes_schema_byte_for_byte(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "config-schema.json"
            result = run_generator(["--output", str(path)], cwd=directory)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(path.read_bytes(), SCHEMA_PATH.read_bytes())
            result = run_generator(["--check", "--output", str(path)], cwd=directory)
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_no_args_regenerates_default_output_relative_to_script(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "blood").mkdir()
            shutil.copyfile(GENERATOR_PATH, root / "blood" / "config_schema.py")
            (root / "apps" / "ccusage").mkdir(parents=True)
            environment = {"PATH": os.environ.get("PATH", ""), "PYTHONUTF8": "1"}
            result = subprocess.run(
                [sys.executable, str(root / "blood" / "config_schema.py")],
                cwd=str(root),
                env=environment,
                capture_output=True,
                text=True,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            output = root / "apps" / "ccusage" / "config-schema.json"
            self.assertEqual(output.read_bytes(), SCHEMA_PATH.read_bytes())

    def test_schema_option_sets_expose_expected_keys(self):
        shared = {
            "all",
            "breakdown",
            "color",
            "compact",
            "debug",
            "debugSamples",
            "jq",
            "json",
            "mode",
            "noColor",
            "noCost",
            "noOffline",
            "offline",
            "order",
            "pricingOverrides",
            "since",
            "singleThread",
            "timezone",
            "until",
        }
        self.assertEqual(
            schema_properties(self.schema, ["defaults"]),
            shared | {"project", "startOfWeek"},
        )
        self.assertEqual(
            schema_properties(self.schema, ["commands", "daily"]),
            shared | {"instances", "project", "projectAliases"},
        )
        self.assertEqual(
            schema_properties(self.schema, ["commands", "weekly"]),
            shared | {"project", "startOfWeek"},
        )
        self.assertEqual(
            schema_properties(self.schema, ["commands", "blocks"]),
            shared
            | {"active", "project", "recent", "sessionLength", "tokenLimit"},
        )
        self.assertEqual(
            schema_properties(self.schema, ["commands", "statusline"]),
            {
                "cache",
                "contextLowThreshold",
                "contextMediumThreshold",
                "costSource",
                "debug",
                "modelLabelAliases",
                "noCache",
                "noOffline",
                "offline",
                "pricingOverrides",
                "refreshInterval",
                "timezone",
                "visualBurnRate",
            },
        )
        self.assertEqual(
            schema_properties(self.schema, ["codex", "defaults"]),
            shared | {"speed", "startOfWeek"},
        )
        self.assertEqual(
            schema_properties(self.schema, ["pi", "defaults"]),
            shared | {"piPath", "piAgentDir", "startOfWeek"},
        )
        self.assertIsNotNone(schema_property(self.schema, ["pi", "stores"]))
        self.assertEqual(
            schema_properties(self.schema, ["openclaw", "defaults"]),
            shared | {"openClawPath", "startOfWeek"},
        )
        weekly_defaults = shared | {"startOfWeek"}
        for agent in ["grok", "antigravity", "zcode", "cline"]:
            self.assertEqual(
                schema_properties(self.schema, [agent, "defaults"]),
                weekly_defaults,
                agent,
            )
        self.assertEqual(
            schema_properties(self.schema, ["cline", "commands", "weekly"]),
            weekly_defaults,
        )

    def test_agent_configs_expose_only_supported_option_sets(self):
        self.assertIsNotNone(
            schema_property(self.schema, ["codex", "defaults", "speed"])
        )
        for agent in ["opencode", "amp", "droid", "codebuff"]:
            self.assertIsNone(
                schema_property(self.schema, [agent, "defaults", "speed"]), agent
            )
        self.assertIsNotNone(
            schema_property(self.schema, ["pi", "defaults", "piPath"])
        )
        self.assertIsNotNone(schema_property(self.schema, ["pi", "stores"]))
        self.assertIsNone(
            schema_property(self.schema, ["goose", "defaults", "piPath"])
        )
        self.assertIsNotNone(
            schema_property(self.schema, ["openclaw", "defaults", "openClawPath"])
        )
        for agent in ["kilo", "gemini", "antigravity", "kimi", "qwen"]:
            self.assertIsNone(
                schema_property(
                    self.schema, [agent, "defaults", "openClawPath"]
                ),
                agent,
            )
        self.assertIsNotNone(
            schema_property(self.schema, ["cline", "commands", "weekly"])
        )
        self.assertIsNone(
            schema_property(self.schema, ["grok", "defaults", "grokPath"])
        )
        self.assertIsNone(
            schema_property(self.schema, ["openclaw", "defaults", "grokPath"])
        )

    def test_schema_exposes_project_in_every_claude_report_section(self):
        self.assertIsNotNone(
            schema_property(self.schema, ["claude", "defaults", "project"])
        )
        for report in ["daily", "weekly", "monthly", "session", "blocks"]:
            self.assertIsNotNone(
                schema_property(self.schema, ["commands", report, "project"]),
                report,
            )
            self.assertIsNotNone(
                schema_property(
                    self.schema, ["claude", "commands", report, "project"]
                ),
                report,
            )
        self.assertIsNone(
            schema_property(self.schema, ["codex", "defaults", "project"])
        )
        self.assertIsNone(
            schema_property(
                self.schema, ["claude", "commands", "statusline", "project"]
            )
        )

    def test_generated_schema_does_not_accept_null_config_values(self):
        self.assertNotIn('"null"', self.text)
        limit = schema_property(self.schema, ["commands", "blocks", "tokenLimit"])
        types = [branch["type"] for branch in limit["anyOf"]]
        self.assertEqual(types, ["string", "integer"])

    def test_token_limit_schema_requires_max_or_positive_integers(self):
        limit = schema_property(self.schema, ["commands", "blocks", "tokenLimit"])
        self.assertEqual(limit["anyOf"][1]["minimum"], 1.0)
        self.assertEqual(limit["anyOf"][1]["type"], "integer")
        self.assertEqual(
            limit["anyOf"][0]["pattern"], r"^(max|\+?0*[1-9][0-9]*)$"
        )
        self.assertEqual(
            limit["description"], "Token limit for session block calculations."
        )

    def test_generated_schema_keeps_legacy_root_definition_shape(self):
        self.assertEqual(
            self.schema["$ref"], "#/definitions/ccusage-config"
        )
        self.assertEqual(set(self.schema["definitions"]), {"ccusage-config"})
        root = self.schema["definitions"]["ccusage-config"]
        self.assertEqual(
            set(root["properties"]),
            {
                "$schema",
                "amp",
                "antigravity",
                "claude",
                "cline",
                "codebuff",
                "codex",
                "commands",
                "copilot",
                "defaults",
                "droid",
                "dsh",
                "gemini",
                "goose",
                "grok",
                "hermes",
                "kilo",
                "kimi",
                "openclaw",
                "opencode",
                "pi",
                "qwen",
                "zcode",
            },
        )
        self.assertIsInstance(root["properties"]["defaults"]["properties"], dict)
        self.assertIs(root["additionalProperties"], False)
        self.assertEqual(root["description"], "Configuration file for ccusage")
        self.assertEqual(
            root["markdownDescription"], root["description"]
        )
        self.assertEqual(self.schema["title"], "ccusage Configuration")
        self.assertEqual(
            self.schema["$schema"], "https://json-schema.org/draft-07/schema#"
        )
        self.assertEqual(set(self.schema), {
            "$ref",
            "$schema",
            "definitions",
            "examples",
            "title",
        })

    def test_schema_allows_cli_config_file_shape(self):
        config = {
            "$schema": "https://ccusage.com/config-schema.json",
            "defaults": {
                "json": True,
                "compact": True,
                "timezone": "Asia/Tokyo",
            },
            "commands": {
                "daily": {"since": "20260101"},
                "weekly": {"startOfWeek": "monday"},
            },
            "claude": {
                "commands": {
                    "weekly": {"startOfWeek": "monday"},
                    "blocks": {
                        "active": True,
                        "tokenLimit": "500000",
                        "sessionLength": 6,
                    },
                    "statusline": {
                        "visualBurnRate": "emoji-text",
                        "costSource": "both",
                        "refreshInterval": 3,
                    },
                }
            },
            "codex": {
                "commands": {
                    "monthly": {"speed": "standard", "since": "20260101"}
                }
            },
            "opencode": {"commands": {"weekly": {"json": True}}},
            "amp": {"commands": {"daily": {"breakdown": True}}},
            "droid": {"commands": {"daily": {"json": True}}},
            "codebuff": {"commands": {"daily": {"json": True}}},
            "pi": {
                "stores": [{"name": "omp", "path": "~/.omp/agent/sessions"}],
                "commands": {"daily": {"piPath": "/tmp/pi-sessions"}},
            },
            "goose": {"commands": {"daily": {"json": True}}},
            "openclaw": {
                "commands": {"daily": {"openClawPath": "/tmp/openclaw"}}
            },
            "hermes": {"commands": {"daily": {"json": True}}},
            "kilo": {"commands": {"daily": {"json": True}}},
            "copilot": {"commands": {"session": {"json": True}}},
            "gemini": {"commands": {"session": {"json": True}}},
            "kimi": {"commands": {"session": {"json": True}}},
            "qwen": {"commands": {"session": {"json": True}}},
            "cline": {"commands": {"weekly": {"json": True}}},
        }
        assert_value_keys_allowed(config, self.schema, self.schema)

    def test_schema_allows_agent_command_keys_with_agent_report_options(self):
        config = {
            "commands": {
                "daily": {"since": "20260101"},
                "codex daily": {"speed": "fast"},
                "codex:monthly": {"speed": "standard"},
                "codex weekly": {"speed": "fast"},
                "codex:weekly": {"mode": "display"},
                "claude blocks": {"tokenLimit": "500000"},
                "claude:statusline": {"refreshInterval": 3},
            },
            "codex": {"commands": {"weekly": {"speed": "fast"}}},
        }
        assert_value_keys_allowed(config, self.schema, self.schema)
        commands = schema_node(self.schema, ["commands"])["properties"]
        for agent in AGENTS:
            for report in REPORTS:
                for key in (f"{agent} {report}", f"{agent}:{report}"):
                    self.assertIn(key, commands)
        for key in ["codex:blocks", "amp statusline", "unknown daily"]:
            self.assertNotIn(key, commands)

    def test_schema_allows_repository_example_config(self):
        config = json.loads(EXAMPLE_PATH.read_text(encoding="utf-8"))
        assert_value_keys_allowed(config, self.schema, self.schema)

    def test_published_example_uses_valid_config_keys(self):
        self.assertEqual(len(self.schema["examples"]), 1)
        example = self.schema["examples"][0]
        assert_value_keys_allowed(example, self.schema, self.schema)
        warnings = []
        unknown_fields(example, self.schema, self.schema, "$", warnings)
        self.assertEqual(warnings, [])

    def test_schema_accepts_week_starts_at_each_weekly_config_layer(self):
        for agent in AGENTS:
            config = {
                "defaults": {"startOfWeek": "monday"},
                "commands": {
                    "weekly": {"startOfWeek": "tuesday"},
                    f"{agent} weekly": {"startOfWeek": "wednesday"},
                    f"{agent}:weekly": {"startOfWeek": "thursday"},
                },
                agent: {
                    "defaults": {"startOfWeek": "friday"},
                    "commands": {"weekly": {"startOfWeek": "saturday"}},
                },
            }
            assert_value_keys_allowed(config, self.schema, self.schema)
            warnings = []
            unknown_fields(config, self.schema, self.schema, "$", warnings)
            self.assertEqual(warnings, [], agent)

    def test_generated_schema_exposes_cli_defaults(self):
        self.assertIs(property_default(self.schema, ["defaults", "json"]), False)
        self.assertEqual(
            property_default(self.schema, ["defaults", "mode"]), "auto"
        )
        self.assertEqual(
            property_default(self.schema, ["defaults", "debugSamples"]), 5
        )
        self.assertIsNone(
            property_default(self.schema, ["commands", "weekly", "startOfWeek"])
        )
        self.assertEqual(
            property_default(
                self.schema, ["claude", "commands", "weekly", "startOfWeek"]
            ),
            "sunday",
        )
        self.assertEqual(
            property_default(
                self.schema, ["commands", "blocks", "sessionLength"]
            ),
            5.0,
        )
        self.assertIs(
            property_default(
                self.schema, ["commands", "statusline", "offline"]
            ),
            True,
        )
        self.assertEqual(
            property_default(
                self.schema, ["commands", "statusline", "visualBurnRate"]
            ),
            "off",
        )
        self.assertEqual(
            property_default(
                self.schema, ["commands", "statusline", "refreshInterval"]
            ),
            1,
        )
        self.assertEqual(
            property_default(
                self.schema, ["commands", "statusline", "contextLowThreshold"]
            ),
            50,
        )
        self.assertEqual(
            property_default(
                self.schema,
                ["commands", "statusline", "contextMediumThreshold"],
            ),
            80,
        )
        self.assertEqual(
            property_default(
                self.schema, ["codex", "defaults", "speed"]
            ),
            "auto",
        )

    def test_every_agent_report_section_exposes_runtime_defaults(self):
        for agent in AGENTS:
            for report in REPORTS:
                path = [agent, "commands", report]
                session_id_entries = (
                    agent == "claude" and report == "session"
                )
                self.assertEqual(
                    property_default(self.schema, path + ["order"]),
                    None if session_id_entries else (
                        "desc" if report == "session" else "asc"
                    ),
                    f"{path} order",
                )
                for option, value in [("json", False), ("mode", "auto")]:
                    self.assertEqual(
                        property_default(self.schema, path + [option]),
                        value,
                        f"{path} {option}",
                    )
            self.assertEqual(
                property_default(
                    self.schema, [agent, "commands", "weekly", "startOfWeek"]
                ),
                "sunday" if agent == "claude" else "monday",
                agent,
            )

    def test_defaults_sections_expose_only_defaults_every_command_shares(self):
        for path in [["defaults"], ["claude", "defaults"], ["codex", "defaults"]]:
            self.assertIs(
                property_default(self.schema, path + ["json"]), False, path
            )
            for option in ["order", "offline"]:
                self.assertIsNone(
                    property_default(self.schema, path + [option]),
                    f"{path} {option}",
                )
        self.assertIsNone(
            property_default(self.schema, ["defaults", "startOfWeek"])
        )
        for report in REPORTS:
            self.assertIsNone(
                property_default(self.schema, ["commands", report, "order"]),
                report,
            )
        self.assertIsNone(
            property_default(self.schema, ["defaults", "all"])
        )
        self.assertEqual(
            property_default(
                self.schema, ["claude", "defaults", "startOfWeek"]
            ),
            "sunday",
        )
        self.assertIs(
            property_default(self.schema, ["pi", "defaults", "offline"]), False
        )

    def test_split_default_descriptions_match_report_context(self):
        split = (
            "Sort order. Defaults to `desc` (highest cost first) for session "
            "lists and `asc` (oldest first) for every other report."
        )
        self.assertEqual(
            schema_property(self.schema, ["defaults", "order"])["description"],
            split,
        )
        self.assertEqual(
            schema_property(self.schema, ["claude", "defaults", "order"])[
                "description"
            ],
            split,
        )
        self.assertEqual(
            schema_property(self.schema, ["codex", "defaults", "order"])[
                "description"
            ],
            split,
        )
        multi = (
            "Sort order for every section of the report. Defaults to `desc` "
            "(highest cost first) for session sections and `asc` (oldest "
            "first) for daily, weekly and monthly sections."
        )
        for report in REPORTS:
            self.assertEqual(
                schema_property(self.schema, ["commands", report, "order"])[
                    "description"
                ],
                multi,
                report,
            )
        session_order = schema_property(
            self.schema, ["claude", "commands", "session", "order"]
        )
        self.assertEqual(
            session_order["description"],
            "Sort order. Defaults to `desc` (highest cost first) for the "
            "session list and `asc` (oldest first) for `--id` entries.",
        )
        self.assertNotIn("default", session_order)
        self.assertEqual(
            schema_property(self.schema, ["commands", "weekly", "startOfWeek"])[
                "description"
            ],
            "First day of week for weekly grouping. Defaults to `sunday` for "
            "`ccusage claude weekly` and `monday` for every other weekly "
            "report.",
        )

    def test_generated_schema_exposes_named_pi_stores(self):
        stores = schema_property(self.schema, ["pi", "stores"])
        self.assertEqual(stores["type"], "array")
        self.assertEqual(
            set(stores["items"]["properties"]), {"name", "path"}
        )
        self.assertEqual(
            stores["items"]["properties"]["name"]["pattern"],
            "^[a-z][a-z0-9_-]{0,31}$",
        )
        self.assertEqual(stores["items"]["required"], ["name", "path"])
        self.assertIs(stores["items"]["additionalProperties"], False)
        self.assertEqual(
            stores["description"],
            "Additional named pi-format session stores included in all-agent reports.",
        )

    def test_codex_statusline_schema_exposes_shared_options_with_offline_default(
        self,
    ):
        self.assertIs(
            property_default(
                self.schema, ["codex", "commands", "statusline", "offline"]
            ),
            True,
        )
        for option in [
            "json",
            "jq",
            "mode",
            "noCost",
            "since",
            "until",
            "timezone",
            "offline",
            "noOffline",
            "singleThread",
            "pricingOverrides",
            "speed",
        ]:
            prop = schema_property(
                self.schema, ["codex", "commands", "statusline", option]
            )
            self.assertIsNotNone(prop, option)
            self.assertNotIn("description", prop, option)
            self.assertNotIn("markdownDescription", prop, option)
        self.assertEqual(
            property_default(
                self.schema, ["codex", "commands", "statusline", "speed"]
            ),
            "auto",
        )
        for option in [
            "breakdown",
            "compact",
            "order",
            "debug",
            "all",
            "color",
        ]:
            self.assertIsNone(
                schema_property(
                    self.schema, ["codex", "commands", "statusline", option]
                ),
                option,
            )
        for name in ["codex statusline", "codex:statusline"]:
            self.assertEqual(
                schema_property(self.schema, ["commands", name]),
                {
                    "$ref": (
                        "#/definitions/ccusage-config/properties/codex/"
                        "properties/commands/properties/statusline"
                    )
                },
            )

    def test_codex_statusline_section_reports_a_missing_option(self):
        shared = GENERATOR.option_maps()[0]
        with self.assertRaisesRegex(
            ValueError,
            "missing object schema for Codex statusline option 'speed'",
        ):
            GENERATOR.codex_statusline_section(shared, {}, True)

    def test_agent_specific_option_edges(self):
        self.assertIs(
            self.schema["definitions"]["ccusage-config"][
                "additionalProperties"
            ],
            False,
        )
        self.assertIsNone(
            property_default(self.schema, ["commands", "daily", "order"])
        )
        daily = schema_property(self.schema, ["commands", "daily"])
        self.assertIn("instances", daily["properties"])
        self.assertIn("projectAliases", daily["properties"])
        self.assertNotIn("speed", daily["properties"])
        self.assertIs(
            property_default(
                self.schema, ["claude", "commands", "statusline", "offline"]
            ),
            True,
        )
        self.assertEqual(
            schema_property(self.schema, ["claude", "commands", "statusline"])[
                "properties"
            ]["offline"],
            schema_property(
                self.schema, ["commands", "statusline"]
            )["properties"]["offline"],
        )
        self.assertIs(
            property_default(
                self.schema, ["commands", "statusline", "offline"]
            ),
            True,
        )
        self.assertIsNone(
            property_default(
                self.schema, ["codex", "defaults", "offline"]
            )
        )
        self.assertEqual(
            property_default(self.schema, ["codex", "defaults", "startOfWeek"]),
            "monday",
        )
        opencode_weekly = schema_property(
            self.schema, ["opencode", "commands", "weekly"]
        )["properties"]
        self.assertIn("startOfWeek", opencode_weekly)
        self.assertNotIn("speed", opencode_weekly)
        self.assertNotIn("piPath", opencode_weekly)
        self.assertNotIn("openClawPath", opencode_weekly)
        self.assertNotIn("project", opencode_weekly)


if __name__ == "__main__":
    unittest.main()
