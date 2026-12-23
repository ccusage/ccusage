#!/usr/bin/env python3
"""Generate or check the Worker ping schema from the Blood telemetry contract."""

import argparse
import ast
import json
import re
import string
import sys
from collections import namedtuple
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CONTRACT_PATH = ROOT / "blood" / "telemetry.blood"
SCHEMA_PATH = ROOT / "telemetry" / "src" / "v1" / "ping-schema.gen.ts"

PRINT_WIDTH = 100
WORD_CHARS = set(string.ascii_letters + string.digits + "_")
PING_DESCRIPTION = (
    "The one document the CLI sends, at most once per UTC day.\n\n"
    "The collector strips unknown keys rather than rejecting them, so a field can be added "
    "here before the Worker is redeployed; removing or tightening one breaks older CLIs that "
    "are still sending it."
)
FIELD_DESCRIPTIONS = {
    "anonymousId": "Random 128-bit value as lowercase hex, generated once per install.",
    "command": "The command as typed, without arguments or option values.",
}
HEADER = (
    "// Generated from `blood/telemetry.blood` by `just telemetry::generate-schema`.\n"
    "// Do not edit; change the Blood telemetry contract instead.\n"
)
Contract = namedtuple("Contract", "fields event kinds short_pattern anonymous_pattern")


class ContractError(ValueError):
    """The Blood telemetry contract is missing or internally inconsistent."""


def quoted_end(source, start):
    quote = source[start]
    index = start + 1
    while index < len(source):
        if source[index] == "\\":
            index += 2
        elif source[index] == quote:
            return index + 1
        else:
            index += 1
    raise ContractError("unterminated literal in blood/telemetry.blood")


def function_body(source, name):
    match = re.search(r"\bfn\s+" + re.escape(name) + r"\s*\(", source)
    if match is None:
        raise ContractError(f"blood/telemetry.blood does not define `{name}`")
    start = source.find("{", match.end())
    if start == -1:
        raise ContractError(f"blood/telemetry.blood has no body for `{name}`")
    depth = 0
    index = start
    while index < len(source):
        char = source[index]
        if char in "\"'":
            index = quoted_end(source, index)
        elif char == "/" and source.startswith("//", index):
            newline = source.find("\n", index + 2)
            index = len(source) if newline == -1 else newline + 1
        else:
            if char == "{":
                depth += 1
            elif char == "}":
                depth -= 1
                if depth == 0:
                    return source[start + 1 : index]
            index += 1
    raise ContractError(f"unterminated body for `{name}` in blood/telemetry.blood")


CHAR_LITERAL = r"'(?:\\.|[^'\\])*'"


def parse_char(literal):
    try:
        value = ast.literal_eval(literal)
    except (SyntaxError, ValueError) as error:
        raise ContractError(f"invalid Blood character literal: {literal}") from error
    if not isinstance(value, str) or len(value) != 1:
        raise ContractError(f"expected one character, got {literal}")
    return value


def char_tokens(expression):
    found = []
    range_pattern = (
        r'byte\s*>=\s*(' + CHAR_LITERAL + r')\s*&&\s*byte\s*<=\s*(' + CHAR_LITERAL + r')'
    )
    for match in re.finditer(range_pattern, expression):
        low, high = parse_char(match.group(1)), parse_char(match.group(2))
        if ord(low) > ord(high):
            raise ContractError(f"descending character range: {match.group(0)}")
        found.append((match.start(), match.end(), (low, high)))
    equality_pattern = r'byte\s*==\s*(' + CHAR_LITERAL + r')'
    for match in re.finditer(equality_pattern, expression):
        value = parse_char(match.group(1))
        found.append((match.start(), match.end(), (value, value)))
    found.sort()
    tokens = []
    residue = []
    end = 0
    for start, stop, token in found:
        if start < end:
            raise ContractError("overlapping byte comparisons in blood/telemetry.blood")
        residue.extend((expression[end:start], " "))
        tokens.append(token)
        end = stop
    residue.append(expression[end:])
    return tokens, "".join(residue)


def token_chars(token):
    return {chr(code) for code in range(ord(token[0]), ord(token[1]) + 1)}


def escape_class_char(character, last):
    if character in "\\]^":
        return "\\" + character
    if character in "\n\r\t":
        return {"\n": "\\n", "\r": "\\r", "\t": "\\t"}[character]
    if character == "-" and not last:
        return "\\-"
    return character


def render_char_class(tokens):
    if not tokens:
        raise ContractError("Blood validator does not define any characters")
    sets = [token_chars(token) for token in tokens]
    characters = set().union(*sets)
    word = WORD_CHARS <= characters and all(
        not (chars & WORD_CHARS) or chars <= WORD_CHARS for chars in sets
    )
    emitted = [
        (token, chars)
        for token, chars in zip(tokens, sets)
        if not (word and chars <= WORD_CHARS)
    ]
    pieces = ["\\w"] if word else []
    for index, (token, _chars) in enumerate(emitted):
        last = index == len(emitted) - 1
        if token[0] == token[1]:
            pieces.append(escape_class_char(token[0], last))
        else:
            pieces.append(
                escape_class_char(token[0], False)
                + "-"
                + escape_class_char(token[1], last)
            )
    return "".join(pieces)


