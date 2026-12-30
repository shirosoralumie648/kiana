#!/usr/bin/env python3
"""Check Rust source, workspace boundaries, and documentation for regressions."""

from __future__ import annotations

import argparse
from bisect import bisect_left
from collections.abc import Callable
from dataclasses import dataclass
from functools import cached_property
from graphlib import CycleError, TopologicalSorter
import json
import os
from pathlib import Path, PureWindowsPath
import re
from typing import Iterable, Iterator
from urllib.parse import unquote

from rust_lex import lex_rust as rust_tokens


MAX_NEW_PROD_LINES = 600
MAX_NEW_FN_LINES = 120
MAX_NEW_INLINE_TEST_LINES = 150
NEW_LIMITS = {
    "prod_lines": MAX_NEW_PROD_LINES,
    "max_fn_lines": MAX_NEW_FN_LINES,
    "inline_test_lines": MAX_NEW_INLINE_TEST_LINES,
}
BASELINE_KEYS = {
    "prod_lines": "max_prod_lines",
    "max_fn_lines": "max_fn_lines",
    "inline_test_lines": "max_inline_test_lines",
}
BASELINE_PATH = ".config/arch-ratchet.json"
STALE_SLACK_LINES = 100
STALE_SLACK_RATIO_NUM = 11
STALE_SLACK_RATIO_DEN = 10
MAX_TEST_LINES = 2000
TEST_BASELINE_PATH = ".config/test-length-ratchet.json"
TEST_PATTERNS = ("crates/*/tests/**/*.rs", "crates/*/src/**/tests.rs")

RESULT_STRING_BASELINE_PATH = ".config/result-string-ratchet.json"
DIRTY_DIRECTORIES = {".git", ".aws", ".codex", ".agents"}

EXEMPTION = re.compile(r"^//[ \t]*@arch-exempt:[ \t]*(data-table|serde-display)(?=\s|$)")
TODO_MARKER = "TODO: 按 TS 源"
RUST_STRUCTURE = re.compile(
    r"(?P<test>#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\])"
    r"|(?P<function>\bfn\s+(?:r#)?[^\W\d]\w*)"
    r"|(?P<macro_brace>\b(?:r#)?[^\W\d]\w*\s*!\s*\{)|->|[(){}\[\];<>]"
)
CLOSING_DELIMITERS = {")": "(", "]": "[", "}": "{"}
SERDE_PATH = re.compile(
    r"\b(?:r#)?serde_json\s*::\s*(?:r#)?(to_(?:string|vec|writer)(?:_pretty)?)\b\s*(\(|::\s*<)"
)
TYPE_DELIMITER = re.compile(r"->|[<>{}()\[\]]")
CALL_OPENING = re.compile(r"\s*\(")
RUST_PATH_ATTRIBUTE = re.compile(r"\s*(?:r#)?path\s*=(?P<value>\s*)(?=[\],)])")
RUST_CFG_ATTRIBUTE = re.compile(r"\s*(?:r#)?cfg_attr\s*\(")
RUST_CFG_DELIMITER = re.compile(r"[(){}\[\],]")
RUST_MODULE_SCOPE = re.compile(
    r"(?P<attribute>#\s*\[\s*(?=(?:r#)?(?:path|cfg_attr)\b))"
    r"|\bmod\s+(?:r#)?(?P<module>[^\W\d]\w*)\s*(?P<body>[{;])|[{};]"
)
RUST_PATH_ESCAPE = re.compile(r"\\(?:\n\s*|x[\da-fA-F]{2}|u\{[\da-fA-F_]+\}|.)")


@dataclass(frozen=True)
class RustLex:
    code: str
    exemptions: dict[str, set[int]]
    has_todo_comment: bool
    strings: dict[int, int]


def lex_rust(source: str, line_number: Callable[[int], int]) -> RustLex:
    """Blank Rust comments and literals while preserving offsets and newlines."""
    code, tokens = rust_tokens(source)
    exemptions = {"data-table": set(), "serde-display": set()}
    strings = {}
    for token in tokens:
        if token.kind == "line" and (marker := EXEMPTION.match(token.text)):
            exemptions[marker[1]].add(line_number(token.start))
        if (token.kind == "string" and not token.prefix
                or token.kind == "raw" and token.prefix == "r"):
            strings[token.start] = token.end
    has_todo = any(token.kind in {"line", "block"} and TODO_MARKER in token.text for token in tokens)
    return RustLex(code, exemptions, has_todo, strings)


@dataclass(frozen=True)
class RustFile:
    root: Path
    path: str

    @cached_property
    def source(self) -> str:
        return (self.root / self.path).read_text(encoding="utf-8")

    @cached_property
    def newlines(self) -> list[int]:
        return [token.start() for token in re.finditer("\n", self.source)]

    def line_number(self, offset: int) -> int:
        return bisect_left(self.newlines, offset) + 1

    @cached_property
    def line_count(self) -> int:
        return len(self.newlines) + int(bool(self.source) and not self.source.endswith("\n"))

    @cached_property
    def lexed(self) -> RustLex:
        return lex_rust(self.source, self.line_number)

    @property
    def code(self) -> str:
        return self.lexed.code

    @cached_property
    def data_table(self) -> bool:
        return any(line <= 5 for line in self.lexed.exemptions["data-table"])

    @cached_property
    def production_structure(self) -> tuple[int, int]:
        """Find the first top-level test attribute and the longest function span."""
        scopes: list[tuple[str, int | None]] = []
        pending: dict[int, tuple[int, int]] = {}
        longest = 0

        for token in RUST_STRUCTURE.finditer(self.code):
            depth = len(scopes)
            symbol = "{" if token["macro_brace"] else token[0]
            if token["test"]:
                if not scopes:
                    return token.start(), longest
                continue
            if token["function"]:
                pending[depth] = (self.line_number(token.start()), 0)
                continue

            function_line, generic_depth = pending.get(depth, (None, 0))
            starts_body = symbol == "{" and not generic_depth and not token["macro_brace"]
            if function_line is not None:
                if symbol == "<":
                    pending[depth] = (function_line, generic_depth + 1)
                elif symbol == ">" and generic_depth:
                    pending[depth] = (function_line, generic_depth - 1)
                elif symbol == ";" or starts_body:
                    del pending[depth]

            if symbol in ("{", "(", "["):
                body_start = function_line if starts_body else None
                scopes.append((symbol, body_start))
            elif scopes and CLOSING_DELIMITERS.get(symbol) == scopes[-1][0]:
                pending.pop(depth, None)
                _, body_start = scopes.pop()
                if body_start is not None:
                    longest = max(longest, self.line_number(token.start()) - body_start + 1)

        return len(self.code), longest

    @cached_property
    def metrics(self) -> dict[str, int]:
        if self.path.endswith("/tests.rs") or "/tests/" in self.path:
            return {
                "prod_lines": 0,
                "max_fn_lines": 0,
                "inline_test_lines": 0,
            }
        production_end, max_fn_lines = self.production_structure
        prod_lines = self.line_count
        if production_end < len(self.code):
            prod_lines = self.line_number(production_end) - 1
        return {
            "prod_lines": prod_lines,
            "max_fn_lines": max_fn_lines,
            "inline_test_lines": self.line_count - prod_lines,
        }


