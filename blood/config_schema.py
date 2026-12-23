"""Generate the ccusage configuration JSON schema."""

from __future__ import annotations

import argparse
import copy
import json
import math
import sys
from decimal import Decimal
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
OUTPUT = ROOT / "apps" / "ccusage" / "config-schema.json"

WEEK_DAYS = [
    "sunday",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
]
REPORTS = ["daily", "weekly", "monthly", "session"]
DEFAULT_WEEK_START = "monday"
CLAUDE_WEEK_START = "sunday"
SPLIT_ORDER_DEFAULTS = (
    "Sort order. Defaults to `desc` (highest cost first) for session lists and "
    "`asc` (oldest first) for every other report."
)
MULTI_SECTION_ORDER = (
    "Sort order for every section of the report. Defaults to `desc` (highest "
    "cost first) for session sections and `asc` (oldest first) for daily, "
    "weekly and monthly sections."
)
CLAUDE_SESSION_ORDER = (
    "Sort order. Defaults to `desc` (highest cost first) for the session list "
    "and `asc` (oldest first) for `--id` entries."
)
AGENTS = [
    ("claude", "Claude Code"),
    ("codex", "Codex"),
    ("opencode", "OpenCode"),
    ("amp", "Amp"),
    ("droid", "Droid"),
    ("codebuff", "Codebuff"),
    ("hermes", "Hermes Agent"),
    ("pi", "pi-agent"),
    ("goose", "Goose"),
    ("openclaw", "OpenClaw"),
    ("kilo", "Kilo"),
    ("copilot", "GitHub Copilot CLI"),
    ("gemini", "Gemini CLI"),
    ("antigravity", "Antigravity"),
    ("kimi", "Kimi"),
    ("qwen", "Qwen"),
    ("grok", "Grok Build CLI"),
    ("zcode", "ZCode"),
    ("cline", "Cline"),
    ("dsh", "DeepSeek Harness"),
]
PRICING_OVERRIDE_FIELDS = {
    "inputCostPerToken": "number",
    "outputCostPerToken": "number",
    "cacheCreationInputTokenCost": "number",
    "cacheCreationInputTokenCostAbove1hr": "number",
    "cacheReadInputTokenCost": "number",
    "inputCostPerTokenAbove200kTokens": "number",
    "outputCostPerTokenAbove200kTokens": "number",
    "cacheCreationInputTokenCostAbove200kTokens": "number",
    "cacheReadInputTokenCostAbove200kTokens": "number",
    "maxInputTokens": "integer",
    "fastMultiplier": "number",
    "flexMultiplier": "number",
}
MISSING = object()
PRINT_WIDTH = 80
TAB_WIDTH = 2


def boolean(description):
    return {"type": "boolean", "description": description}


def string(description, pattern=None):
    schema = {"type": "string", "description": description}
    if pattern is not None:
        schema["pattern"] = pattern
    return schema


def choice(description, values):
    return {"type": "string", "enum": list(values), "description": description}


def integer(description, format="uint", minimum=0.0):
    return {
        "type": "integer",
        "format": format,
        "minimum": minimum,
        "description": description,
    }


def pricing_overrides(description):
    properties = {}
    for name, kind in PRICING_OVERRIDE_FIELDS.items():
        if kind == "number":
            properties[name] = {"type": "number", "format": "double"}
        else:
            properties[name] = {"type": "integer", "format": "uint64", "minimum": 0.0}
    return {
        "type": "object",
        "description": description,
        "additionalProperties": {"type": "object", "properties": properties},
    }


def token_limit():
    return {
        "description": "Token limit for session block calculations.",
        "anyOf": [
            {"type": "string", "pattern": r"^(max|\+?0*[1-9][0-9]*)$"},
            {"type": "integer", "format": "uint64", "minimum": 1.0},
        ],
    }


def pi_stores():
    return {
        "type": "array",
        "items": {
            "type": "object",
            "properties": {
                "name": string(
                    "Agent name to use for this pi-format store in all-agent reports.",
                    "^[a-z][a-z0-9_-]{0,31}$",
                ),
                "path": string(
                    "Path to this pi-format sessions directory. Comma-separated lists are supported."
                ),
            },
            "required": ["name", "path"],
        },
    }


