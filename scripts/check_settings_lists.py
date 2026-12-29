#!/usr/bin/env python3
"""Check, without compiling, the settings lists that used to fail only in CI.

1. Every KIANA_ name in a Rust string is registered. The Rust test
   every_kiana_env_literal_is_registered remains the authority.
2. The `kiana doctor --env` snapshot lists every registered public variable.
3. Both committed copies of the settings schema are identical.
"""

import argparse
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
REGISTRY = "crates/kiana-config/src/settings/env_registry.rs"
REGISTRY_TEST = "crates/kiana-config/tests/env_registry.rs"
SNAPSHOT = "crates/kiana-coding-agent/tests/snapshots/doctor_env.snap"
SCHEMA = "schemas/settings.schema.json"
SCHEMA_GOLDEN = "crates/kiana-coding-agent/tests/golden/config_schema.json"

TOKENS = re.compile(
    r"//[^\n]*"
    r"|/\*.*?\*/"
    r"|\b(?:b|c)?r(?P<hash>#*)\"(?P<raw>.*?)\"(?P=hash)"
    r"|\"(?P<text>(?:[^\"\\]|\\.)*)\""
    r"|'(?:\\u\{[^}]*\}|\\x..|\\.|[^\\'])'",
    re.S,
)
NAME = re.compile(r"(?<![A-Z0-9_])KIANA_[A-Z0-9_]+")
QUOTED = re.compile(r'"([A-Za-z_][A-Za-z0-9_]*\*?[A-Za-z0-9_]*)"')


def literal_names(source):
    """KIANA_ names inside string literals, ignoring comments."""
    found = set()
    for token in TOKENS.finditer(source):
        text = token["raw"] if token["raw"] is not None else token["text"]
        if text and "KIANA_" in text:
            found.update(NAME.findall(text))
    return found


def block(source, start, end="\n];"):
    at = source.index(start)
    return source[at:source.index(end, at)]


def registry_entries(source):
    """Return {name: is internal}, reading one entry per top-level item."""
    entries, current = {}, ""
    for line in [*block(source, "static ENV_REGISTRY").splitlines()[1:], "    end"]:
        if re.match(r"    [A-Za-z]", line) and current:
            name = QUOTED.search(current)
            if name is None:
                raise ValueError(f"ENV_REGISTRY 里有一条没有名字：{current.strip()}")
            entries[name[1]] = "EnvClass::Internal" in current
            current = ""
        if not line.strip().startswith("//"):
            current += line + "\n"
    return entries


def changed_settings(one, two, prefix=""):
    """Dotted names of the settings that differ between two schemas."""
    left, right = one.get("properties", {}), two.get("properties", {})
    names = []
    for key in sorted({**left, **right}):
        a, b = left.get(key, {}), right.get(key, {})
        if a != b:
            names += changed_settings(a, b, f"{prefix}{key}.") or [prefix + key]
    return names


def check(root=ROOT):
    errors = []
    registry = (root / REGISTRY).read_text(encoding="utf-8")
    test = (root / REGISTRY_TEST).read_text(encoding="utf-8")
    entries = registry_entries(registry)
    # Aliases are quoted inside their entry, so every quoted name in the table is known.
    known = set(QUOTED.findall(block(registry, "static ENV_REGISTRY")))
    for name in ("INJECTED_NAMES", "NON_ENV_MARKERS"):
        known.update(QUOTED.findall(block(test, f"const {name}", "];")))
    families = [name.partition("*") for name in QUOTED.findall(block(registry, "static ENV_PREFIX_FAMILIES"))]

    def registered(name):
        return (name in known or name.startswith(("KIANA_TEST_", "KIANA_E2E_"))
                or any(name.startswith(head) and name.endswith(tail) for head, _, tail in families))

    missing = {}
    for path in sorted((root / "crates").glob("*/src/**/*.rs")):
        source = path.read_text(encoding="utf-8")
        if "KIANA_" in source:
            for name in literal_names(source):
                if not registered(name):
                    missing.setdefault(name, path.relative_to(root).as_posix())
    for name, path in sorted(missing.items()):
        errors.append(f"{name} 没有登记（出现在 {path}）。在 {REGISTRY} 里按字母顺序加一行；"
                      f"公开给用户的变量还要更新 {SNAPSHOT}")

    body = (root / SNAPSHOT).read_text(encoding="utf-8").split("---\n", 2)[2]
    listed = {line.split()[0] for line in body.splitlines()[1:] if line.strip()}
    refresh = ("运行 INSTA_UPDATE=always cargo test --locked -p kiana-coding-agent "
               "--tests -- doctor_env_lists_and_masks，再核对差异")
    for name in sorted(n for n, internal in entries.items() if not internal and n not in listed):
        errors.append(f"{name} 已登记，但 {SNAPSHOT} 里没有。{refresh}")
    for name in sorted(listed - set(entries)):
        errors.append(f"{name} 还在 {SNAPSHOT} 里，但已经不在登记表。{refresh}")

    if (root / SCHEMA).read_bytes() != (root / SCHEMA_GOLDEN).read_bytes():
        changed = changed_settings(*(json.loads((root / p).read_text(encoding="utf-8")) for p in (SCHEMA, SCHEMA_GOLDEN)))
        errors.append(f"{SCHEMA} 和 {SCHEMA_GOLDEN} 不一致（{'、'.join(changed) or '只差格式'}）。先运行 cargo run --locked -p kiana-config "
                      f"--bin kiana-settings-schema -- --out {SCHEMA}，再把结果复制到后者")
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--root", type=Path, default=ROOT)
    errors = check(parser.parse_args().root.resolve())
    print("\n".join(errors) if errors else "设置清单一致：变量登记、doctor 快照、两份配置格式。")
    return bool(errors)


if __name__ == "__main__":
    sys.exit(main())
