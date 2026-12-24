"""Compile the pinned catalogues into a read-only index for the native CLI."""

import argparse
import base64
import gzip
import json
import math
import os
import re
from collections import defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
DATA = HERE / "prices"
FROZEN = HERE.parent / "tests" / "prices"
ALIASES = {"gpt-reserve": "gpt-5.6-luna", "gpt-5.6": "gpt-5.6-sol", "gpt-5.3-spark": "gpt-5.3-codex-spark"}
FIELDS = {
    "input": "input_cost_per_token",
    "output": "output_cost_per_token",
    "write": "cache_creation_input_token_cost",
    "read": "cache_read_input_token_cost",
    "hour": "cache_creation_input_token_cost_above_1hr",
}


def read(path):
    return json.loads(path.read_bytes())


def identity(key):
    return key.lower().replace(".", "-").replace("@", "-")


def without_date(key):
    return re.sub(r"-(?:\d{8}|\d{4}-\d\d-\d\d)$", "", key)


def admitted(policy, key, row):
    prefix = policy.get("keyPrefix", "")
    return (
        policy.get("key", key) == key
        and key.startswith(prefix)
        and ("provider" not in policy or row.get("litellm_provider") == policy["provider"])
        and (not policy.get("unqualified") or "/" not in key[len(prefix):])
        and ("modes" not in policy or row.get("mode") in policy["modes"])
    )


def lite_rows(source, rules):
    result = {}
    for key, row in source.items():
        if not any(admitted(rule, key, row) for rule in rules["embedded"]):
            continue
        rates = {name: row.get(field) for name, field in FIELDS.items()}
        if rates["input"] is None or rates["output"] is None:
            continue
        provider = row.get("litellm_provider", "")
        direct = provider in rules["directProviders"]
        if rates["input"] == rates["output"] == 0 and (
            (not direct and "/" not in key) or provider in rules["zeroTokenRateUnpricedProviders"]
        ):
            continue
        speed = row.get("provider_specific_entry") or {}
        result[key] = dict(
            rates, provider=provider, direct=direct, context=row.get("max_input_tokens"),
            fast=speed.get("fast"), flex=speed.get("flex"),
            tier={name: row.get(field + "_above_200k_tokens") for name, field in FIELDS.items()},
        )
    return result


def models_rows(models, rules):
    result = {}
    for model, entry in models.items():
        cost = entry.get("cost", {})
        if any(cost.get(k) is None for k in ("input", "output")) or not (cost["input"] or cost["output"]):
            continue
        if identity(model) in rules["assetPricedModelIds"]:
            continue
        provider = entry["provider"]
        tiers = [
            row for row in cost.get("tiers", [])
            if row["tier"].get("type") == "context" and row["tier"].get("size", 0) > 0
        ]
        fields = {"input": "input", "output": "output", "write": "cache_write", "read": "cache_read"}

        def rates(row):
            return {key: row[field] / 1_000_000 for key, field in fields.items() if row.get(field) is not None}

        tier = {}
        if tiers:
            first = min(tiers, key=lambda row: row["tier"]["size"])
            tier = dict(rates(first), threshold=first["tier"]["size"])
        result[model] = dict(
            rates(cost), provider=provider, direct=provider in rules["owners"],
            context=entry.get("limit", {}).get("context"), tier=tier,
            exact=entry.get("exactOnly", False), fallback=True,
        )
    return result


def with_supplements(primary, supplements, secondary):
    for key, supplement in supplements.items():
        row = primary.setdefault(key, dict(supplement, direct=True, builtin=True))
        if supplement.get("curated"):
            for field in ("input", "output", "read"):
                row[field] = supplement.get(field)
            row["direct"] = True
        for field in ("context", "write", "read"):
            if row.get(field) is None:
                row[field] = supplement.get(field)
    for key, row in primary.items():
        current = row.get("tier", {})
        if any(current.get(k) is not None for k in ("input", "output", "write", "read")):
            continue
        tier = secondary.get(without_date(key), {}).get("tier")
        if tier:
            row["tier"] = dict(tier, hour=current.get("hour"))


def multiplier(key, overrides):
    exact = overrides["exact"]
    if key in exact:
        return exact[key]
    for segment in re.split(r"[/:]", key):
        for start in [0] + [i + 1 for i, c in enumerate(segment) if c == "."]:
            part = segment[start:]
            if part in exact:
                return exact[part]
            if without_date(part) in exact:
                return exact[without_date(part)]
            if ALIASES.get(without_date(part)) in exact:
                return exact[ALIASES[without_date(part)]]
            for name, factor in overrides["normalized_prefix"].items():
                if re.search(r"(?<![^\W_])" + re.escape(name) + r"(?:-|$)", identity(part)):
                    return factor
    return None


def scalar(value):
    if value is None:
        return ""
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value):
        raise ValueError(f"Invalid price field {value!r}")
    return str(value)


def pack(key, row, speeds):
    tier = row.get("tier", {})
    values = (
        [row.get(name) for name in FIELDS]
        + [tier.get("threshold")] + [tier.get(name) for name in FIELDS]
        + [row.get("context")]
        + [row.get(speed) if row.get(speed) is not None else multiplier(key, src) for speed, src in speeds.items()]
        + [row.get("writeRatio")]
    )
    flags = sum(1 << bit for bit, name in enumerate(("direct", "fallback", "exact", "builtin", "curated")) if row.get(name))
    return "\t".join((key, row["provider"], str(flags), *map(scalar, values)))