def option_maps():
    shared = {
        "since": string("Filter from date (YYYY-MM-DD or YYYYMMDD)."),
        "until": string("Filter until date (inclusive)."),
        "json": boolean("Output in JSON format."),
        "mode": choice("Cost calculation mode.", ["auto", "calculate", "display"]),
        "debug": boolean("Show pricing mismatch information for debugging."),
        "debugSamples": integer(
            "Number of sample discrepancies to show in debug output."
        ),
        "order": choice("Sort order.", ["desc", "asc"]),
        "breakdown": boolean("Show per-model cost breakdown."),
        "offline": boolean("Use cached pricing data where supported."),
        "noOffline": boolean("Disable cached pricing data where supported."),
        "color": boolean("Enable colored output."),
        "noColor": boolean("Disable colored output."),
        "timezone": string("Timezone for date grouping (IANA)."),
        "jq": string("jq filter to apply to JSON output."),
        "compact": boolean("Force compact table layout for narrow terminals."),
        "singleThread": boolean("Disable parallel file processing."),
        "noCost": boolean("Hide cost information in table and JSON output."),
        "pricingOverrides": pricing_overrides(
            "Runtime pricing overrides keyed by raw model name."
        ),
    }
    shared["all"] = boolean(
        "Accepted for compatibility; all detected supported agents are included by default."
    )
    set_defaults(
        shared,
        {
            "json": False,
            "mode": "auto",
            "debug": False,
            "debugSamples": 5,
            "breakdown": False,
            "offline": False,
            "noOffline": False,
            "color": False,
            "noColor": False,
            "compact": False,
            "singleThread": False,
            "noCost": False,
        },
    )
    daily = {
        "instances": boolean("Show per-session project instances."),
        "projectAliases": string(
            "JSON object or path mapping project paths to display aliases."
        ),
    }
    claude = {
        "project": string(
            "Filter Claude Code daily, weekly, monthly, session, and blocks reports to one project."
        ),
    }
    weekly = {
        "startOfWeek": choice(
            "First day of week for weekly grouping.", WEEK_DAYS
        ),
    }
    blocks = {
        "active": boolean("Show the active session block."),
        "recent": boolean("Show recent session blocks."),
        "tokenLimit": token_limit(),
        "sessionLength": {
            "type": "number",
            "format": "double",
            "description": "Session block duration in hours.",
        },
    }
    set_defaults(blocks, {"sessionLength": 5.0})
    statusline = {
        "offline": boolean("Use cached pricing data where supported."),
        "noOffline": boolean("Disable cached pricing data where supported."),
        "visualBurnRate": choice(
            "Visual burn-rate display mode.", ["off", "emoji", "text", "emoji-text"]
        ),
        "costSource": choice(
            "Source for statusline cost calculation.",
            ["auto", "ccusage", "cc", "both"],
        ),
        "cache": boolean("Enable statusline cache."),
        "noCache": boolean("Disable statusline cache."),
        "refreshInterval": integer(
            "Statusline refresh interval in seconds.", format="uint64"
        ),
        "contextLowThreshold": integer(
            "Percentage threshold for low context warning.", format="uint64"
        ),
        "contextMediumThreshold": integer(
            "Percentage threshold for medium context warning.", format="uint64"
        ),
        "timezone": string("Timezone for date grouping (IANA)."),
        "debug": boolean("Show statusline debug information."),
        "modelLabelAliases": {
            "type": "object",
            "description": "Map model identifiers to short display labels.",
            "additionalProperties": {"type": "string"},
        },
        "pricingOverrides": pricing_overrides(
            "Runtime pricing overrides keyed by raw model name."
        ),
    }
    set_defaults(
        statusline,
        {
            "noOffline": False,
            "visualBurnRate": "off",
            "costSource": "auto",
            "cache": True,
            "noCache": False,
            "refreshInterval": 1,
            "contextLowThreshold": 50,
            "contextMediumThreshold": 80,
            "debug": False,
        },
    )
    codex = {
        "speed": choice(
            "Codex speed normalization strategy.",
            ["auto", "standard", "fast", "flex"],
        ),
    }
    set_defaults(codex, {"speed": "auto"})
    pi = {
        "piPath": string(
            "Path or comma-separated paths to pi-agent sessions directories."
        ),
        "piAgentDir": string(
            "Path or comma-separated paths to pi agent directories; ccusage reads each directory's `sessions` store."
        ),
    }
    openclaw = {
        "openClawPath": string(
            "Path or comma-separated paths to OpenClaw data directories."
        ),
    }
    return shared, daily, claude, weekly, blocks, statusline, codex, pi, openclaw