def rust_files(root: Path, patterns: tuple[str, ...]) -> list[RustFile]:
    paths = {path for pattern in patterns for path in root.glob(pattern) if path.is_file()}
    return [RustFile(root, path.relative_to(root).as_posix()) for path in sorted(paths)]


def read_baseline(path: Path) -> dict[str, dict[str, int]]:
    try:
        entries = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        return {}
    if not isinstance(entries, dict):
        raise ValueError(f"{BASELINE_PATH} must contain an object keyed by Rust source path")
    expected_keys = set(BASELINE_KEYS.values())
    for name, limits in entries.items():
        if (
            not isinstance(limits, dict)
            or limits.keys() != expected_keys
            or any(type(limit) is not int or limit < 0 for limit in limits.values())
        ):
            raise ValueError(f"{BASELINE_PATH}: invalid limits for {name!r}")
    return entries


def exceeded_limits(source: RustFile, limits: dict[str, int]) -> list[str]:
    return [
        f"{source.path}: {metric} {value} exceeds limit {limits[metric]}"
        for metric, value in source.metrics.items()
        if value > limits[metric] and (metric != "prod_lines" or not source.data_table)
    ]


def stale_limits(source: RustFile, limits: dict[str, int]) -> list[str]:
    return [
        f"{source.path}: {metric} limit {limits[metric]} is more than 10% and "
        f"{STALE_SLACK_LINES} lines above actual {value}; "
        "run python3 scripts/check_architecture.py --update-ratchet"
        for metric, value in source.metrics.items()
        if (metric != "prod_lines" or not source.data_table)
        and limits[metric] - value > STALE_SLACK_LINES
        and limits[metric] * STALE_SLACK_RATIO_DEN > value * STALE_SLACK_RATIO_NUM
    ]


def write_baseline(path: Path, entries: dict[str, dict[str, int]]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(entries, indent=2, sort_keys=True) + "\n", encoding="utf-8", newline="\n")


def check_ratchet(
    root: Path, files: list[RustFile], mode: str | None,
    pending_writes: list[Callable[[], None]] | None = None,
) -> dict:
    path = root / BASELINE_PATH
    baseline = {} if mode == "init" else read_baseline(path)
    next_baseline = {}
    errors = []
    for source in files:
        old_limits = baseline.get(source.path)
        if mode != "init":
            limits = NEW_LIMITS if old_limits is None else {
                metric: old_limits[key] for metric, key in BASELINE_KEYS.items()
            }
            errors.extend(exceeded_limits(source, limits))
            if mode is None and old_limits is not None:
                errors.extend(stale_limits(source, limits))

        if mode == "init" or (mode == "update" and old_limits is not None):
            if exceeded_limits(source, NEW_LIMITS):
                next_baseline[source.path] = {
                    key: source.metrics[metric] if old_limits is None else min(
                        source.metrics[metric], old_limits[key]
                    )
                    for metric, key in BASELINE_KEYS.items()
                }

    if mode is None:
        existing = {source.path for source in files}
        for missing in baseline:
            if missing not in existing:
                errors.append(
                    f"{missing}: listed in {BASELINE_PATH} but file does not exist; "
                    "run python3 scripts/check_architecture.py --update-ratchet"
                )

    if mode == "init" or (mode == "update" and not errors and next_baseline != baseline):
        if pending_writes is None:
            write_baseline(path, next_baseline)
        else:
            pending_writes.append(lambda baseline=next_baseline: write_baseline(path, baseline))
        baseline = next_baseline

    exempt_files = [source for source in files if source.data_table]
    return result(
        errors,
        scanned_files=len(files),
        baseline_entries=len(baseline),
        data_table_exempt_files=len(exempt_files),
        data_table_prod_lines=sum(source.metrics["prod_lines"] for source in exempt_files),
    )


def read_test_baseline(path: Path) -> dict[str, int]:
    try:
        entries = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        return {}
    if not isinstance(entries, dict) or any(
        not isinstance(name, str) or type(limit) is not int or limit < 0
        for name, limit in entries.items()
    ):
        raise ValueError(f"{TEST_BASELINE_PATH} must contain an object of line counts keyed by test file path")
    return entries


def write_test_baseline(path: Path, entries: dict[str, int]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(entries, indent=2, sort_keys=True) + "\n", encoding="utf-8", newline="\n")


RESULT_STRING_FN = re.compile(r"\bpub\s+(?:(?:async|const|unsafe|extern)\s+)*fn\s+")
CFG_TEST_ATTRIBUTE = re.compile(r"#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]")
MACRO_RULES = re.compile(r"\bmacro_rules\s*!\s*(?:r#)?[^\W\d]\w*\s*[{\[(]")


def _crate_name(path: str) -> str:
    parts = path.split("/")
    return parts[1] if len(parts) > 1 and parts[0] == "crates" else parts[0]


def _balanced(code: str, start: int, opening: str, closing: str) -> int | None:
    depth = 0
    for index in range(start, len(code)):
        if code[index] == opening:
            depth += 1
        elif code[index] == closing:
            depth -= 1
            if depth == 0:
                return index
    return None


def _test_module_ranges(code: str) -> list[tuple[int, int]]:
    ranges = []
    for match in CFG_TEST_ATTRIBUTE.finditer(code):
        index = match.end()
        while index < len(code) and code[index] not in "{;":
            index += 1
        if index < len(code) and code[index] == "{":
            end = _balanced(code, index, "{", "}")
            if end is not None:
                ranges.append((match.start(), end + 1))
    return ranges


def _macro_rules_ranges(code: str) -> list[tuple[int, int]]:
    ranges = []
    for match in MACRO_RULES.finditer(code):
        opening = match.end() - 1
        closing = {"{": "}", "(": ")", "[": "]"}[code[opening]]
        end = _balanced(code, opening, code[opening], closing)
        if end is not None:
            ranges.append((match.start(), end + 1))
    return ranges