def short_pattern(source):
    body = function_body(source, "telemetry_valid_short")
    bounds = re.search(r"if\s+n\s*<\s*(\d+)\s*\|\|\s*n\s*>\s*(\d+)\s*\{", body)
    if bounds is None or "telemetry_is_short_char(" not in body:
        raise ContractError("telemetry_valid_short must bound and check the short fields")
    tokens, residue = char_tokens(function_body(source, "telemetry_is_short_char"))
    if re.sub(r"[()|&\s]", "", residue.replace("return", "")):
        raise ContractError("telemetry_is_short_char contains unsupported conditions")
    minimum, maximum = int(bounds.group(1)), int(bounds.group(2))
    if minimum > maximum:
        raise ContractError("telemetry_valid_short has an inverted length range")
    quantifier = f"{{{minimum}}}" if minimum == maximum else f"{{{minimum},{maximum}}}"
    return "^[" + render_char_class(tokens) + "]" + quantifier + "$"


def anonymous_pattern(source):
    body = function_body(source, "telemetry_valid_anonymous_id")
    length = re.search(
        r"if\s+value\.len\(\)\s*!=\s*(\d+)\s*\{\s*return\s+false\s*\}", body
    )
    if length is None:
        raise ContractError("telemetry_valid_anonymous_id must require an exact length")
    tokens, residue = char_tokens(body[: length.start()] + " " + body[length.end() :])
    residue = re.sub(r"\blet\s+bytes\s*:\s*\[\s*u8\s*\]\s*=\s*value\b", " ", residue)
    residue = re.sub(r"\bfor\s+byte\s+in\s+bytes\b", " ", residue)
    residue = re.sub(r"\b(?:if|return|false|true)\b", " ", residue)
    if re.sub(r"[{}()!|&;\s]", "", residue):
        raise ContractError("telemetry_valid_anonymous_id contains unsupported conditions")
    return "^[" + render_char_class(tokens) + "]{" + length.group(1) + "}$"


def parse_contract(source):
    payload = function_body(source, "telemetry_payload")
    calls = re.findall(r'writer\.(field_[A-Za-z0-9_]+)\(\s*"([^"]+)"', payload)
    if not calls:
        raise ContractError("telemetry_payload does not write any fields")
    for method, field in calls:
        if method != "field_str":
            raise ContractError(f"unsupported payload writer `{method}` for `{field}`")
    fields = tuple(field for _method, field in calls)
    if len(fields) != len(set(fields)):
        raise ContractError("telemetry_payload writes the same field more than once")
    literals = re.findall(
        r'writer\.field_str\(\s*"([^"]+)"\s*,\s*"((?:\\.|[^"\\])*)"\s*\)',
        payload,
    )
    if len(literals) != 1:
        raise ContractError("telemetry_payload must write exactly one event literal")
    event_field, raw_event = literals[0]
    event = json.loads('"' + raw_event + '"')
    if event_field not in fields:
        raise ContractError("the event literal is not a written payload field")

    validator = function_body(source, "telemetry_validate_payload")
    keys = list(re.finditer(r'field\.key_eq\(\s*"([^"]+)"\s*\)', validator))
    validated = [match.group(1) for match in keys]
    if len(validated) != len(set(validated)):
        raise ContractError("telemetry_validate_payload handles a field more than once")
    if set(validated) != set(fields):
        missing = sorted(set(fields) - set(validated))
        extra = sorted(set(validated) - set(fields))
        raise ContractError(
            "telemetry_payload and telemetry_validate_payload disagree"
            + (f"; not validated: {missing}" if missing else "")
            + (f"; unknown validated fields: {extra}" if extra else "")
        )

    kinds = {}
    seen = {}
    for index, match in enumerate(keys):
        field = match.group(1)
        stop = keys[index + 1].start() if index + 1 < len(keys) else len(validator)
        branch = validator[match.start() : stop]
        if "field.value.as_str()" not in branch or "return false" not in branch:
            raise ContractError(f"validation branch for `{field}` must require a string")
        anonymous = "telemetry_valid_anonymous_id(" in branch
        short = "telemetry_valid_short(" in branch
        literal = re.search(r'value\s*!=\s*"((?:\\.|[^"\\])*)"', branch)
        if literal is not None and field != event_field:
            raise ContractError(f"field `{field}` has an unexpected literal check")
        if field == event_field:
            if anonymous or short or literal is None:
                raise ContractError("event validation must check the payload event literal")
            required_event = json.loads('"' + literal.group(1) + '"')
            if required_event != event:
                raise ContractError(
                    f"telemetry_payload writes `{event}` but validation requires `{required_event}`"
                )
            kinds[field] = "event"
        elif anonymous and not short:
            kinds[field] = "anonymous_id"
        elif short and not anonymous:
            kinds[field] = "short"
        else:
            raise ContractError(f"validation branch for `{field}` does not select one validator")
        guard = re.search(r"\bif\s+(seen_[A-Za-z0-9_]+)\s*\{", branch)
        if guard is None:
            raise ContractError(f"validation branch for `{field}` does not guard duplicate keys")
        seen[field] = guard.group(1)
    chains = re.findall(r"seen_[A-Za-z0-9_]+(?:\s*&&\s*seen_[A-Za-z0-9_]+)+", validator)
    if not chains or set(re.findall(r"seen_[A-Za-z0-9_]+", chains[-1])) != set(seen.values()):
        raise ContractError("telemetry_validate_payload does not require all fields")

    return Contract(
        fields=fields,
        event=event,
        kinds=kinds,
        short_pattern=short_pattern(source),
        anonymous_pattern=anonymous_pattern(source),
    )