def set_defaults(options, defaults):
    for key, value in defaults.items():
        options[key]["default"] = copy.deepcopy(value)


def object_schema(properties):
    return {"type": "object", "properties": properties}


def option_section(sections):
    properties = {}
    for section in sections:
        for key, value in section.items():
            properties[key] = copy.deepcopy(value)
    return object_schema(properties)


def described(schema, description):
    schema["description"] = description
    return schema


def with_options(section, options):
    for key, value in options.items():
        section["properties"][key] = copy.deepcopy(value)
    return section


def with_defaults(schema, defaults):
    for key, value in defaults:
        schema["properties"][key]["default"] = copy.deepcopy(value)
    return schema


def with_agreed_defaults(section, sections):
    for key, property_schema in list(section["properties"].items()):
        found = []
        for other in sections:
            other_properties = other.get("properties", {})
            if key in other_properties:
                found.append(other_properties[key].get("default", MISSING))
        first = found[0] if found else MISSING
        if first is not MISSING and all(
            value is not MISSING
            and type(value) is type(first)
            and value == first
            for value in found
        ):
            property_schema["default"] = copy.deepcopy(first)
        else:
            property_schema.pop("default", None)
    return section


def codex_statusline_section(shared, codex, offline_by_default=True):
    keys = [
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
    ]
    properties = {}
    for key in keys:
        if key not in shared or not isinstance(shared[key], dict):
            raise ValueError(
                f"missing object schema for Codex statusline option '{key}'"
            )
        property_schema = copy.deepcopy(shared[key])
        property_schema.pop("description", None)
        if key == "offline":
            property_schema["default"] = offline_by_default
        properties[key] = property_schema
    if "speed" not in codex or not isinstance(codex["speed"], dict):
        raise ValueError(
            "missing object schema for Codex statusline option 'speed'"
        )
    property_schema = copy.deepcopy(codex["speed"])
    property_schema.pop("description", None)
    properties["speed"] = property_schema
    return object_schema(properties)