def _skip_angles(code: str, start: int) -> int:
    depth = 0
    index = start
    while index < len(code):
        if code.startswith("->", index):
            index += 2
            continue
        if code[index] == "<":
            depth += 1
        elif code[index] == ">":
            depth -= 1
            if depth == 0:
                return index + 1
        index += 1
    return index


def _split_arguments(text: str) -> list[str]:
    parts, depth, start = [], 0, 0
    index = 0
    while index < len(text):
        if text.startswith("->", index):
            index += 2
            continue
        char = text[index]
        if char in "<([":
            depth += 1
        elif char in ">)]":
            depth -= 1
        elif char == "," and depth == 0:
            parts.append(text[start:index])
            start = index + 1
        index += 1
    parts.append(text[start:])
    return parts


def _is_result_string(return_type: str) -> bool:
    text = "".join(return_type.split())
    for prefix in ("std::result::Result<", "core::result::Result<", "Result<"):
        if text.startswith(prefix) and text.endswith(">"):
            arguments = _split_arguments(text[len(prefix):-1])
            return len(arguments) == 2 and arguments[1] == "String"
    return False


def result_string_functions(source: RustFile) -> list[tuple[int, str]]:
    """Public functions whose signature returns Result<_, String>, as (line, name)."""
    if source.path.endswith("/tests.rs") or "/tests/" in source.path:
        return []
    production_end, _ = source.production_structure
    code = source.code[:production_end]
    ignored = _test_module_ranges(code) + _macro_rules_ranges(code)
    functions = []
    for match in RESULT_STRING_FN.finditer(code):
        if any(start <= match.start() < end for start, end in ignored):
            continue
        index = match.end()
        while index < len(code) and code[index].isspace():
            index += 1
        if code.startswith("r#", index):
            index += 2
        name_start = index
        while index < len(code) and (code[index].isalnum() or code[index] == "_"):
            index += 1
        name = code[name_start:index]
        while index < len(code) and code[index].isspace():
            index += 1
        if index < len(code) and code[index] == "<":
            index = _skip_angles(code, index)
            while index < len(code) and code[index].isspace():
                index += 1
        if index >= len(code) or code[index] != "(":
            continue
        close = _balanced(code, index, "(", ")")
        if close is None:
            continue
        index = close + 1
        while index < len(code) and code[index].isspace():
            index += 1
        if not code.startswith("->", index):
            continue
        index += 2
        start = index
        depth = 0
        while index < len(code):
            if code.startswith("->", index):
                index += 2
                continue
            char = code[index]
            if char in "<([":
                depth += 1
            elif char in ">)]":
                depth -= 1
            elif depth == 0 and char in "{;":
                break
            elif depth == 0 and code.startswith("where", index) and (
                index == 0 or not (code[index - 1].isalnum() or code[index - 1] == "_")
            ) and (index + 5 >= len(code) or not (code[index + 5].isalnum() or code[index + 5] == "_")):
                break
            index += 1
        if _is_result_string(code[start:index]):
            functions.append((source.line_number(match.start()), name))
    return functions


def result_string_lines(source: RustFile) -> list[int]:
    return [line for line, _ in result_string_functions(source)]


def result_string_entries(files: list[RustFile]) -> dict[str, list[str]]:
    entries: dict[str, list[str]] = {}
    for source in files:
        for line, name in result_string_functions(source):
            entries.setdefault(_crate_name(source.path), []).append(f"{source.path}:{line} {name}")
    return entries


def result_string_counts(files: list[RustFile]) -> dict[str, int]:
    counts: dict[str, int] = {}
    for source in files:
        count = len(result_string_functions(source))
        if count:
            name = _crate_name(source.path)
            counts[name] = counts.get(name, 0) + count
    return counts


def read_result_string_baseline(path: Path) -> dict[str, int]:
    try:
        entries = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        return {}
    if not isinstance(entries, dict):
        raise ValueError(f"{RESULT_STRING_BASELINE_PATH} must contain an object keyed by crate name")
    for name, limit in entries.items():
        if not isinstance(name, str) or type(limit) is not int or limit < 0:
            raise ValueError(f"{RESULT_STRING_BASELINE_PATH}: invalid limit for {name!r}")
    return entries


def write_result_string_baseline(path: Path, entries: dict[str, int]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(entries, indent=2, sort_keys=True) + "\n", encoding="utf-8", newline="\n")


def check_test_length(root: Path, files: list[RustFile], mode: str | None) -> dict:
    path = root / TEST_BASELINE_PATH
    baseline = {} if mode == "init" else read_test_baseline(path)
    errors = []
    next_baseline = {}
    for source in files:
        if mode == "init":
            if source.line_count > MAX_TEST_LINES:
                next_baseline[source.path] = source.line_count
            continue
        limit = baseline.get(source.path, MAX_TEST_LINES)
        if source.line_count > limit:
            errors.append(
                f"{source.path}: 测试文件 {source.line_count} 行，超过上限 {limit} 行"
                f"（新测试文件上限 {MAX_TEST_LINES} 行，已有文件只许变短）"
            )
    if mode == "init":
        write_test_baseline(path, next_baseline)
        baseline = next_baseline
    return result(errors, scanned_files=len(files), baseline_entries=len(baseline))


def check_result_string_ratchet(
    root: Path, files: list[RustFile], mode: str | None,
    pending_writes: list[Callable[[], None]] | None = None,
) -> dict:
    path = root / RESULT_STRING_BASELINE_PATH
    counts = result_string_counts(files)
    baseline = {} if mode == "init" else read_result_string_baseline(path)
    errors = []
    if mode != "init":
        entries = result_string_entries(files)
        for name, count in sorted(counts.items()):
            limit = baseline.get(name, 0)
            if count > limit:
                detail = "; ".join(entries.get(name, []))
                errors.append(
                    f"{name}: {count} public Result<_, String> functions exceeds limit {limit}: {detail}"
                )
    next_baseline = {}
    if mode == "init":
        next_baseline = {name: count for name, count in counts.items() if count}
    elif mode == "update" and not errors:
        for name in sorted(set(counts) | set(baseline)):
            count = counts.get(name, 0)
            old = baseline.get(name, count)
            next_baseline[name] = min(old, count)
        next_baseline = {name: limit for name, limit in next_baseline.items() if limit}
    if mode == "init" or (mode == "update" and not errors and next_baseline != baseline):
        if pending_writes is None:
            write_result_string_baseline(path, next_baseline)
        else:
            pending_writes.append(
                lambda baseline=next_baseline: write_result_string_baseline(path, baseline)
            )
        baseline = next_baseline
    return result(
        errors,
        result_string_functions=sum(counts.values()),
        result_string_limit=sum(baseline.values()),
        result_string_counts=counts,
        result_string_limits={name: baseline.get(name, 0) for name in sorted(set(counts) | set(baseline))},
    )


