#!/usr/bin/env python3
"""Compare ErrorCode and the eight UiError fields to the protocol manifest."""

import argparse
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ERRORS = "crates/kiana-session-core/src/work_protocol/errors.rs"
ERROR_CODE_BLOCK = re.compile(
    r'\bwire_enum!\s*\(\s*(?:"(?:[^"\\]|\\.)*"\s*,\s*)?ErrorCode\s*\{([^}]*)\}\s*\)'
)
FIELD_TYPES = {
    "state": ("UiState", {"$ref": "#/$defs/UiState"}),
    "reason": ("String", {"type": "string"}),
    "message_key": ("String", {"type": "string"}),
    "message_args": ("Vec<MessageArg>", {"type": "array", "items": {"$ref": "#/$defs/MessageArg"}}),
    "doc_url": ("Option<String>", {"type": "string"}),
    "trace_id": ("String", {"type": "string"}),
    "retry_after_ms": ("Option<u64>", {"type": "integer", "minimum": 0}),
    "suggested_action": ("Option<SuggestedAction>", {"$ref": "#/$defs/SuggestedAction"}),
}


def check(root):
    source = (root / ERRORS).read_text(encoding="utf-8")
    source = re.sub(r"/\*.*?\*/|//[^\n]*", "", source, flags=re.S)
    manifest = json.loads((root / "protocol/manifest.json").read_text(encoding="utf-8"))
    errors = []
    block = ERROR_CODE_BLOCK.search(source)
    codes = re.findall(r'\w+\s*=>\s*"(E_[A-Z0-9_]+)"', block[1]) if block else []
    if not codes or len(codes) != len(set(codes)):
        errors.append("ErrorCode must map unique Rust wire codes")
    for label, values in (
        ("error_codes", manifest["error_codes"]),
        ("enums.ErrorCode", manifest["enums"]["ErrorCode"]),
        ("types.ErrorCode.enum", manifest["types"]["ErrorCode"]["enum"]),
        ("message_keys.ErrorCode", manifest["message_keys"]["ErrorCode"]),
    ):
        if len(values) != len(codes) or set(values) != set(codes):
            errors.append(f"{label} differs from Rust ErrorCode")
    if any(not value.strip() for value in manifest["message_keys"]["ErrorCode"].values()):
        errors.append("ErrorCode message keys must be nonempty")

    block = re.search(r"pub\s+struct\s+UiError\s*\{([^}]*)\}", source)
    fields = dict(re.findall(r"pub\s+(\w+)\s*:\s*([^,\n]+),", block[1])) if block else {}
    if fields != {key: rust for key, (rust, _) in FIELD_TYPES.items()}:
        errors.append("Rust UiError field names or types differ from the eight-field contract")
    ui_error = manifest["types"]["UiError"]
    properties = ui_error["properties"]
    required = {key for key, (rust, _) in FIELD_TYPES.items() if not rust.startswith("Option<")}
    if (ui_error["type"] != "object" or properties.keys() != FIELD_TYPES.keys()
            or set(ui_error["required"]) != required):
        errors.append("manifest UiError field names or required fields differ from the contract")
    for key, (rust, schema) in FIELD_TYPES.items():
        prop = properties.get(key, {})
        if rust.startswith("Option<"):
            variants = prop.get("anyOf", [])
            if {"type": "null"} not in variants or len(variants) != 2:
                errors.append(f"manifest UiError.{key} must be nullable")
                continue
            prop = next(item for item in variants if item != {"type": "null"})
        if any(prop.get(name) != value for name, value in schema.items()):
            errors.append(f"manifest UiError.{key} has an unexpected type")
    return errors


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    try:
        errors = check(parser.parse_args(argv).root)
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as error:
        errors = [str(error)]
    print("\n".join(errors) if errors else "OK: ErrorCode and UiError agree with the manifest")
    return int(bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())