def generate_config_schema_json():
    (
        shared,
        daily,
        claude,
        weekly,
        blocks,
        statusline,
        codex,
        pi,
        openclaw,
    ) = option_maps()
    stores = pi_stores()

    def report_section(options, report, week_start):
        section = option_section(options)
        if report == "weekly":
            section = with_options(section, weekly)
            section = with_defaults(section, [("startOfWeek", week_start)])
        return with_defaults(
            section,
            [("order", "desc" if report == "session" else "asc")],
        )

    def report_commands(options, daily_options, week_start):
        return {
            report: report_section(
                daily_options if report == "daily" else options,
                report,
                week_start,
            )
            for report in REPORTS
        }

    def extra_section(kind):
        if kind == "blocks":
            return with_defaults(
                option_section([shared, claude, blocks]), [("order", "asc")]
            )
        if kind == "claude-statusline":
            return with_defaults(
                option_section([statusline]), [("offline", True)]
            )
        if kind == "codex-statusline":
            return codex_statusline_section(shared, codex)
        raise ValueError(f"unknown extra command kind {kind}")

    claude_options = [shared, claude]
    claude_daily_options = [shared, claude, daily]
    root_commands = report_commands(
        claude_options, claude_daily_options, CLAUDE_WEEK_START
    )
    root_commands["blocks"] = extra_section("blocks")
    root_commands["statusline"] = extra_section("claude-statusline")

    agent_schemas = []
    for name, label in AGENTS:
        if name == "claude":
            options = claude_options
            daily_options = claude_daily_options
            week_start = CLAUDE_WEEK_START
        elif name == "codex":
            options = [shared, codex]
            daily_options = options
            week_start = DEFAULT_WEEK_START
        elif name == "pi":
            options = [shared, pi]
            daily_options = options
            week_start = DEFAULT_WEEK_START
        elif name == "openclaw":
            options = [shared, openclaw]
            daily_options = options
            week_start = DEFAULT_WEEK_START
        else:
            options = [shared]
            daily_options = options
            week_start = DEFAULT_WEEK_START
        commands = report_commands(options, daily_options, week_start)
        if name == "claude":
            order = commands["session"]["properties"]["order"]
            order.pop("default", None)
            order["description"] = CLAUDE_SESSION_ORDER
        if name == "claude":
            commands["blocks"] = extra_section("blocks")
            commands["statusline"] = extra_section("claude-statusline")
        elif name == "codex":
            commands["statusline"] = extra_section("codex-statusline")
        if name == "claude":
            defaults = option_section(
                [shared, claude, daily, weekly, blocks, statusline]
            )
        else:
            defaults = with_options(option_section(options), weekly)
        defaults = with_agreed_defaults(defaults, list(commands.values()))
        defaults["properties"]["order"]["description"] = SPLIT_ORDER_DEFAULTS
        agent_schemas.append((name, label, defaults, commands))

    split_week_start = (
        "First day of week for weekly grouping. Defaults to "
        f"`{CLAUDE_WEEK_START}` for `ccusage claude weekly` and "
        f"`{DEFAULT_WEEK_START}` for every other weekly report."
    )
    all_command_maps = [root_commands] + [
        commands for _, _, _, commands in agent_schemas
    ]
    root_defaults = with_options(option_section(claude_options), weekly)
    root_defaults = with_agreed_defaults(
        root_defaults,
        [
            section
            for commands in all_command_maps
            for section in commands.values()
        ],
    )
    root_defaults["properties"]["startOfWeek"]["description"] = split_week_start
    root_defaults["properties"]["order"]["description"] = SPLIT_ORDER_DEFAULTS

    processed_root_commands = {}
    for name, section in root_commands.items():
        covered = REPORTS if name in REPORTS else [name]
        sections = [
            commands[command_name]
            for commands in all_command_maps
            for command_name in covered
            if command_name in commands
        ]
        processed = with_agreed_defaults(copy.deepcopy(section), sections)
        if name == "weekly":
            processed["properties"]["startOfWeek"][
                "description"
            ] = split_week_start
        if len(covered) > 1:
            processed["properties"]["order"]["description"] = MULTI_SECTION_ORDER
        processed_root_commands[name] = processed
    root_commands = processed_root_commands

    properties = {
        "$schema": {
            "description": "JSON Schema URL for validation and autocomplete.",
            "type": "string",
        },
        "defaults": described(
            root_defaults,
            "Default values for all-agent reports and legacy Claude commands.",
        ),
        "commands": described(
            object_schema(root_commands),
            "Command-specific configuration for all-agent reports.",
        ),
    }
    for name, label, defaults, commands in agent_schemas:
        agent_properties = {
            "defaults": defaults,
            "commands": object_schema(commands),
        }
        if name == "pi":
            agent_properties["stores"] = described(
                copy.deepcopy(stores),
                "Additional named pi-format session stores included in all-agent reports.",
            )
        properties[name] = described(
            object_schema(agent_properties),
            f"{label} configuration.",
        )

    schema = object_schema(properties)
    schema["$schema"] = "https://json-schema.org/draft-07/schema#"
    schema["title"] = "ccusage Configuration"
    schema["description"] = "Configuration file for ccusage"
    enrich_schema(schema)
    wrap_root_schema(schema)
    add_agent_command_references(schema)
    schema["examples"] = [example_config()]
    return serialize(schema) + "\n"


def enrich_schema(value):
    if isinstance(value, dict):
        if "description" in value:
            value.setdefault("markdownDescription", value["description"])
        if "properties" in value:
            value.setdefault("additionalProperties", False)
        for child in value.values():
            enrich_schema(child)
    elif isinstance(value, list):
        for child in value:
            enrich_schema(child)


def wrap_root_schema(schema):
    schema.pop("definitions", None)
    root_definition = {}
    for key in [
        "additionalProperties",
        "description",
        "markdownDescription",
        "properties",
        "type",
    ]:
        if key in schema:
            root_definition[key] = schema.pop(key)
    schema["$ref"] = "#/definitions/ccusage-config"
    schema["definitions"] = {"ccusage-config": root_definition}