def check_ratchet_and_result_strings(root: Path, files: list[RustFile], mode: str | None) -> dict:
    pending_writes: list[Callable[[], None]] = []
    first = check_ratchet(root, files, mode, pending_writes)
    second = check_result_string_ratchet(root, files, mode, pending_writes)
    if first["ok"] and second["ok"]:
        for write in pending_writes:
            write()
    counts = {key: value for key, value in first.items() if key not in ("ok", "errors")}
    counts.update({key: value for key, value in second.items() if key not in ("ok", "errors")})
    return result(first["errors"] + second["errors"], **counts)


def check_serde(files: list[RustFile]) -> list[str]:
    errors = []
    for source in files:
        if "serde_json" not in source.source:
            continue
        production_end, _ = source.production_structure
        for match in SERDE_PATH.finditer(source.code, 0, production_end):
            if match[2] != "(" and not generic_call(source.code, match.end(), production_end):
                continue
            line = source.line_number(match.start())
            if line not in source.lexed.exemptions["serde-display"]:
                errors.append(f"{source.path}:{line}: use kiana-json instead of serde_json::{match[1]}")
    return errors


def generic_call(code: str, start: int, end: int) -> bool:
    """Look for a call opening after the explicit type arguments."""
    angles = 1
    delimiters = 0
    for token in TYPE_DELIMITER.finditer(code, start, end):
        symbol = token[0]
        if symbol in ("{", "(", "["):
            delimiters += 1
        elif symbol in CLOSING_DELIMITERS:
            delimiters -= 1
        elif not delimiters:
            if symbol == "<":
                angles += 1
            elif symbol == ">":
                angles -= 1
                if angles == 0:
                    return CALL_OPENING.match(code, token.end(), end) is not None
    return False


def check_hygiene(root: Path, files: list[RustFile]) -> list[str]:
    errors = []
    for directory, subdirs, _ in os.walk(root / "docs"):
        subdirs.sort()
        for name in sorted(DIRTY_DIRECTORIES.intersection(subdirs)):
            path = (Path(directory) / name).relative_to(root).as_posix()
            errors.append(f"{path}: nested local metadata directory")
            subdirs.remove(name)
    for source in files:
        if source.line_count <= 40 and source.lexed.has_todo_comment:
            errors.append(f"{source.path}: TODO: 按 TS 源 skeleton")
        elif not source.code.strip():
            lines = [line.lstrip() for line in source.source.split("\n") if line.strip()]
            if lines and all(line.startswith("//!") for line in lines):
                errors.append(f"{source.path}: empty Rust skeleton with only //! documentation")
    return errors


# Only the Cargo TOML statements used by the architecture checks are interpreted.
# Keep the lexical pass aware of quoted strings, comments, and nested values so
# that feature arrays and multiline metadata cannot look like table declarations.
_TOML_STRING = (
    r'"""(?:\\.|(?!""")[^\\])*"""'
    r"|'''(?:(?!''').)*'''"
    r'|"(?:\\.|[^"\\])*"'
    r"|'[^']*'"
)
_TOML_TOKEN = re.compile(
    rf"(?P<string>{_TOML_STRING})|(?P<comment>\#[^\n]*)|[{{}}\[\],\n]",
    re.DOTALL,
)
_TOML_KEY = r"""(?:[A-Za-z0-9_-]+|"(?:\\.|[^"\\])*"|'[^']*')"""
_TOML_ASSIGNMENT = re.compile(
    rf"({_TOML_KEY}(?:\s*\.\s*{_TOML_KEY})*)\s*=\s*(.+)", re.DOTALL
)
_TOML_HEADER = re.compile(
    rf"\[\[?\s*({_TOML_KEY}(?:\s*\.\s*{_TOML_KEY})*)\s*\]\]?"
)
_TOML_STRINGS = re.compile(_TOML_STRING, re.DOTALL)

# None of the current workspace members declares anyhow, including dev/target
# declarations. The root workspace dependency alone does not count as a use.
ANYHOW_LIBRARY_ALLOWLIST: frozenset[str] = frozenset()
_RESTRICTED_ROOTS = ("kiana-protocol", "kiana-sdk")
_RESTRICTED_DEPENDENCIES = frozenset(
    {"kiana-coding-agent", "kiana-session", "kiana-ai", "kiana-tools"}
)
_TUI_CRATES = frozenset({"kiana-selectors", "kiana-tui"})
_TEST_SUPPORT_CRATE = "kiana-test-support"
_HOST_FORBIDDEN = _TUI_CRATES | {"kiana-coding-agent"}
_HOST_FEATURE_DEPS = frozenset(
    {
        "kiana-ext-api", "kiana-tools", "kiana-resources", "kiana-extensions",
        "kiana-session", "kiana-server",
    }
)
_DEPENDENCY_KINDS = ("dependencies", "build-dependencies", "dev-dependencies")
_FORMAT_JS_NUMBER_PATH = "crates/kiana-json/src/js_num.rs"

_TOP_LEVEL_DOCS = (
    "AGENTS.md",
    "CLAUDE.md",
    "README.md",
    "docs/wiki/reference/ARCHITECTURE.md",
    "docs/wiki/maintainer/onboarding.md",
    "docs/wiki/reference/ARCHITECTURE_OVERVIEW.md",
    "docs/wiki/14-glossary.md",
    "docs/wiki/maintainer/code-reading-guide.md",
)
_AUXILIARY_BINARIES = frozenset({"kiana-settings-schema", "memory_test_helper"})
_HISTORICAL_DOC_LINE = re.compile(r"骨架期|2026-1[01]-|统计时点|历史")
_CRATE_COUNT = re.compile(
    r"(?<![\d.])(?P<count>\d+)\s*个\s*(?:(?:workspace|rust)\s+)?crates?\b", re.IGNORECASE
)
_CHINESE_COUNT = "[一二两三四五六七八九]?十[一二三四五六七八九]?|[一二两三四五六七八九]"
_BINARY_COUNT = re.compile(
    rf"(?<![\d.])(?P<count>\d+|{_CHINESE_COUNT})\s*个\s*"
    r"(?:(?P<core>核心)\s*(?:可执行(?:二进制)?|二进制)(?:目标)?"
    r"|(?:可执行(?:二进制)?|二进制)目标)"
)
_CHINESE_NUMBERS = "零一二三四五六七八九"


