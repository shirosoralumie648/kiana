#!/usr/bin/env python3
"""Advisory Rust reachability inventory. Never delete code based on this list."""
from __future__ import annotations

import argparse
from collections import Counter
import json
from pathlib import Path
import re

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


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=Path("target/gate-check/unused-public.json"))
    args = parser.parse_args()
    report = scan(Path(__file__).resolve().parents[1])
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"Review {len(report['candidates'])} candidates in {args.output}")


if __name__ == "__main__":
    main()
