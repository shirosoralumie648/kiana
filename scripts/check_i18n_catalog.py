#!/usr/bin/env python3
"""Check paired TUI messages, desktop catalogs, and desktop source reachability."""

import argparse
import json
import re
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TUI = "crates/kiana-interactive/src/workbench/operations/i18n.rs"
DESKTOP_SRC = "desktop/ui/src"
DESKTOP = f"{DESKTOP_SRC}/i18n"
STRING = r'"(?:[^"\\]|\\.)*"'
ROW = re.compile(
    rf'\s*(\w+)\s*=>\s*\(\s*({STRING})\s*,\s*({STRING})\s*,\s*({STRING})\s*,?\s*\)\s*,'
)
PLACEHOLDER = re.compile(r"\{\{|\}\}|\{(\d+|[A-Za-z_]\w*|)\}")
TS_TEXT = re.compile(
    r"(?P<comment>//[^\n]*|/\*[\s\S]*?\*/)"
    r'''|"(?:\\[\s\S]|[^"\\\n])*"|'(?:\\[\s\S]|[^'\\\n])*'|`(?:\\[\s\S]|[^`\\])*`'''
)
TS_EXTENSIONS = (".ts", ".tsx")
TS_TEST_SUFFIXES = tuple(f".{kind}{ext}" for kind in ("test", "spec") for ext in TS_EXTENSIONS)
TS_IDENTIFIER = r"[\w$]+"
TS_NAMED_BINDINGS = r"\{[^}]*\}"
TS_NAMESPACE_BINDING = rf"\*\s+as\s+{TS_IDENTIFIER}"
TS_BINDINGS = (
    rf"(?:(?:{TS_IDENTIFIER}\s*,\s*)?(?:{TS_NAMED_BINDINGS}|{TS_NAMESPACE_BINDING})"
    rf"|{TS_IDENTIFIER})"
)
TS_MODULE = re.compile(
    r"(?<![\w$.])(?:"
    rf"import\s*(?:(?:type\s+)?{TS_BINDINGS}\s+from\s*|(?P<dynamic>\()\s*)?"
    rf"|export\s+(?:type\s+)?(?:{TS_NAMED_BINDINGS}|\*(?:\s+as\s+{TS_IDENTIFIER})?)\s+from\s*"
    r")(?P<literal>\0)"
)
TRANSLATION_CALL = re.compile(
    r"(?P<name>\.t|(?<![\w$.])t)\s*(?:\(\s*\)\s*)?\(\s*(?P<literal>\0)"
)
TRANSLATOR_BINDING = re.compile(
    r"\b(?:const|let|var|function)\s+t\b|(?<![\w$.])t\s*:\s*Translator\b"
    r"|\b(?:import|const|let|var)\s*\{[^}]*\bt\b[^}]*\}"
)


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


def typescript_code(source):
    """Mask comments and literal contents, keeping offsets and literal markers."""
    literals = {}

    def mask(match):
        blank = re.sub(r"[^\n]", " ", match[0])
        if match["comment"]:
            return blank
        literals[match.start()] = match[0]
        return "\0" + blank[1:]

    return TS_TEXT.sub(mask, source), literals


def local_module(path, specifier, modules):
    if not specifier.startswith(("./", "../")):
        return None
    target = (path.parent / specifier.split("?", 1)[0]).resolve()
    if target.suffix in TS_EXTENSIONS:
        return target if target in modules else None
    if target.suffix in (".js", ".jsx"):
        target = target.with_suffix("")
    candidates = (
        *(Path(f"{target}{ext}") for ext in TS_EXTENSIONS),
        *(target / f"index{ext}" for ext in TS_EXTENSIONS),
    )
    return next((candidate for candidate in candidates if candidate in modules), None)


def typescript_files(directory):
    return {
        path for path in directory.rglob("*")
        if path.suffix in TS_EXTENSIONS and path.is_file()
    }


def check_tsx_translations(path, source, code, literals, keys):
    errors = []
    bound = TRANSLATOR_BINDING.search(code) is not None
    for call in TRANSLATION_CALL.finditer(code):
        literal = literals[call.start("literal")]
        line = source.count("\n", 0, call.start()) + 1
        if call["name"] == "t" and not bound:
            errors.append(f"{path}:{line}: i18n call uses an unbound t")
        elif "${" not in literal and literal[1:-1] not in keys:
            errors.append(f"{path}:{line}: i18n key {literal[1:-1]!r} is missing from the desktop catalogs")
    return errors


def check_desktop_sources(root, catalogs):
    source_dir = root / DESKTOP_SRC
    source_files = typescript_files(source_dir)
    if not source_files:
        return []
    test_dir = source_dir.parent / "tests"
    modules = source_files | typescript_files(test_dir)
    entry = source_dir / "main.tsx"
    # Vitest also loads tests/setup.ts through the desktop Vite configuration.
    test_setup = test_dir / "setup.ts"
    pending = [path for path in modules if path.name.endswith(TS_TEST_SUFFIXES)]
    pending.extend(path for path in (entry, test_setup) if path in modules)
    reached = set()
    errors = []
    keys = None
    if catalogs is not None:
        en, zh = catalogs
        keys = {".".join(key) for key in en.keys() & zh.keys()}

    while pending:
        path = pending.pop()
        if path in reached:
            continue
        reached.add(path)
        source = path.read_text(encoding="utf-8")
        code, literals = typescript_code(source)
        for reference in TS_MODULE.finditer(code):
            literal_start = reference.start("literal")
            literal = literals[literal_start]
            if "${" in literal:
                continue
            after_literal = code[literal_start + len(literal):].lstrip()
            if reference["dynamic"] and not after_literal.startswith((")", ",")):
                continue
            target = local_module(path, literal[1:-1], modules)
            if target is not None:
                pending.append(target)

        if (keys is not None and path in source_files and path.suffix == ".tsx"
                and not path.name.endswith(TS_TEST_SUFFIXES)):
            errors.extend(check_tsx_translations(path.relative_to(root).as_posix(), source, code, literals, keys))

    for path in source_files - reached:
        errors.append(f"{path.relative_to(root).as_posix()}: orphan desktop source file "
                      "(unreachable from main.tsx or desktop tests)")
    return sorted(errors)


def check(root):
    root = root.resolve()
    errors = compare(*tui_catalog((root / TUI).read_text(encoding="utf-8")), "TUI")
    desktop = root / DESKTOP
    catalogs = None
    if desktop.exists():
        catalogs = [
            flatten(json.loads((desktop / f"{locale}.json").read_text(encoding="utf-8"),
                               object_pairs_hook=unique_object))
            for locale in ("en", "zh-CN")
        ]
        errors.extend(compare(*catalogs, "desktop"))
    errors.extend(check_desktop_sources(root, catalogs))
    return errors


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    try:
        errors = check(parser.parse_args(argv).root)
    except (OSError, ValueError) as error:
        errors = [str(error)]
    print("\n".join(errors) if errors else "OK: i18n catalogs agree and desktop sources are reachable")
    return int(bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())