@dataclass(frozen=True)
class WorkspaceMember:
    name: str
    manifest_path: str
    regular_dependencies: frozenset[str]
    normal_dependencies: frozenset[str]
    has_anyhow: bool
    has_library: bool
    binaries: frozenset[str]
    dependencies: tuple[DependencyEdge, ...]
    features: dict[str, frozenset[str]]


@dataclass(frozen=True)
class CargoDependency:
    name: str
    path: str | None
    inherited: bool
    optional: bool
    default_features: bool | None
    features: frozenset[str]


@dataclass(frozen=True)
class DependencyEdge:
    alias: str
    name: str
    internal: str | None
    kind: str
    optional: bool
    default_features: bool
    explicit_default: bool | None
    features: frozenset[str]


def _toml_fragments(source: str, separator: str = "\n") -> Iterator[str]:
    start = depth = 0
    fragments = []
    for match in _TOML_TOKEN.finditer(source):
        token = match[0]
        if match.lastgroup == "comment":
            fragments.append(source[start : match.start()])
            start = match.end()
        elif token in ("[", "{"):
            depth += 1
        elif token in ("]", "}"):
            depth -= 1
        elif token == separator and depth == 0:
            fragments.append(source[start : match.start()])
            yield "".join(fragments).strip()
            fragments.clear()
            start = match.end()
    yield ("".join(fragments) + source[start:]).strip()


def _toml_string(raw: str) -> str:
    if raw.startswith("'"):
        return raw[1:-1]
    return json.loads(raw) if raw.startswith('"') else raw


def _toml_strings(raw: str) -> frozenset[str]:
    return frozenset(_toml_string(match[0]) for match in _TOML_STRINGS.finditer(raw))


def _toml_key(raw: str) -> tuple[str, ...]:
    return tuple(_toml_string(match[0]) for match in re.finditer(_TOML_KEY, raw))


def _toml_fields(fragments: Iterable[str]) -> dict[tuple[str, ...], str]:
    fields = {}
    for fragment in fragments:
        if match := _TOML_ASSIGNMENT.fullmatch(fragment):
            fields[_toml_key(match[1])] = match[2]
    return fields


ManifestTables = list[tuple[tuple[str, ...], dict[tuple[str, ...], str]]]


def _manifest_tables(path: Path) -> ManifestTables:
    tables = []
    section: tuple[str, ...] = ()
    fields: list[str] = []
    for fragment in _toml_fragments(path.read_text(encoding="utf-8")):
        if match := _TOML_HEADER.fullmatch(fragment):
            tables.append((section, _toml_fields(fields)))
            section = _toml_key(match[1])
            fields.clear()
        else:
            fields.append(fragment)
    tables.append((section, _toml_fields(fields)))
    return tables


def _manifest_fields(tables: ManifestTables, prefix: tuple[str, ...]) -> dict[tuple[str, ...], str]:
    fields = {}
    for section, assignments in tables:
        for key, value in assignments.items():
            qualified = section + key
            if qualified[: len(prefix)] == prefix:
                fields[qualified[len(prefix) :]] = value
    return fields


def _dependency_entries(
    tables: ManifestTables, prefix: tuple[str, ...]
) -> dict[str, CargoDependency]:
    entries: dict[str, dict[tuple[str, ...], str]] = {}
    for key, value in _manifest_fields(tables, prefix).items():
        if not key:
            continue
        attrs = entries.setdefault(key[0], {})
        if len(key) > 1:
            attrs[key[1:]] = value
        elif value.startswith("{"):
            attrs.update(_toml_fields(_toml_fragments(value[1:-1], ",")))
    def default_features(attrs: dict[tuple[str, ...], str]) -> bool | None:
        value = attrs.get(("default-features",), attrs.get(("default_features",)))
        return None if value is None else value != "false"

    return {
        alias: CargoDependency(
            _toml_string(attrs.get(("package",), alias)),
            _toml_string(attrs[("path",)]) if ("path",) in attrs else None,
            attrs.get(("workspace",)) == "true",
            attrs.get(("optional",)) == "true",
            default_features(attrs),
            _toml_strings(attrs.get(("features",), "[]")),
        )
        for alias, attrs in entries.items()
    }


def _target_dependencies(tables: ManifestTables, kind: str) -> Iterator[tuple[str, CargoDependency]]:
    prefixes = {
        qualified[:3]
        for section, fields in tables
        for key in fields
        if (qualified := section + key)[:1] == ("target",)
        and qualified[2:3] == (kind,)
    }
    for prefix in sorted(prefixes):
        yield from _dependency_entries(tables, prefix).items()


def _workspace_dirs(root: Path, tables: ManifestTables) -> list[Path]:
    workspace = _manifest_fields(tables, ("workspace",))
    if ("members",) not in workspace:
        raise ValueError("Cargo.toml: missing workspace.members")

    def expand(key: str) -> set[Path]:
        dirs = set()
        for match in _TOML_STRINGS.finditer(workspace.get((key,), "[]")):
            pattern = _toml_string(match[0])
            if any(char in pattern for char in "*?["):
                dirs.update(path for path in root.glob(pattern) if (path / "Cargo.toml").is_file())
            else:
                dirs.add(root / pattern)
        return {path.resolve() for path in dirs}

    return sorted(expand("members") - expand("exclude"))


def _binary_targets(
    directory: Path, name: str, package: dict[tuple[str, ...], str], tables: ManifestTables
) -> frozenset[str]:
    explicit = {}
    for section, fields in tables:
        if section == ("bin",):
            if ("name",) not in fields:
                raise ValueError(f"{directory / 'Cargo.toml'}: missing bin.name")
            bin_name = _toml_string(fields[("name",)])
            path = _toml_string(fields.get(("path",), ""))
            explicit[bin_name] = (directory / path).resolve() if path else None
    binaries = set(explicit)
    if package.get(("autobins",)) == "false":
        return frozenset(binaries)

    src = directory / "src"
    candidates = [(name, src / "main.rs")]
    candidates.extend((path.stem, path) for path in (src / "bin").glob("*.rs"))
    candidates.extend((path.parent.name, path) for path in (src / "bin").glob("*/main.rs"))
    used_paths = set(explicit.values())
    binaries.update(
        bin_name for bin_name, path in candidates if path.is_file() and path.resolve() not in used_paths
    )
    return frozenset(binaries)


