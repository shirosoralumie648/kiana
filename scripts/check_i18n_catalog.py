#!/usr/bin/env python3
"""Check paired TUI messages and optional desktop en.json / zh-CN.json catalogs."""

import argparse
import json
import re
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TUI = "crates/kiana-interactive/src/workbench/operations/i18n.rs"
DESKTOP = "desktop/ui/src/i18n"
STRING = r'"(?:[^"\\]|\\.)*"'
ROW = re.compile(
    rf'\s*(\w+)\s*=>\s*\(\s*({STRING})\s*,\s*({STRING})\s*,\s*({STRING})\s*,?\s*\)\s*,'
)
PLACEHOLDER = re.compile(r"\{\{|\}\}|\{(\d+|[A-Za-z_]\w*|)\}")


def tui_catalog(source):
    block = re.search(r"^messages!\s*\{(.*?)^\}", source, re.M | re.S)
    if not block:
        raise ValueError("missing messages! catalog")
    body = block[1]
    en, zh, variants = {}, {}, set()
    offset = 0
    while body[offset:].strip():
        comment = re.match(r"\s*//[^\n]*", body[offset:])
        if comment:
            offset += comment.end()
            continue
        row = ROW.match(body, offset)
        if not row:
            raise ValueError("unsupported messages! entry")
        variant, *strings = row.groups()
        key, english, chinese = map(json.loads, strings)
        if not key.strip() or key in en or variant in variants:
            raise ValueError(f"empty or duplicate TUI key: {key}")
        variants.add(variant)
        en[key], zh[key] = english, chinese
        offset = row.end()
    if not en:
        raise ValueError("empty TUI catalog")
    return en, zh


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate desktop key: {key}")
        result[key] = value
    return result


def flatten(catalog, prefix=()):
    if not isinstance(catalog, dict) or not catalog:
        raise ValueError("expected a nonempty desktop catalog object")
    result = {}
    for key, value in catalog.items():
        path = (*prefix, key)
        if not key.strip():
            raise ValueError("empty desktop key")
        if isinstance(value, dict):
            result.update(flatten(value, path))
        else:
            result[path] = value
    return result


def placeholders(message):
    return Counter(match[1] for match in PLACEHOLDER.finditer(message) if match[1] is not None)


def compare(en, zh, catalog):
    errors = []
    for key in sorted(en.keys() ^ zh.keys()):
        missing = "zh-CN" if key in en else "en"
        errors.append(f"{catalog}: {key} missing from {missing}")
    for locale, messages in (("en", en), ("zh-CN", zh)):
        for key, value in sorted(messages.items()):
            if not isinstance(value, str) or not value.strip():
                errors.append(f"{catalog}: {locale} {key} must have nonempty text")
    for key in sorted(en.keys() & zh.keys()):
        if isinstance(en[key], str) and isinstance(zh[key], str):
            # This status renders a localized literal in braces. The TUI
            # renderer substitutes only {} and calls this key with zero args.
            english, chinese = en[key], zh[key]
            if catalog == "TUI" and key == "budget.cancelled":
                english = english.replace("{BudgetExhausted}", "")
                chinese = chinese.replace("{预算耗尽}", "")
            if placeholders(english) != placeholders(chinese):
                errors.append(f"{catalog}: placeholder mismatch for {key}")
    return errors


def check(root):
    errors = compare(*tui_catalog((root / TUI).read_text(encoding="utf-8")), "TUI")
    desktop = root / DESKTOP
    if desktop.exists():
        catalogs = [
            flatten(json.loads((desktop / f"{locale}.json").read_text(encoding="utf-8"),
                               object_pairs_hook=unique_object))
            for locale in ("en", "zh-CN")
        ]
        errors.extend(compare(*catalogs, "desktop"))
    return errors


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    try:
        errors = check(parser.parse_args(argv).root)
    except (OSError, ValueError) as error:
        errors = [str(error)]
    print("\n".join(errors) if errors else "OK: i18n catalogs agree")
    return int(bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())
