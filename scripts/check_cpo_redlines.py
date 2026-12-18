#!/usr/bin/env python3
"""Guard the CPO release redlines that can be checked in Rust source."""

from __future__ import annotations

import argparse
from bisect import bisect_left
from collections import Counter
from dataclasses import dataclass
from hashlib import sha256
import json
from pathlib import Path, PurePosixPath
import re


BASELINE_PATH = ".config/cpo-redline-baseline.json"
RUST_LITERAL_OR_COMMENT = re.compile(
    r"(?P<line>//[^\n]*)|(?P<block>/\*)"
    r'|(?<!\w)(?:br|cr|r)(?P<hashes>\#*)"'
    r'|(?P<string>(?:(?<!\w)[bc])?")'
    r"|(?P<char>(?:(?<!\w)b)?'(?:\\(?:u\{[\da-fA-F_]+\}|x[\da-fA-F]{2}|[^\n])|[^\\'\n])')"
)
BLOCK_DELIMITER = re.compile(r"/\*|\*/")
STRING_DELIMITER = re.compile(r'"|\\[\s\S]')
RUST_ESCAPE = re.compile(r"\\(u\{[\da-fA-F_]+\}|x[\da-fA-F]{2}|\n[ \t\n\r]*|[\s\S])")
ESCAPED_CHAR = {"n": "\n", "r": "\r", "t": "\t", "0": "\0", '"': '"', "'": "'", "\\": "\\"}
NON_NEWLINES = re.compile(r"[^\n]")
DELIMITER = re.compile(r"[(){}\[\]]")
ITEM_END = re.compile(r"->|[(){}\[\];,<>]")
CLOSING = {"(": ")", "[": "]", "{": "}"}
ATTRIBUTE = re.compile(r"#\s*(?P<inner>!)?\s*\[")
CFG = re.compile(r"cfg\s*\((.*)\)", re.DOTALL)
CFG_OPERATOR = re.compile(r"(all|any|not)\s*\((.*)\)", re.DOTALL)
BODY_ITEM = re.compile(
    r"(?:(?:pub(?:\s*\([^)]*\))?|async|const|unsafe|extern|default|auto)\s+)*"
    r"(?:(?:fn|mod|impl|trait|struct|enum|union|extern)\b|macro_rules\s*!)"
)
FUNCTION = re.compile(r"\bfn\s+(?:r#)?(?P<name>[^\W\d]\w*)\s*(?=[<(])")
BRACE_MACRO = re.compile(r"(?:[^\W\d]\w*\s*::\s*)*[^\W\d]\w*\s*!\s*\{")
MODULE = re.compile(r"\bmod\s+(?:r#)?(?P<name>[^\W\d]\w*)\s*(?P<end>[;{])")
PATH_ATTRIBUTE = re.compile(r"\bpath\s*=\s*\Z")
NONSPACE = re.compile(r"\S")
PRINT = re.compile(r"\b(?:r#)?(?P<name>e?println)\s*!\s*(?P<opening>[({\[])")
ALLOW = re.compile(r"//[ \t]*cpo-allow:[ \t]*\S")
COMPILE_TIME_INPUT = re.compile(
    r"(?:\b(?:env|option_env|include_str|include_bytes|include)\s*!\s*[({\[]"
    r"|#\s*\[\s*doc\s*=)\s*\Z"
)
IDENTITY_TOKEN = re.compile(r"\w+|[^\w\s]")
FINGERPRINT = re.compile(r"[0-9a-f]{64}")
LIB_TABLE = re.compile(r"^\s*\[\s*lib\s*\]\s*(?:#[^\n]*)?$", re.MULTILINE)

LITERAL_RULES = (
    ("porting-leakage", re.compile(
        r"\(node:|Cannot\s+read\s+properties\s+of\b|\[paste #[0-9]+undefined\]"
        r"|\bschema\s+is\s+false\b|\bUser-Agent:\s*node\b|\bundici\b|\bCARGO_MANIFEST_DIR\b"
        r"|\b(?:usage|help):[ \t]*npx\b|\bnpx\s+@earendil-works/kiana[\w-]*"
        r"|\bdropped thinking blocks=(?:0|\{[^}]+\})",
        re.IGNORECASE,
    )),
    ("internal-milestone", re.compile(r"\btarget/kiana-eval-reports/[^\s\"']*|\bWP[0-9]+\b", re.IGNORECASE)),
    ("empty-placeholder", re.compile(
        r"^\s*not\s+connected[.!]?\s*$|/work\b[^\n.!?]*\b(?:is\s+)?not\s+connected\b[^\n.!?]*[.!]?\s*$",
        re.IGNORECASE,
    )),
)