def read_workspace(root: Path) -> list[WorkspaceMember]:
    root = root.resolve()
    root_tables = _manifest_tables(root / "Cargo.toml")
    inherited = _dependency_entries(root_tables, ("workspace", "dependencies"))
    manifests = {
        directory: _manifest_tables(directory / "Cargo.toml")
        for directory in _workspace_dirs(root, root_tables)
    }
    packages = {directory: _manifest_fields(tables, ("package",)) for directory, tables in manifests.items()}
    names = {}
    for directory, package in packages.items():
        if ("name",) not in package:
            raise ValueError(f"{directory.relative_to(root)}/Cargo.toml: missing package.name")
        names[directory] = _toml_string(package[("name",)])

    def resolve(
        directory: Path, kind: str, alias: str, spec: CargoDependency
    ) -> DependencyEdge:
        shared = inherited.get(alias) if spec.inherited else None
        package = shared or spec
        base = root if shared else directory
        internal = names.get((base / package.path).resolve()) if package.path else None
        return DependencyEdge(
            alias, package.name, internal, kind, spec.optional,
            package.default_features is not False or spec.default_features is True,
            spec.default_features, package.features | spec.features,
        )

    members = []
    for directory, tables in manifests.items():
        regular = tuple(
            resolve(directory, "dependencies", alias, spec)
            for alias, spec in _dependency_entries(tables, ("dependencies",)).items()
        )
        normal = regular + tuple(
            resolve(directory, "dependencies", alias, spec)
            for alias, spec in _target_dependencies(tables, "dependencies")
        )
        dependencies = normal + tuple(
            resolve(directory, kind, alias, spec)
            for kind in _DEPENDENCY_KINDS[1:]
            for alias, spec in (
                *_dependency_entries(tables, (kind,)).items(), *_target_dependencies(tables, kind)
            )
        )
        package = packages[directory]
        binaries = _binary_targets(directory, names[directory], package, tables)
        has_library = any(section == ("lib",) for section, _ in tables) or (
            package.get(("autolib",)) != "false" and (directory / "src/lib.rs").is_file()
        )
        members.append(
            WorkspaceMember(
                names[directory],
                (directory / "Cargo.toml").relative_to(root).as_posix(),
                frozenset(edge.internal for edge in regular if edge.internal is not None),
                frozenset(edge.internal for edge in normal if edge.internal is not None),
                any(edge.name == "anyhow" for edge in normal),
                has_library,
                binaries,
                dependencies,
                {key[0]: _toml_strings(value)
                 for key, value in _manifest_fields(tables, ("features",)).items()
                 if len(key) == 1},
            )
        )
    return members


def rust_path_value(literal: str) -> str:
    if literal.startswith("r"):
        prefix, _, rest = literal.partition('"')
        return rest[:-len(prefix)]

    escapes = {"n": "\n", "r": "\r", "t": "\t", "0": "\0"}

    def unescape(match: re.Match[str]) -> str:
        value = match[0][1:]
        if value.startswith("\n"):
            return ""
        if value.startswith("x"):
            return chr(int(value[1:], 16))
        if value.startswith("u{"):
            return chr(int(value[2:-1].replace("_", ""), 16))
        return escapes.get(value, value)

    return RUST_PATH_ESCAPE.sub(unescape, literal[1:-1])


def rust_path_spans(code: str, start: int) -> Iterator[tuple[int, int]]:
    if match := RUST_PATH_ATTRIBUTE.match(code, start):
        yield match.span("value")
    elif match := RUST_CFG_ATTRIBUTE.match(code, start):
        depth = 0
        for token in RUST_CFG_DELIMITER.finditer(code, match.end()):
            if token[0] in "([{":
                depth += 1
            elif token[0] in ")]}":
                if depth == 0:
                    break
                depth -= 1
            elif depth == 0:
                # cfg_attr's first argument is the condition. At a top-level comma
                # the next argument is an attribute, which can itself be cfg_attr.
                yield from rust_path_spans(code, token.end())


def rust_path_literals(source: RustFile, start: int) -> Iterator[str]:
    for value_start, value_end in rust_path_spans(source.code, start):
        for begin, finish in source.lexed.strings.items():
            if value_start <= begin < finish <= value_end:
                yield source.source[begin:finish]
                break


def check_module_paths(source: RustFile) -> Iterator[str]:
    if "path" not in source.source or not re.search(r"\bpath\s*=", source.code):
        return

    # Rust resolves paths in inline modules below the inline module directory.
    path = source.root / source.path
    owner = source.root.joinpath(*Path(source.path).parts[:2])
    owner_path = owner.resolve()
    relative = path.relative_to(source.root).parts[2:]
    is_module_root = (
        path.name in {"lib.rs", "main.rs", "mod.rs", "build.rs"}
        or (len(relative) == 2 and relative[0] in {"benches", "examples", "tests"})
        or (len(relative) == 3 and relative[:2] == ("src", "bin"))
    )
    inline_base = path.parent if is_module_root else path.with_suffix("")
    scopes: list[Path | None] = [None]
    pending = None
    for token in RUST_MODULE_SCOPE.finditer(source.code):
        if token["attribute"]:
            for literal in rust_path_literals(source, token.end()):
                target = rust_path_value(literal)
                pending = (scopes[-1] or path.parent) / target.replace("\\", "/")
                windows_drive = PureWindowsPath(target).drive and not Path(target).is_absolute()
                if windows_drive or not pending.resolve().is_relative_to(owner_path):
                    yield (
                        f"{source.path}:{source.line_number(token.start())}: "
                        f"#[path] {literal} escapes its owning crate ({owner.relative_to(source.root)})"
                    )
        elif token["body"] == "{":
            scopes.append(pending or (scopes[-1] or inline_base) / token["module"])
            pending = None
        elif token[0] == "{":
            scopes.append(scopes[-1])
            pending = None
        elif token[0] == "}" and len(scopes) > 1:
            scopes.pop()
            pending = None
        else:
            pending = None


def _forbidden_paths(
    graph: dict[str, frozenset[str]], start: str, forbidden: frozenset[str]
) -> Iterator[str]:
    paths: list[tuple[str, ...]] = [(start,)]
    seen = {start}
    for path in paths:
        for dependency in sorted(graph.get(path[-1], frozenset()) - seen):
            seen.add(dependency)
            next_path = (*path, dependency)
            paths.append(next_path)
            if dependency in forbidden:
                yield "forbidden transitive dependency: " + " -> ".join(next_path)


