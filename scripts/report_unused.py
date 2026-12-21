#!/usr/bin/env python3
"""Inventory public Rust APIs and optionally enforce the reviewed allowlist."""
from __future__ import annotations

import argparse
from collections import Counter
import json
from pathlib import Path, PurePosixPath
import re
import sys

from check_architecture import RustFile, read_workspace

# An identifier reference includes function pointers, trait dispatch sites,
# qualified paths, callbacks and macros. Ignore "fn x" declarations and imports.
NAME = r"(?:r#)?([^\W\d]\w*)"
IDENT = re.compile(NAME)
FN = re.compile(r"\bfn\s+" + NAME)
PUBLIC = re.compile(r"\bpub\s+(?:(?:const|unsafe|async|extern)\s+)*fn\s+" + NAME)
USE = re.compile(r"\b(pub\s+)?use\s+([^;]+);")
GLOB = re.compile(r"((?:\w+\s*::\s*)+)\*")
IMPL = re.compile(r"\bimpl(?:\s*<[^;{}]*?>)?\s+((?:\w+::)*\w+)[^;{}]*\{")
TEST = re.compile(r"#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]\s*(?:pub\s+)?mod\s+\w+\s*\{")


def block_end(code: str, start: int) -> int:
    depth = 1
    for brace in re.compile("[{}]").finditer(code, start):
        depth += 1 if brace[0] == "{" else -1
        if depth == 0:
            return brace.end()
    return len(code)


def scan(root: Path) -> dict:
    references: Counter[str] = Counter()
    candidates = []
    exports: set[str] = set()
    globs = []
    members = read_workspace(root)
    for member in members:
        base = Path(member.manifest_path).parent
        for folder in ("src", "examples", "benches", "tests"):
            for path in sorted((root / base / folder).rglob("*.rs")):
                source = RustFile(root, path.relative_to(root).as_posix())
                code = source.code
                # Test callers count, but test helpers are not product candidates.
                references.update(IDENT.findall(FN.sub("", USE.sub("", code))))
                if folder != "src":
                    continue
                public_sdk = member.name == "kiana-sdk"
                if public_sdk or path.name == "sdk_exports.rs":
                    for item in USE.finditer(code):
                        if item[1]:
                            exports.update(IDENT.findall(item[2]))
                            for prefix in GLOB.findall(item[2]):
                                mod = prefix.replace(" ", "").strip(":").split("::")
                                if mod[0] == "crate":
                                    mod[0] = member.name.replace("-", "_")
                                globs.append("::".join(mod))
                if public_sdk:
                    continue
                module = path.relative_to(root / base / "src").with_suffix("")
                parts = list(module.parts)
                if parts[-1] in ("lib", "mod", "main"):
                    parts.pop()
                key = "::".join([member.name.replace("-", "_"), *parts])
                if "tests" in parts:
                    continue
                hidden = [(m.start(), block_end(code, m.end())) for m in TEST.finditer(code)]
                owners = [(m.end(), block_end(code, m.end()), m[1].split("::")[-1])
                          for m in IMPL.finditer(code)]
                for m in PUBLIC.finditer(code):
                    if any(a <= m.start() < b for a, b in hidden):
                        continue
                    owner = next((name for a, b, name in owners if a <= m.start() < b), None)
                    candidates.append(dict(crate=member.name, path=source.path, module=key,
                                           line=source.line_number(m.start()), name=m[1], owner=owner))

    items = [item for item in candidates
             if not references[item["name"]] and item["name"] not in exports
             and item["owner"] not in exports and item["module"] not in globs]
    return {
        "advisory": True, "crates": len(members), "publicDefinitions": len(candidates),
        "method": "Lexical workspace references including tests, excluding declarations, imports, "
                  "comments, strings and known SDK exports. Shared names, macro generation, "
                  "indirect re-exports and feature selection can affect results.",
        "candidates": sorted(items, key=lambda item: (item["path"], item["line"])),
    }