@dataclass(frozen=True)
class Literal:
    start: int
    end: int
    text: str
    is_char: bool = False


@dataclass(frozen=True)
class Finding:
    path: str
    line: int
    rule: str
    message: str
    fingerprint: str

    def diagnostic(self) -> dict:
        return {"path": self.path, "line": self.line, "rule": self.rule, "message": self.message}


def decode_escape(match: re.Match[str]) -> str:
    escape = match[1]
    if escape.startswith(("u{", "x")):
        digits = escape[2:-1] if escape.startswith("u{") else escape[1:]
        return chr(int(digits.replace("_", ""), 16))
    if escape.startswith("\n"):
        return ""
    return ESCAPED_CHAR.get(escape, escape)


def block_comment_end(source: str, start: int) -> int:
    depth = 1
    for token in BLOCK_DELIMITER.finditer(source, start):
        depth += 1 if token[0] == "/*" else -1
        if not depth:
            return token.end()
    return len(source)


def lex_rust(source: str) -> tuple[str, list[Literal], list[int]]:
    """Mask comments and literals with spaces while retaining source offsets."""
    parts = []
    literals = []
    allowances = []
    position = 0
    while match := RUST_LITERAL_OR_COMMENT.search(source, position):
        start, end = match.span()
        if match["line"]:
            if ALLOW.match(match[0]):
                allowances.append(start)
        elif match["block"]:
            end = block_comment_end(source, end)
        elif match["char"]:
            literals.append(Literal(start, end, match[0], is_char=True))
        else:
            content_start = end
            hashes = match["hashes"]
            if hashes is not None:
                closing = source.find('"' + hashes, content_start)
                content_end = len(source) if closing < 0 else closing
                end = min(content_end + len(hashes) + 1, len(source))
                value = source[content_start:content_end]
            else:
                content_end = next(
                    (token.start() for token in STRING_DELIMITER.finditer(source, content_start)
                     if token[0] == '"'),
                    len(source),
                )
                end = min(content_end + 1, len(source))
                value = RUST_ESCAPE.sub(decode_escape, source[content_start:content_end])
            literals.append(Literal(start, end, value))
        parts.extend((source[position:start], NON_NEWLINES.sub(" ", source[start:end])))
        position = end
    parts.append(source[position:])
    return "".join(parts), literals, allowances


def group_end(code: str, start: int) -> int:
    stack = [CLOSING[code[start]]]
    for token in DELIMITER.finditer(code, start + 1):
        if token[0] in CLOSING:
            stack.append(CLOSING[token[0]])
        elif token[0] == stack[-1]:
            stack.pop()
            if not stack:
                return token.end()
    return len(code)


def cfg_without_test(expression: str) -> bool | None:
    """Evaluate only what follows from test=false, leaving other cfgs unknown."""
    expression = expression.strip()
    if expression == "test":
        return False
    operator = CFG_OPERATOR.fullmatch(expression)
    if operator is None:
        return None
    arguments = []
    start = depth = 0
    body = operator[2]
    for token in re.finditer(r"[(),]", body):
        if token[0] == "," and not depth:
            arguments.append(cfg_without_test(body[start:token.start()]))
            start = token.end()
        elif token[0] != ",":
            depth += 1 if token[0] == "(" else -1
    if body[start:].strip():
        arguments.append(cfg_without_test(body[start:]))
    if operator[1] == "all":
        return False if False in arguments else None if None in arguments else True
    if operator[1] == "any":
        return True if True in arguments else None if None in arguments else False
    if len(arguments) == 1 and arguments[0] is not None:
        return not arguments[0]
    return None


def test_item_end(code: str, start: int) -> int:
    if macro := BRACE_MACRO.match(code, start):
        return group_end(code, macro.end() - 1)
    has_body = code.startswith("{", start) or BODY_ITEM.match(code, start) is not None
    position = start
    angles = 0
    while match := ITEM_END.search(code, position):
        symbol = match[0]
        if symbol in {"<", ">", "->"}:
            if has_body and symbol == "<":
                angles += 1
            elif symbol == ">" and angles:
                angles -= 1
            position = match.end()
            continue
        if symbol == "," and has_body:
            position = match.end()
            continue
        if symbol not in CLOSING:
            return match.end()
        position = group_end(code, match.start())
        if has_body and symbol == "{" and not angles:
            return position
    return len(code)