def _enabled_dependencies(
    member: WorkspaceMember, requested: set[str], include_dev: bool
) -> Iterator[tuple[DependencyEdge, set[str]]]:
    features = set(requested)
    pending = sorted(requested)
    for feature in pending:
        added = member.features.get(feature, frozenset()) - features
        pending.extend(sorted(added))
        features.update(added)

    # dep:alias references suppress Cargo's generated feature of the same name.
    explicit = {
        token[4:]
        for values in member.features.values()
        for token in values
        if token.startswith("dep:")
    }
    for edge in member.dependencies:
        if edge.kind == "dev-dependencies" and not include_dev:
            continue
        alias = edge.alias
        forwarded = {token.split("/", 1)[1] for token in features if token.startswith(alias + "/")}
        enabled = (
            not edge.optional
            or bool(forwarded)
            or "dep:" + alias in features
            or (alias in features and alias not in explicit and alias not in member.features)
        )
        if enabled:
            forwarded.update(
                token.split("/", 1)[1] for token in features if token.startswith(alias + "?/")
            )
            selected = forwarded | edge.features
            if edge.default_features:
                selected.add("default")
            yield edge, selected


def _default_dependency_graph(
    members: dict[str, WorkspaceMember], start: str
) -> dict[str, frozenset[str]]:
    # Consider all target-specific edges so a desktop-only regression is also visible on Linux.
    # Repeat when multiple parents enable features of the same dependency.
    requested = {start: {"default"}}
    graph = {}
    changed = True
    while changed:
        changed = False
        for name, features in list(requested.items()):
            dependencies = set()
            for edge, selected in _enabled_dependencies(members[name], features, name == start):
                dependencies.add(edge.internal or edge.name)
                if edge.internal is None:
                    continue
                if edge.internal not in requested:
                    requested[edge.internal] = set()
                    changed = True
                previous = requested[edge.internal]
                if selected - previous:
                    previous.update(selected)
                    changed = True
            graph[name] = frozenset(dependencies)
    return graph


def _headless_boundaries(members: dict[str, WorkspaceMember]) -> Iterator[str]:
    for name in ("kiana-core", "kiana-config"):
        graph = {
            member.name: frozenset(
                edge.internal or edge.name for edge in member.dependencies
                if edge.kind != "dev-dependencies" or member.name == name
            )
            for member in members.values()
        }
        yield from _forbidden_paths(graph, name, _TUI_CRATES)

    if (host := members.get("kiana-host")) is None:
        return
    for edge in host.dependencies:
        name = edge.internal or edge.name
        if name in _HOST_FORBIDDEN:
            yield f"{host.manifest_path}: forbidden direct dependency: {host.name} -> {name}"
        if name in _HOST_FEATURE_DEPS and (
            edge.explicit_default is not False or edge.default_features or "tui" in edge.features
        ):
            yield f"{host.manifest_path}: {edge.alias} must set default-features = false and omit tui"
    yield from _forbidden_paths(_default_dependency_graph(members, host.name), host.name, _HOST_FORBIDDEN)


def _test_support_dependency_errors(members: list[WorkspaceMember]) -> Iterator[str]:
    for member in members:
        for edge in member.dependencies:
            if edge.internal == _TEST_SUPPORT_CRATE and edge.kind != "dev-dependencies":
                yield (
                    f"{member.manifest_path}: {member.name} 只能被 dev-dependencies 引用 "
                    f"{_TEST_SUPPORT_CRATE}（现在写在 {edge.kind}）"
                )
    graph = {
        member.name: frozenset(
            edge.internal or edge.name
            for edge in member.dependencies
            if edge.kind != "dev-dependencies"
        )
        for member in members
    }
    for start in sorted(graph):
        for path in _forbidden_paths(graph, start, frozenset({_TEST_SUPPORT_CRATE})):
            yield f"{path}（{_TEST_SUPPORT_CRATE} 只能被 dev-dependencies 引用）"


def check_dag(root: Path, files: list[RustFile]) -> dict:
    members = read_workspace(root)
    errors = []
    try:
        graph = {member.name: sorted(member.regular_dependencies) for member in members}
        tuple(TopologicalSorter(graph).static_order())
    except CycleError as error:
        errors.append("workspace dependency cycle: " + " -> ".join(error.args[1]))

    graph = {member.name: member.normal_dependencies for member in members}
    for member in members:
        bin_only = bool(member.binaries) and not member.has_library
        if not bin_only and member.has_anyhow and member.name not in ANYHOW_LIBRARY_ALLOWLIST:
            errors.append(f"{member.manifest_path}: library crate {member.name} depends on anyhow")
    for start in _RESTRICTED_ROOTS:
        errors.extend(_forbidden_paths(graph, start, _RESTRICTED_DEPENDENCIES))
    errors.extend(_headless_boundaries({member.name: member for member in members}))
    errors.extend(_test_support_dependency_errors(members))

    for source in files:
        errors.extend(check_module_paths(source))
        if source.path == _FORMAT_JS_NUMBER_PATH or "format_js_number" not in source.source:
            continue
        for match in re.finditer(r"\bfn\s+(?:r#)?format_js_number\b", source.code):
            errors.append(
                f"{source.path}:{source.line_number(match.start())}: "
                f"format_js_number must be defined only in {_FORMAT_JS_NUMBER_PATH}"
            )
    return result(errors, workspace_crates=len(members))


def _binary_doc_number(raw: str) -> int:
    if raw.isdecimal():
        return int(raw)
    raw = raw.replace("两", "二")
    if "十" not in raw:
        return _CHINESE_NUMBERS.index(raw)
    tens, _, ones = raw.partition("十")
    return 10 * (_CHINESE_NUMBERS.index(tens) if tens else 1) + (
        _CHINESE_NUMBERS.index(ones) if ones else 0
    )


def _crate_subset(line: str, match: re.Match[str]) -> bool:
    # Architecture notes also count the crates involved in one upstream
    # package, one compile experiment, or one set of milestone results.
    prefix = line[: match.start()]
    return bool(re.search(r"`packages/[^`]+`|`cargo check -p\s|Rust\s*侧把它拆成\s*$", prefix)
                or re.match(r"\s*的\s*`src/\x60\s*中", line[match.end():]))


def _layer_errors(root: Path, members: list[WorkspaceMember]) -> Iterator[str]:
    graph = {member.name: member.regular_dependencies for member in members}
    layers = {}
    try:
        for name in TopologicalSorter(graph).static_order():
            layers[name] = max((layers[d] + 1 for d in graph[name]), default=0)
    except CycleError:
        yield "cannot verify documented layers of a cyclic workspace"
        return
    for relative in ("docs/wiki/reference/ARCHITECTURE.md", "docs/wiki/reference/ARCHITECTURE_OVERVIEW.md"):
        path = root / relative
        if not path.is_file():
            continue
        seen = set()
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            row = re.match(r"^L(\d+)\s+(kiana-.*)", line)
            if not row:
                continue
            for name in re.findall(r"\bkiana-[\w-]+", row[2]):
                if name in seen or layers.get(name) != int(row[1]):
                    yield f"{relative}:{number}: {name} must appear once at layer {layers.get(name)}"
                seen.add(name)
        if seen:
            for name in sorted(layers.keys() - seen):
                yield f"{relative}: missing layer for {name}"


