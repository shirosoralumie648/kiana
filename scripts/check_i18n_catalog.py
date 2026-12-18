#!/usr/bin/env python3
"""Check the built-in English and Chinese locale packs used by the Rust CLI."""

import argparse
from collections import Counter
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
LOCALES = "crates/kiana-interactive/assets/locales"
PLACEHOLDER = re.compile(r"\{\{([^{}]+)\}\}")


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate locale key: {key}")
        result[key] = value
    return result


def load_catalog(root, locale):
    path = root / LOCALES / f"{locale}.json"
    pack = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique_object)
    if not isinstance(pack, dict) or pack.get("locale") != locale:
        raise ValueError(f"{path}: expected locale {locale}")
    if pack.get("strict") is not (locale == "zh"):
        raise ValueError(f"{path}: incorrect strict parity flag")
    values = pack.get("strings")
    if not isinstance(values, dict) or not values:
        raise ValueError(f"{path}: expected a nonempty strings object")
    errors = []
    for key, value in values.items():
        lines = value if isinstance(value, list) else [value]
        if not key.strip() or not lines or not all(isinstance(line, str) and line.strip() for line in lines):
            errors.append(f"{locale}: {key!r} must have a nonempty key and nonempty text")
    return values, errors


def check(root):
    en, errors = load_catalog(root, "en")
    zh, zh_errors = load_catalog(root, "zh")
    errors.extend(zh_errors)
    for key in sorted(en.keys() ^ zh.keys()):
        missing = "zh" if key in en else "en"
        errors.append(f"{key} missing from {missing}")
    for key in sorted(en.keys() & zh.keys()):
        left, right = en[key], zh[key]
        if type(left) is not type(right):
            errors.append(f"{key}: text and list types differ")
            continue
        if isinstance(left, str):
            left, right = [left], [right]
        if isinstance(left, list):
            for number, (a, b) in enumerate(zip(left, right), 1):
                if isinstance(a, str) and isinstance(b, str):
                    if Counter(PLACEHOLDER.findall(a)) != Counter(PLACEHOLDER.findall(b)):
                        errors.append(f"{key} line {number}: placeholder mismatch")
            if len(left) != len(right):
                errors.append(f"{key}: line counts differ")
    return errors


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    try:
        errors = check(parser.parse_args(argv).root)
    except (OSError, ValueError) as error:
        errors = [str(error)]
    print("\n".join(errors) if errors else "OK: built-in Rust CLI locale packs agree")
    return int(bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())