def attributes(code: str, literals: list[Literal]) -> tuple[list[tuple[int, int]], dict[int, str]]:
    """Find excluded item ranges and explicit external-module paths."""
    regions = []
    module_paths = {}
    literal_starts = [literal.start for literal in literals]
    position = 0
    while first := ATTRIBUTE.search(code, position):
        test_only = False
        explicit_path = None
        attribute = first
        prefix_end = len(code[:first.start()].rstrip()) if first["inner"] else None
        while attribute:
            end = group_end(code, attribute.end() - 1)
            body = code[attribute.end():end - 1].strip()
            cfg = CFG.fullmatch(body)
            if body == "test" or (cfg and cfg_without_test(cfg[1]) is False):
                if attribute["inner"]:
                    if prefix_end == 0:
                        return [(0, len(code))], {}
                    # An inner attribute also occurs at the start of an inline module.
                    if prefix_end is not None and code[prefix_end - 1] == "{":
                        opening = prefix_end - 1
                        regions.append((opening, group_end(code, opening)))
                else:
                    test_only = True
            elif PATH_ATTRIBUTE.fullmatch(body):
                index = bisect_left(literal_starts, attribute.end())
                if index < len(literals) and literals[index].end < end:
                    explicit_path = literals[index].text
            next_token = NONSPACE.search(code, end)
            position = next_token.start() if next_token else len(code)
            attribute = ATTRIBUTE.match(code, position)
        if explicit_path is not None:
            module_paths[position] = explicit_path
        if test_only:
            regions.append((first.start(), test_item_end(code, position)))
    return sorted(regions), module_paths


def crate_entry(path: Path) -> bool:
    parts = path.parts[3:]
    return parts in {("lib.rs",), ("main.rs",)} or (
        parts[0] == "bin" and (len(parts) == 2 or (len(parts) == 3 and parts[-1] == "main.rs"))
    )


def module_targets(source: RustSource, name: str, inline: list[str], explicit: str | None) -> list[Path]:
    path = source.path
    base = path.parent if path.name == "mod.rs" or crate_entry(source.relative) else path.with_suffix("")
    if explicit is not None:
        base = base if inline else path.parent
        return [base.joinpath(*inline, explicit).resolve()]
    directory = base.joinpath(*inline, name)
    return [directory.with_suffix(".rs").resolve(), (directory / "mod.rs").resolve()]


def in_test_region(regions: list[tuple[int, int]], offset: int) -> bool:
    return any(start <= offset < end for start, end in regions)


def external_modules(source: RustSource) -> tuple[set[Path], set[Path]]:
    test_modules: set[Path] = set()
    production_modules: set[Path] = set()
    inline: list[tuple[str, int]] = []
    for match in MODULE.finditer(source.code):
        while inline and match.start() >= inline[-1][1]:
            inline.pop()
        if match["end"] == "{":
            inline.append((match["name"], group_end(source.code, match.end() - 1)))
            continue
        # A visibility qualifier can sit between the path attribute and mod.
        prefix = source.code[max(0, match.start() - 100):match.start()]
        visibility = re.search(r"\bpub(?:\s*\([^)]*\))?\s*\Z", prefix)
        item_start = match.start() - (len(visibility[0]) if visibility else 0)
        targets = module_targets(
            source, match["name"], [name for name, _ in inline], source.module_paths.get(item_start),
        )
        destination = test_modules if in_test_region(source.regions, match.start()) else production_modules
        destination.update(targets)
    return test_modules, production_modules


@dataclass
class RustSource:
    path: Path
    relative: Path
    raw: str
    code: str
    literals: list[Literal]
    allowances: list[int]
    regions: list[tuple[int, int]]
    module_paths: dict[int, str]

    @classmethod
    def read(cls, root: Path, path: Path) -> RustSource:
        raw = path.read_text(encoding="utf-8")
        code, literals, allowances = lex_rust(raw)
        regions, module_paths = attributes(code, literals)
        return cls(path, path.relative_to(root), raw, code, literals, allowances, regions, module_paths)