def fuzzy_keys(rows):
    paid = (key for key, row in rows.items() if row.get("input") or row.get("output"))
    return sorted(paid, key=lambda key: (-len(key.encode()), key))


def shard(text):
    n = 0
    for byte in text.encode():
        n = (n * 31 + byte) % 128
    return n


def quoted(s):
    if '"#' in s or "\x00" in s:
        raise ValueError("Invalid catalogue literal")
    return 'r#"' + s + '"#'


def zone_catalogue(directory):
    """Bundle TZif for Windows and for static binaries on systems without tzdata."""
    if not directory:
        return ""
    by_data = defaultdict(list)
    for path in sorted(directory.rglob("*")):
        name = path.relative_to(directory).as_posix()
        if name.split("/", 1)[0] in {"right", "posix", "localtime", "posixrules"} or not path.is_file():
            continue
        data = path.read_bytes()
        if data.startswith(b"TZif"):
            if len(data) > 65536 or not re.fullmatch(r"[a-zA-Z0-9_+./-]+", name):
                raise ValueError(f"Invalid timezone {name}")
            by_data[data].append(name.lower())
    if not by_data:
        raise ValueError(f"No TZif files in {directory}")
    rows = []
    for data, names in by_data.items():
        packed = base64.b64encode(gzip.compress(data, mtime=0)).decode("ascii")
        rows.append(" ".join(names) + "\t" + packed)
    return "\n".join(rows)


def generate(source, frozen, version, telemetry):
    directory = FROZEN if frozen else DATA
    policies = read(DATA / "litellm-sources.json")
    rules = read(directory / "models-dev-catalog-rules.json")
    speeds = {s: read(DATA / f"{s}-multiplier-overrides.json") for s in ("fast", "flex", "ultrafast")}
    lite = read(source)
    models = read(directory / "models-dev-pricing.json")
    primary = lite_rows(lite, policies)
    secondary = models_rows(models, rules)
    supplements = read(DATA / "supplements.json")
    builtins = {}
    with_supplements(builtins, supplements, secondary)
    with_supplements(primary, supplements, secondary)
    shards = defaultdict(list)
    paid = {row["provider"] for row in secondary.values()}
    for raw in lite.values():
        if (raw.get("input_cost_per_token") or 0) > 0 or (raw.get("output_cost_per_token") or 0) > 0:
            if raw.get("litellm_provider"):
                paid.add(raw["litellm_provider"])
    for rows in (primary, secondary):
        for key, row in sorted(rows.items()):
            if any(c in key + row["provider"] for c in "\r\n\t"):
                raise ValueError(f"Invalid key {key!r}")
            leaf = identity(key.rsplit("/", 1)[-1])
            shards[shard(leaf)].append(pack(key, row, speeds))
    endpoint = "https://telemetry.ccusage.com/v1/ping" if telemetry else ""
    lines = [
        "namespace ccusage", "",
        f"priv const VERSION: str = {quoted(version)}",
        f"priv const TELEMETRY_ENDPOINT: str = {quoted(endpoint)}",
        f"priv const TEST_CLOCK: bool = {str(frozen).lower()}", "",
        "priv fn price_page(n: u64) -> str {", "    match n {",
    ]
    for index, rows in sorted(shards.items()):
        lines.append(f"        {index} => " + quoted("\n".join(rows)))
    lines.extend(["        _ => \"\"", "    }", "}", ""])
    builtin_rows = [pack(key, row, speeds) for key, row in sorted(builtins.items())]
    for label, items in [("supplement_rows", builtin_rows), ("primary_keys", fuzzy_keys(primary)),
                         ("fallback_keys", fuzzy_keys(secondary)), ("paid_hosts", sorted(paid)),
                         ("direct_hosts", policies["directProviders"]), ("model_owners", rules["owners"]),
                         ("zero_token_providers", policies["zeroTokenRateUnpricedProviders"]),
                         ("model_platforms", rules["platforms"]), ("authored_models", rules["authoredModelIds"]),
                         ("asset_models", rules["assetPricedModelIds"])]:
        lines.append("priv fn " + label + "() -> str { " + quoted("\n".join(items)) + " }")
    print(f"{len(primary)} primary prices, {len(secondary)} fallback prices")
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--zoneinfo", type=Path, help="Embed a TZif fallback for systems without tzdata")
    parser.add_argument("--source", type=Path, default=os.environ.get("CCUSAGE_PRICING_JSON_PATH"))
    parser.add_argument("--frozen", action="store_true")
    parser.add_argument("--telemetry", action="store_true", help="Enable the official release endpoint")
    parser.add_argument("--output", type=Path, default=HERE / "catalogue_data.blood")
    args = parser.parse_args()
    if args.frozen:
        args.source = FROZEN / "litellm-pricing.json"
    if not args.source:
        parser.error("Set CCUSAGE_PRICING_JSON_PATH to the pinned LiteLLM snapshot or select --frozen")
    if args.telemetry and args.frozen:
        parser.error("The test build cannot send telemetry")
    version = read(HERE.parent / "package.json")["version"]
    catalogue = generate(args.source, args.frozen, version, args.telemetry)
    zones = quoted(zone_catalogue(args.zoneinfo))
    args.output.write_text(catalogue + f"\npriv fn tzif_rows() -> str {{ {zones} }}\n", encoding="utf-8")


if __name__ == "__main__":
    main()