def check_allowlist(report: dict, data: object) -> list[str]:
    """Compare exact candidate identities with reviewed entries; fail closed."""
    if not isinstance(data, dict) or set(data) != {"version", "entries"}:
        return ["allowlist must contain exactly version and entries"]
    if type(data["version"]) is not int or data["version"] != 1 or not isinstance(data["entries"], list):
        return ["allowlist requires version 1 and an entries array"]

    by_name: dict[tuple[str, str], list[dict]] = {}
    for item in report["candidates"]:
        by_name.setdefault((item["path"], item["name"]), []).append(item)

    errors: list[str] = []
    matched: set[int] = set()
    for index, entry in enumerate(data["entries"], 1):
        label = f"entry {index}"
        if not isinstance(entry, dict) or not {"path", "name", "reason"} <= set(entry) or set(entry) - {"path", "name", "owner", "reason"}:
            errors.append(f"{label}: expected path, name, reason and optional owner")
            continue
        path, name, reason = entry["path"], entry["name"], entry["reason"]
        if (not isinstance(path, str) or not path or PurePosixPath(path).is_absolute()
                or str(PurePosixPath(path)) != path or any(p in (".", "..") for p in path.split("/"))
                or not path.endswith(".rs") or any(c in path for c in "*?[]\\")):
            errors.append(f"{label}: path must be an exact normalized repository-relative Rust path")
            continue
        if not isinstance(name, str) or not re.fullmatch(NAME, name):
            errors.append(f"{label}: name must be an exact Rust identifier")
            continue
        if not isinstance(reason, str) or not reason.strip():
            errors.append(f"{label}: reason must be nonempty")
            continue
        if "owner" in entry and entry["owner"] is not None and (
                not isinstance(entry["owner"], str) or not re.fullmatch(NAME, entry["owner"])):
            errors.append(f"{label}: owner must be an exact impl name or null")
            continue
        candidates = by_name.get((path, name), [])
        if "owner" in entry:
            candidates = [item for item in candidates if item["owner"] == entry["owner"]]
        if not candidates:
            errors.append(f"{label}: stale or unmatched entry {path}::{name}")
            continue
        if len(candidates) != 1:
            errors.append(f"{label}: ambiguous entry {path}::{name}; specify a unique owner")
            continue
        item = candidates[0]
        identity = id(item)
        if identity in matched:
            errors.append(f"{label}: duplicate entry {path}::{name}")
        matched.add(identity)

    for item in report["candidates"]:
        if id(item) not in matched:
            owner = f" ({item['owner']})" if item["owner"] else ""
            errors.append(f"new candidate: {item['path']}:{item['line']} {item['name']}{owner}")
    return errors


def _unique_object(pairs: list[tuple[str, object]]) -> dict:
    obj: dict = {}
    for key, value in pairs:
        if key in obj:
            raise ValueError(f"duplicate JSON key: {key}")
        obj[key] = value
    return obj


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=Path("target/gate-check/unused-public.json"))
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--check", action="store_true", help="fail on new, stale or ambiguous candidates")
    parser.add_argument("--allowlist", type=Path, default=Path("scripts/unused_allowlist.json"),
                        help="reviewed JSON allowlist, relative to workspace root")
    args = parser.parse_args()
    root = args.root.resolve()
    report = scan(root)
    report["advisory"] = not args.check
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"Review {len(report['candidates'])} candidates in {args.output}")
    if args.check:
        path = args.allowlist if args.allowlist.is_absolute() else root / args.allowlist
        try:
            data = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=_unique_object)
        except (OSError, ValueError) as error:
            print(f"allowlist error: {error}", file=sys.stderr)
            return 1
        errors = check_allowlist(report, data)
        if errors:
            print("\n".join(errors), file=sys.stderr)
            return 1
        print("Allowlist matches all candidates")
    return 0


if __name__ == "__main__":
    sys.exit(main())