def _guide_lines(path: Path) -> Iterator[tuple[int, str]]:
    """Keep real source line numbers while skipping fenced examples."""
    fence = None
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if marker := re.match(r"^\s*(```+|~~~+)", line):
            if fence is None:
                fence = marker[1]
            elif marker[1].startswith(fence):
                fence = None
            continue
        if not fence:
            yield number, line


def guide_anchors(path: Path) -> set[str]:
    """Support the ATX headings and explicit HTML anchors used by the Wiki."""
    anchors: set[str] = set()
    for _, line in _guide_lines(path):
        anchors.update(re.findall(r"""<[^>]+\s(?:id|name)=["']([^"']+)["']""", line))
        heading = re.match(r"^ {0,3}#{1,6}\s+(.+)", line)
        if not heading:
            continue
        title = re.sub(r"\[([^\]]+)\]\([^)]+\)", r"\1", heading[1])
        slug = re.sub(r"[^\w -]", "", title.lower()).strip().replace(" ", "-")
        candidate = slug
        suffix = 0
        while candidate in anchors:
            suffix += 1
            candidate = f"{slug}-{suffix}"
        anchors.add(candidate)
    return anchors


def guide_links(path: Path) -> Iterator[tuple[int, str]]:
    """Yield Markdown destinations outside fenced examples and inline code."""
    for number, line in _guide_lines(path):
        for target in re.findall(r"\]\(([^\s)]+)", re.sub(r"`[^`]*`", "", line)):
            yield number, target


def _guide_link_errors(root: Path) -> Iterator[str]:
    """Check local Markdown links in user entry points and the Wiki, entirely offline."""
    pages = sorted((root / "docs/wiki").rglob("*.md"))
    pages.extend(root / name for name in (
        "README.md", "CHANGELOG.md", "AGENTS.md", "CLAUDE.md", "SECURITY.md",
        "desktop/README.md", "sdks/python/README.md", "sdks/typescript/README.md",
    ))
    anchors: dict[Path, set[str]] = {}
    root_dir = root.resolve()
    for path in pages:
        if not path.is_file():
            continue
        for number, target in guide_links(path):
            if target.startswith("/") or ":" in target:
                continue
            url, _, fragment = target.partition("#")
            filename = unquote(url.partition("?")[0])
            linked = ((path.parent / filename) if filename else path).resolve()
            location = f"{path.relative_to(root)}:{number}"
            if not linked.is_relative_to(root_dir) or not linked.exists():
                yield f"{location}: missing local link {target}"
            elif fragment and linked.suffix.lower() == ".md" and linked.is_file():
                if linked not in anchors:
                    anchors[linked] = guide_anchors(linked)
                if unquote(fragment) not in anchors[linked]:
                    yield f"{location}: missing local heading {target}"


def check_docs(root: Path) -> list[str]:
    members = read_workspace(root)
    binary_count = sum(len(member.binaries) for member in members)
    core_binary_count = sum(len(member.binaries - _AUXILIARY_BINARIES) for member in members)
    errors = [*_layer_errors(root, members), *_guide_link_errors(root)]
    for relative in _TOP_LEVEL_DOCS:
        path = root / relative
        if not path.is_file():
            continue
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if _HISTORICAL_DOC_LINE.search(line):
                continue
            for match in _CRATE_COUNT.finditer(line):
                if int(match["count"]) != len(members) and not _crate_subset(line, match):
                    errors.append(f"{relative}:{number}: {match[0]} disagrees with {len(members)} workspace crates")
            for match in _BINARY_COUNT.finditer(line):
                expected = core_binary_count if match["core"] else binary_count
                if _binary_doc_number(match["count"]) != expected:
                    kind = "core binary targets" if match["core"] else "binary targets"
                    errors.append(f"{relative}:{number}: {match[0]} disagrees with {expected} workspace {kind}")
    return errors


def result(errors: list[str], **counts: int | dict[str, int]) -> dict:
    return {"ok": not errors, "errors": errors, **counts}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--json", action="store_true", help="print a JSON result")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--init-ratchet", dest="mode", action="store_const", const="init")
    mode.add_argument("--update-ratchet", dest="mode", action="store_const", const="update")
    parser.add_argument("--init-test-ratchet", dest="test_mode", action="store_const", const="init")
    names = ("ratchet", "dag", "serde", "docs", "hygiene", "test_length")
    for name in names:
        parser.add_argument(f"--check-{name.replace('_', '-')}", dest="checks", action="append_const", const=name)
    args = parser.parse_args()
    root = args.root.resolve()
    if not root.is_dir():
        parser.error(f"--root is not a directory: {root}")

    selected = set(args.checks or (() if args.mode or args.test_mode else names))
    if args.mode:
        selected.add("ratchet")
    if args.test_mode:
        selected.add("test_length")
    source_patterns = ("crates/*/src/**/*.rs", "desktop/**/src/**/*.rs")
    src = rust_files(root, source_patterns) if selected & {"hygiene", "ratchet", "serde"} else []
    test_files = rust_files(root, TEST_PATTERNS) if "test_length" in selected else []
    checks = {
        "ratchet": lambda: check_ratchet_and_result_strings(root, src, args.mode),
        "dag": lambda: check_dag(root, rust_files(root, (
            "crates/*/**/*.rs", "desktop/**/*.rs",
        ))),
        "serde": lambda: result(check_serde(src), scanned_files=len(src)),
        "docs": lambda: result(check_docs(root)),
        "hygiene": lambda: result(check_hygiene(root, src), scanned_files=len(src)),
        "test_length": lambda: check_test_length(root, test_files, args.test_mode),
    }
    results = {}
    for name, run in checks.items():
        if name in selected:
            try:
                results[name] = run()
            except (OSError, ValueError) as error:
                results[name] = result([str(error)])

    ok = all(item["ok"] for item in results.values())
    if args.json:
        print(json.dumps({"ok": ok, "checks": results}, indent=2, ensure_ascii=False))
    else:
        for name, item in results.items():
            status = "PASS" if item["ok"] else "FAIL"
            counts = ", ".join(f"{key}={count}" for key, count in item.items() if type(count) is int)
            print(f"[{status}] {name}" + (f" ({counts})" if counts else ""))
            for error in item["errors"]:
                print(f"  {error}")
        passed = sum(item["ok"] for item in results.values())
        print(f"Architecture checks: {'PASS' if ok else 'FAIL'} ({passed}/{len(results)})")
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