def build_schema(contract):
    properties = {}
    for field in sorted(contract.fields):
        kind = contract.kinds[field]
        entry = {}
        if field in FIELD_DESCRIPTIONS:
            entry["description"] = FIELD_DESCRIPTIONS[field]
        entry["type"] = "string"
        if kind == "event":
            entry["enum"] = [contract.event]
        elif kind == "anonymous_id":
            entry["pattern"] = contract.anonymous_pattern
        elif kind == "short":
            entry["pattern"] = contract.short_pattern
        else:
            raise ContractError(f"unknown validator kind for `{field}`")
        properties[field] = entry
    return {
        "$schema": "http://json-schema.org/draft-07/schema#",
        "title": "Ping",
        "description": PING_DESCRIPTION,
        "type": "object",
        "required": sorted(contract.fields),
        "properties": properties,
    }


def render_js_string(value):
    escapes = {"\\": "\\\\", "'": "\\'", "\n": "\\n", "\r": "\\r", "\t": "\\t"}
    rendered = ["'"]
    for character in value:
        if character in escapes:
            rendered.append(escapes[character])
        elif ord(character) < 0x20:
            rendered.append(f"\\u{ord(character):04x}")
        else:
            rendered.append(character)
    rendered.append("'")
    return "".join(rendered)


def render_inline(value):
    if isinstance(value, str):
        return render_js_string(value)
    if isinstance(value, list):
        return "[" + ", ".join(render_inline(item) for item in value) + "]"
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (int, float)):
        return str(value)
    if value is None:
        return "null"
    raise TypeError(f"cannot render value: {value!r}")


def render_object_members(value, member_indent):
    lines = []
    indent = "\t" * member_indent
    for key, member in value.items():
        prefix = indent + key + ": "
        if isinstance(member, dict):
            if not member:
                lines.append(prefix + "{},")
            else:
                lines.append(prefix + "{")
                lines.extend(render_object_members(member, member_indent + 1))
                lines.append(indent + "},")
        elif isinstance(member, list):
            inline = render_inline(member)
            if len(prefix) + len(inline) + 1 <= PRINT_WIDTH:
                lines.append(prefix + inline + ",")
            else:
                lines.append(prefix + "[")
                lines.extend(
                    "\t" * (member_indent + 1) + render_inline(item) + "," for item in member
                )
                lines.append(indent + "],")
        else:
            inline = render_inline(member)
            if len(prefix) + len(inline) + 1 <= PRINT_WIDTH:
                lines.append(prefix + inline + ",")
            else:
                lines.append(indent + key + ":")
                lines.append("\t" * (member_indent + 1) + inline + ",")
    return lines


def render_module(schema):
    lines = HEADER.rstrip("\n").split("\n")
    lines.append("export const pingJsonSchema = {")
    lines.extend(render_object_members(schema, 1))
    lines.append("} as const;")
    return "\n".join(lines) + "\n"


def generate_module(contract_path=CONTRACT_PATH):
    source = Path(contract_path).read_text(encoding="utf-8")
    return render_module(build_schema(parse_contract(source)))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check",
        action="store_true",
        help="verify telemetry/src/v1/ping-schema.gen.ts is up to date without writing",
    )
    args = parser.parse_args(argv)
    try:
        expected = generate_module().encode("utf-8")
    except (ContractError, OSError) as error:
        print(f"telemetry schema: {error}", file=sys.stderr)
        return 1
    if args.check or SCHEMA_PATH.is_file():
        try:
            current = SCHEMA_PATH.read_bytes()
        except OSError as error:
            print(f"telemetry schema: cannot read {SCHEMA_PATH}: {error}", file=sys.stderr)
            return 1
        if current == expected:
            return 0
    if args.check:
        print(
            "telemetry schema: telemetry/src/v1/ping-schema.gen.ts is out of date. "
            "Run `python3 blood/telemetry_schema.py` or `just telemetry::generate-schema`.",
            file=sys.stderr,
        )
        return 1
    SCHEMA_PATH.parent.mkdir(parents=True, exist_ok=True)
    SCHEMA_PATH.write_bytes(expected)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