def cli_output_allowed(root: Path, path: Path) -> bool:
    src = root.joinpath(*path.parts[:3])
    if (
        path.name in {"logging.rs", "output_guard.rs"}
        or path.parts[3:] == ("main.rs",)
        or path.parts[3] == "bin"
    ):
        return True
    if not (src / "main.rs").is_file() or (src / "lib.rs").is_file():
        return False
    manifest = src.parent / "Cargo.toml"
    return not manifest.is_file() or LIB_TABLE.search(manifest.read_text(encoding="utf-8")) is None


def invocation_identity(source: RustSource, start: int, end: int, literal_starts: list[int]) -> str:
    tokens = []
    position = start
    for index in range(bisect_left(literal_starts, start), bisect_left(literal_starts, end)):
        literal = source.literals[index]
        tokens.extend(IDENTITY_TOKEN.findall(source.code, position, literal.start))
        tokens.append(repr(literal.text) if not literal.is_char else literal.text)
        position = literal.end
    tokens.extend(IDENTITY_TOKEN.findall(source.code, position, end))
    return " ".join(tokens)


def scan_source(root: Path, source: RustSource) -> list[Finding]:
    relative = source.relative.as_posix()
    newlines = [match.start() for match in re.finditer("\n", source.raw)]
    functions = None

    def line_number(offset: int) -> int:
        return bisect_left(newlines, offset) + 1

    def finding(offset: int, rule: str, message: str, identity: str) -> Finding:
        nonlocal functions
        if functions is None:
            functions = [
                (match.start(), test_item_end(source.code, match.start()), match["name"])
                for match in FUNCTION.finditer(source.code)
            ]
        enclosing = "::".join(name for start, end, name in functions if start <= offset < end)
        fingerprint = sha256(f"{rule}\0{enclosing}\0{identity}".encode("utf-8")).hexdigest()
        return Finding(relative, line_number(offset), rule, message, fingerprint)

    findings = []
    for literal in source.literals:
        if literal.is_char or in_test_region(source.regions, literal.start):
            continue
        for rule, pattern in LITERAL_RULES:
            matches = list(pattern.finditer(literal.text))
            if not matches or COMPILE_TIME_INPUT.search(source.code, max(0, literal.start - 200), literal.start):
                continue
            for match in matches:
                message = " ".join(match[0].split())
                findings.append(finding(literal.start, rule, message, literal.text))

    if not cli_output_allowed(root, source.relative):
        literal_starts = [literal.start for literal in source.literals]
        allowed_lines = {line_number(offset) for offset in source.allowances}
        standalone = {
            line_number(offset) for offset in source.allowances
            if not source.raw[source.raw.rfind("\n", 0, offset) + 1:offset].strip()
        }
        for match in PRINT.finditer(source.code):
            if in_test_region(source.regions, match.start()):
                continue
            end = group_end(source.code, match.start("opening"))
            line = line_number(match.start())
            if line - 1 in standalone or any(
                number in allowed_lines for number in range(line, line_number(end - 1) + 1)
            ):
                continue
            macro = match["name"] + "!"
            identity = invocation_identity(source, match.start(), end, literal_starts)
            findings.append(finding(match.start(), "bare-print", macro, identity))
    return sorted(findings, key=lambda item: (item.line, item.rule, item.fingerprint))


def scan_repository(root: Path) -> tuple[int, list[Finding]]:
    source_patterns = ("crates/*/src/**/*.rs", "desktop/src-tauri/src/**/*.rs")
    paths = sorted(path for pattern in source_patterns for path in root.glob(pattern) if path.is_file())
    sources = [RustSource.read(root, path) for path in paths]
    active_refs: dict[Path, set[Path]] = {}
    test_modules: set[Path] = set()
    for source in sources:
        test, production = external_modules(source)
        test_modules.update(test)
        active_refs[source.path] = production

    # A test module's ordinary submodules are also test-only. Preserve files
    # referenced by an independently compiled production module.
    pending = list(test_modules)
    while pending:
        children = active_refs.get(pending.pop(), set()) - test_modules
        test_modules.update(children)
        pending.extend(children)
    entry_points = {source.path for source in sources if crate_entry(source.relative)}
    pending = list((active_refs.keys() - test_modules) | entry_points)
    test_modules.difference_update(entry_points)
    while pending:
        children = active_refs[pending.pop()] & test_modules
        test_modules.difference_update(children)
        pending.extend(children & active_refs.keys())

    findings = [finding for source in sources if source.path not in test_modules
                for finding in scan_source(root, source)]
    return len(paths), findings