def add_agent_command_references(schema):
    config = (
        schema.get("definitions", {})
        .get("ccusage-config", {})
        .get("properties")
    )
    if not isinstance(config, dict):
        return
    commands = (
        config.get("commands", {}).get("properties")
    )
    if not isinstance(commands, dict):
        return
    references = {}
    for agent, agent_schema in config.items():
        reports = (
            agent_schema.get("properties", {})
            .get("commands", {})
            .get("properties")
            if isinstance(agent_schema, dict)
            else None
        )
        if not isinstance(reports, dict):
            continue
        for report in reports:
            reference = {
                "$ref": (
                    "#/definitions/ccusage-config/properties/"
                    f"{agent}/properties/commands/properties/{report}"
                )
            }
            references[f"{agent} {report}"] = copy.deepcopy(reference)
            references[f"{agent}:{report}"] = copy.deepcopy(reference)
    commands.update(references)


def example_config():
    return {
        "$schema": "https://ccusage.com/config-schema.json",
        "defaults": {
            "json": False,
            "timezone": "Asia/Tokyo",
            "pricingOverrides": {
                "[pi] gpt-5.4": {
                    "inputCostPerToken": 0.0000025,
                    "outputCostPerToken": 0.000015,
                    "cacheReadInputTokenCost": 0.00000025,
                }
            },
        },
        "claude": {
            "defaults": {"mode": "auto"},
            "commands": {
                "daily": {"instances": True},
                "blocks": {"tokenLimit": "500000"},
            },
        },
        "codex": {"defaults": {"speed": "auto"}},
        "pi": {
            "stores": [
                {
                    "name": "omp",
                    "path": "~/.omp/agent/sessions",
                }
            ]
        },
        "gemini": {"defaults": {"offline": True}},
    }


def format_float(value):
    if not math.isfinite(value):
        raise ValueError(f"Invalid float {value!r}")
    if value == 0.0:
        return "-0.0" if math.copysign(1.0, value) < 0 else "0.0"
    text = repr(value)
    if "e" in text or "E" in text:
        mantissa, exponent_text = text.lower().split("e")
        exponent = int(exponent_text)
        if -5 <= exponent <= 15:
            text = format(Decimal(text), "f")
        else:
            mantissa = mantissa.rstrip("0").rstrip(".") or "0"
            return f"{mantissa}e{exponent}"
    if "." not in text:
        text += ".0"
    return text


def is_scalar(value):
    return value is None or isinstance(value, (bool, int, float, str))


def serialize(value, depth=0, prefix_width=0, suffix_width=0):
    if value is None:
        return "null"
    if value is True:
        return "true"
    if value is False:
        return "false"
    if isinstance(value, int):
        return str(value)
    if isinstance(value, float):
        return format_float(value)
    if isinstance(value, str):
        return json.dumps(value, ensure_ascii=False)
    if isinstance(value, list):
        if not value:
            return "[]"
        if all(is_scalar(item) for item in value):
            inline = "[" + ", ".join(serialize(item) for item in value) + "]"
            if prefix_width + len(inline) + suffix_width <= PRINT_WIDTH:
                return inline
        indent = "\t" * (depth + 1)
        items = [
            indent + serialize(item, depth + 1, (depth + 1) * TAB_WIDTH, 1)
            for item in value
        ]
        return "[\n" + ",\n".join(items) + "\n" + "\t" * depth + "]"
    if isinstance(value, dict):
        if not value:
            return "{}"
        indent = "\t" * (depth + 1)
        keys = sorted(value)
        items = []
        for index, key in enumerate(keys):
            encoded_key = json.dumps(key, ensure_ascii=False)
            prefix = indent + encoded_key + ": "
            suffix = 1 if index + 1 < len(keys) else 0
            items.append(
                prefix
                + serialize(
                    value[key],
                    depth + 1,
                    (depth + 1) * TAB_WIDTH + len(encoded_key) + 2,
                    suffix,
                )
            )
        return "{\n" + ",\n".join(items) + "\n" + "\t" * depth + "}"
    raise TypeError(f"cannot serialize {type(value).__name__}")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check",
        action="store_true",
        help="verify the output file matches the generated schema",
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=OUTPUT,
        help="schema file to write or check",
    )
    args = parser.parse_args(argv)
    generated = generate_config_schema_json().encode("utf-8")
    if args.check:
        if not args.output.is_file() or args.output.read_bytes() != generated:
            print(
                f"{args.output} is out of date; run {Path(__file__).name}",
                file=sys.stderr,
            )
            return 1
        return 0
    args.output.write_bytes(generated)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