def unique_keys(pairs: list[tuple[str, object]]) -> dict:
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"{BASELINE_PATH}: duplicate key {key!r}")
        result[key] = value
    return result


def read_baseline(path: Path) -> dict[str, dict[str, int]]:
    data = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique_keys)
    if (not isinstance(data, dict) or data.keys() != {"version", "files"}
            or type(data["version"]) is not int or data["version"] != 1 or not isinstance(data["files"], dict)):
        raise ValueError(f"{BASELINE_PATH}: expected a version 1 object with a files map")
    entries = data["files"]
    for name, counts in entries.items():
        parts = PurePosixPath(name).parts
        source_path = len(parts) >= 4 and (
            (parts[0] == "crates" and parts[2] == "src") or parts[:3] == ("desktop", "src-tauri", "src")
        )
        if (not source_path or not name.endswith(".rs")
                or ".." in parts or PurePosixPath(name).as_posix() != name
                or not isinstance(counts, dict) or not counts
                or any(not FINGERPRINT.fullmatch(key) or type(count) is not int or count <= 0
                       for key, count in counts.items())):
            raise ValueError(f"{BASELINE_PATH}: invalid entry for {name!r}")
    return entries


def check(root: Path, *, strict: bool, initialize: bool) -> dict:
    report = {
        "ok": False, "mode": "strict" if strict else "init-baseline" if initialize else "check",
        "scanned_files": 0, "violations": [], "new_violations": [], "cleared_files": [],
        "reduced_files": {}, "errors": [],
    }
    path = root / BASELINE_PATH
    try:
        baseline = None
        if not strict:
            try:
                baseline = read_baseline(path)
            except FileNotFoundError:
                pass
        report["scanned_files"], findings = scan_repository(root)
        report["violations"] = [finding.diagnostic() for finding in findings]
        current: dict[str, Counter[str]] = {}
        new_findings = []
        for finding in findings:
            counts = current.setdefault(finding.path, Counter())
            counts[finding.fingerprint] += 1
            allowed = (baseline or {}).get(finding.path, {}).get(finding.fingerprint, 0)
            if counts[finding.fingerprint] > allowed:
                new_findings.append(finding.diagnostic())
        if initialize and baseline is None:
            new_findings.clear()
        report["new_violations"] = new_findings
        for name, old in (baseline or {}).items():
            before, after = sum(old.values()), sum(current.get(name, {}).values())
            if after < before:
                report["reduced_files"][name] = {"before": before, "after": after}
                if not after:
                    report["cleared_files"].append(name)
        if initialize and not new_findings and current != baseline:
            path.parent.mkdir(parents=True, exist_ok=True)
            data = json.dumps({"version": 1, "files": current}, indent=2, sort_keys=True)
            path.write_text(data + "\n", encoding="utf-8", newline="\n")
        report["ok"] = not new_findings
    except (OSError, ValueError) as error:
        report["errors"].append(str(error))
    return report


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--json", action="store_true", help="print a JSON result")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="reject findings beyond the recorded baseline (default)")
    mode.add_argument("--init-baseline", action="store_true", help="capture the first baseline or tighten an existing one")
    parser.add_argument("--strict", action="store_true", help="reject all findings regardless of the baseline")
    args = parser.parse_args()
    if args.strict and args.init_baseline:
        parser.error("--strict cannot be combined with --init-baseline")
    if not args.root.is_dir():
        parser.error(f"--root is not a directory: {args.root}")
    report = check(args.root.resolve(), strict=args.strict, initialize=args.init_baseline)
    if args.json:
        print(json.dumps(report, indent=2, ensure_ascii=False))
    else:
        status = "PASS" if report["ok"] else "FAIL"
        print(f"[{status}] CPO redlines ({report['mode']}, scanned={report['scanned_files']}, "
              f"violations={len(report['violations'])}, new={len(report['new_violations'])})")
        for error in report["errors"]:
            print(f"  {error}")
        for item in report["new_violations"]:
            print(f"  {item['path']}:{item['line']}: [{item['rule']}] {item['message']}")
        for path, change in report["reduced_files"].items():
            cleared = " (cleared)" if not change["after"] else ""
            print(f"  {path}: {change['before']} -> {change['after']} violations{cleared}")
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
