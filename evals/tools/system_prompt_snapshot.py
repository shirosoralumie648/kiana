"""Snapshot the default Kiana system prompts assembled from source files.

The snapshot is a deterministic, offline view of the prompt text built from
Rust templates, clarification policy, PMP skills and output-language rules.
`--write` refreshes it; `--check` fails when a prompt source file or the
assembled text no longer matches the committed snapshot.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_SNAPSHOT = Path("evals/suites/system-prompt/snapshots/system-prompt.json")
DYNAMIC_BOUNDARY = "<!-- KIANA_SYSTEM_PROMPT_DYNAMIC_BOUNDARY -->"

SOURCE_FILES = (
    "crates/kiana-resources/src/system_prompt.rs",
    "crates/kiana-resources/src/system_prompt/templates.rs",
    "crates/kiana-resources/src/system_prompt/layered.rs",
    "crates/kiana-resources/src/system_prompt/clarification.rs",
    "crates/kiana-resources/src/system_prompt/clarification.txt",
    "crates/kiana-resources/src/system_prompt/pmp.rs",
    "crates/kiana-core/src/locale/output_language.rs",
    "crates/kiana-ai/src/utils/text.rs",
)

TEMPLATE_NAMES = (
    "TRUTH_AND_COCKPIT",
    "SAFETY_AND_BOUNDARIES",
    "AGENT_PRECISION",
    "PERSONAL_FOCUS",
    "PERSONAL_DESK",
    "WORK_MASTER_PM",
    "WORK_SUB_PM",
    "INDEPENDENT_VERIFIER",
)

# Role key -> (snapshot prefix, template constant, include docs, has PMP rules, ordered applies)
ROLES = (
    ("agent_precision", "AGENT_PRECISION", True, False, True),
    ("work_master_pm", "WORK_MASTER_PM", True, True, True),
    ("work_sub_pm", "WORK_SUB_PM", False, True, True),
    ("independent_verifier", "INDEPENDENT_VERIFIER", False, False, False),
    ("personal_desk", "PERSONAL_DESK", False, False, True),
    ("personal_focus", "PERSONAL_FOCUS", False, False, True),
)


def _sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _rust_unescape(raw: str) -> str:
    """Decode a Rust string literal body, including line continuations."""
    # A backslash at end of line removes the newline and leading whitespace.
    raw = re.sub(r"\\\r?\n[ \t]*", "", raw)
    out = []
    index = 0
    escapes = {
        "n": "\n",
        "r": "\r",
        "t": "\t",
        "0": "\0",
        "\\": "\\",
        '"': '"',
        "'": "'",
    }
    while index < len(raw):
        char = raw[index]
        if char != "\\":
            out.append(char)
            index += 1
            continue
        if index + 1 >= len(raw):
            raise ValueError("trailing backslash in Rust string literal")
        nxt = raw[index + 1]
        if nxt in escapes:
            out.append(escapes[nxt])
            index += 2
        elif nxt == "x" and index + 3 < len(raw):
            out.append(chr(int(raw[index + 2 : index + 4], 16)))
            index += 4
        elif nxt == "u" and index + 2 < len(raw) and raw[index + 2] == "{":
            end = raw.index("}", index + 3)
            out.append(chr(int(raw[index + 3 : end], 16)))
            index = end + 1
        else:
            out.append(nxt)
            index += 2
    return "".join(out)


def rust_const_string(text: str, name: str) -> str:
    pattern = re.compile(
        r'const\s+' + re.escape(name) + r'\s*:\s*&str\s*=\s*"((?:\\.|[^"\\])*)"\s*;',
        re.DOTALL,
    )
    match = pattern.search(text)
    if match is None:
        raise ValueError(f"missing Rust string constant: {name}")
    return _rust_unescape(match.group(1))


def _desk_labels(source: str, method: str) -> dict[str, str]:
    body = re.search(
        rf"\bfn\s+{method}\(self\)[^{{]+\{{\s*match\s+self\s*\{{(.*?)\n\s*\}}",
        source, re.DOTALL,
    )
    if body is None:
        raise ValueError(f"missing PMP skill method: {method}")
    pairs = re.findall(r'(\w+)\s*=>\s*"((?:\\.|[^"\\])*)"', body.group(1))
    return {skill: _rust_unescape(label) for skill, label in pairs}


def _parse_pmp(root: Path) -> tuple[str, str]:
    base = root / "crates/kiana-resources/src/system_prompt"
    pmp_source = (base / "pmp.rs").read_text(encoding="utf-8")
    order_match = re.search(r"ALL\s*:\s*&\[Skill\]\s*=\s*&\[(.*?)\];", pmp_source, re.DOTALL)
    if order_match is None:
        raise ValueError("missing pmp::ALL skill order")
    order = re.findall(r"\b([A-Z][A-Za-z]+)\b", order_match.group(1))
    paths = dict(re.findall(r'(\w+)\s*=>\s*include_str!\("([^"]+)"\)', pmp_source))
    titles = _desk_labels(pmp_source, "title")
    hints = _desk_labels(pmp_source, "desk_hint")
    layered = (base / "layered.rs").read_text(encoding="utf-8")
    intro = rust_const_string(layered, "DESK_DIRECTORY_INTRO")
    directory = []
    rules = []
    for variant in order:
        if variant not in titles or variant not in hints:
            raise ValueError(f"missing desk skill label for {variant}")
        directory.append(f"{titles[variant]} {hints[variant]}")
        if variant not in paths:
            raise ValueError(f"missing PMP skill path for {variant}")
        source = (base / paths[variant]).read_text(encoding="utf-8")
        name = ""
        for line in source.splitlines()[1:]:
            if line == "---":
                break
            if line.startswith("name:"):
                name = line.split(":", 1)[1].strip()
        if not name:
            raise ValueError(f"missing PMP skill name for {variant}")
        if "\n---\n" not in source:
            raise ValueError(f"missing PMP frontmatter separator for {variant}")
        body = source.split("\n---\n", 1)[1].strip()
        rule = ""
        for line in body.splitlines():
            stripped = line.strip()
            if stripped and not stripped.startswith("#"):
                rule = stripped
                break
        if not rule:
            raise ValueError(f"missing PMP skill rule for {variant}")
        rules.append(f"[{name}] {rule}")
    return "\n".join(rules), "\n".join([intro, *directory])


def _source_files(root: Path) -> dict[str, str]:
    paths = {rel for rel in SOURCE_FILES if (root / rel).is_file()}
    prompt_dir = root / "crates/kiana-resources/src/system_prompt"
    if prompt_dir.is_dir():
        for path in sorted(prompt_dir.rglob("*")):
            if path.is_file():
                paths.add(path.relative_to(root).as_posix())
    return {rel: _sha256((root / rel).read_bytes()) for rel in sorted(paths)}


def _ordered_contract(role: str, contract: str, ordered_text: str) -> str:
    if not ordered_text:
        return contract
    if role == "agent_precision":
        body = "\n".join(
            line
            for line in contract.splitlines()
            if not line.startswith("- Ask at most one concise clarifying question")
        )
    else:
        body = contract
    return f"{body}\n{ordered_text}"


def _build_rules(selected_tools: list[str]) -> str:
    rules: list[str] = []
    if "bash" in selected_tools:
        operations = []
        if "ls" not in selected_tools:
            operations.append("listing files")
        if "grep" not in selected_tools:
            operations.append("searching file contents")
        if "find" not in selected_tools:
            operations.append("finding files")
        if operations:
            if len(operations) == 1:
                joined = operations[0]
            elif len(operations) == 2:
                joined = f"{operations[0]} and {operations[1]}"
            else:
                joined = f"{operations[0]}, {operations[1]} and {operations[2]}"
            rules.append(f"Use bash for file operations like {joined}")
    rules.append("Be concise in your responses")
    rules.append("Show file paths clearly when working with files")
    return "\n".join(f"- {rule}" for rule in rules)


def _render(role: str, template: str, include_docs: bool,
            ordered_text: str, truth: str, docs: str, appendix: str,
            language_rule: str, ordered: bool) -> str:
    contract = template
    if ordered:
        contract = _ordered_contract(role, template, ordered_text)
    instructions = f"{contract}\n\n{appendix}" if appendix else contract
    selected_tools = ["read", "bash", "edit", "write"] if role == "agent_precision" else []
    tools_text = "\n".join(f"- {name}" for name in selected_tools) or "(none)"
    rules_text = _build_rules(selected_tools)

    sections: list[tuple[str, str, bool]] = [
        ("mode_contract", instructions, True),
        ("truth_and_cockpit", truth, True),
        ("tools", tools_text, True),
        ("rules", rules_text, True),
    ]
    if include_docs:
        sections.append(("docs", docs, True))
    sections.append((DYNAMIC_BOUNDARY, DYNAMIC_BOUNDARY, False))
    sections.append(("output_language", language_rule, True))
    sections.append(("cwd", "", True))

    parts: list[str] = []
    for name, value, wrap in sections:
        text = f"<{name}>\n{value}\n</{name}>" if wrap else value
        if text:
            parts.append(text)
    return "\n\n".join(parts)


def build_snapshot(root: Path = REPO_ROOT) -> dict:
    root = Path(root)
    templates_source = (root / "crates/kiana-resources/src/system_prompt/templates.rs").read_text(encoding="utf-8")
    constants = {name: rust_const_string(templates_source, name) for name in TEMPLATE_NAMES}
    system_prompt_source = (root / "crates/kiana-resources/src/system_prompt.rs").read_text(encoding="utf-8")
    default_docs = rust_const_string(system_prompt_source, "DEFAULT_DOCS")
    language_source = (root / "crates/kiana-core/src/locale/output_language.rs").read_text(encoding="utf-8")
    preserve = rust_const_string(language_source, "PRESERVE_OUTPUT_LITERALS")
    auto_match = re.search(
        r'Self::Auto\s*=>\s*\{\s*"((?:\\.|[^"\\])*)"\s*\.to_string\(\)',
        language_source,
        re.DOTALL,
    )
    if auto_match is None:
        raise ValueError("missing Auto output-language rule")
    auto_rule = _rust_unescape(auto_match.group(1))
    language_rule = f"{auto_rule} {preserve}"
    ordered_text = (root / "crates/kiana-resources/src/system_prompt/clarification.txt").read_text(encoding="utf-8").strip()
    pmp_rules, desk_directory = _parse_pmp(root)
    truth = constants["TRUTH_AND_COCKPIT"] + "\n\n" + constants["SAFETY_AND_BOUNDARIES"]

    variants: dict[str, str] = {}
    for role, template_name, include_docs, has_pmp, ordered_applies in ROLES:
        appendix = pmp_rules if has_pmp else ""
        if role == "personal_desk":
            appendix = desk_directory
        variants[role] = _render(
            role, constants[template_name], include_docs,
            ordered_text, truth, default_docs,
            appendix, language_rule, ordered=False,
        )
        if ordered_applies:
            variants[f"{role}_ordered"] = _render(
                role, constants[template_name], include_docs,
                ordered_text, truth, default_docs,
                appendix, language_rule, ordered=True,
            )
    return {
        "schema": 1,
        "suite": "system-prompt",
        "generator": "evals/tools/system_prompt_snapshot.py",
        "source_files": _source_files(root),
        "variants": variants,
    }


def canonical(snapshot: dict) -> str:
    return json.dumps(snapshot, ensure_ascii=False, indent=2) + "\n"


def diff_snapshot(expected: dict, actual: dict) -> list[str]:
    problems: list[str] = []
    expected_sources = expected.get("source_files", {})
    actual_sources = actual.get("source_files", {})
    for path in sorted(set(expected_sources) | set(actual_sources)):
        if expected_sources.get(path) != actual_sources.get(path):
            if path not in expected_sources:
                problems.append(f"source file added: {path}")
            elif path not in actual_sources:
                problems.append(f"source file missing: {path}")
            else:
                problems.append(f"source file changed: {path}")
    expected_variants = expected.get("variants", {})
    actual_variants = actual.get("variants", {})
    for name in sorted(set(expected_variants) | set(actual_variants)):
        if expected_variants.get(name) != actual_variants.get(name):
            if name not in expected_variants:
                problems.append(f"prompt variant added: {name}")
            elif name not in actual_variants:
                problems.append(f"prompt variant missing: {name}")
            else:
                problems.append(f"prompt variant changed: {name}")
    if expected.get("schema") != actual.get("schema"):
        problems.append("snapshot schema changed")
    return problems


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true", help="write the current prompt snapshot")
    mode.add_argument("--check", action="store_true", help="fail when the snapshot is stale")
    mode.add_argument("--print-variant", metavar="NAME", help="print one assembled prompt variant")
    parser.add_argument("--root", type=Path, default=REPO_ROOT, help="repository root to read prompt sources from")
    parser.add_argument("--snapshot", type=Path, help="snapshot JSON path")
    args = parser.parse_args(argv)

    root = args.root.resolve()
    snapshot_path = args.snapshot or (root / DEFAULT_SNAPSHOT)
    if not snapshot_path.is_absolute():
        snapshot_path = root / snapshot_path

    snapshot = build_snapshot(root)
    if args.print_variant:
        variants = snapshot["variants"]
        if args.print_variant not in variants:
            print("unknown variant: " + args.print_variant, file=sys.stderr)
            print("available: " + ", ".join(sorted(variants)), file=sys.stderr)
            return 2
        sys.stdout.write(variants[args.print_variant])
        return 0

    if args.write:
        snapshot_path.parent.mkdir(parents=True, exist_ok=True)
        snapshot_path.write_text(canonical(snapshot), encoding="utf-8")
        print(f"wrote {snapshot_path} ({len(snapshot['source_files'])} source files, "
              f"{len(snapshot['variants'])} prompt variants)")
        return 0

    if not snapshot_path.is_file():
        print(f"snapshot missing: {snapshot_path}", file=sys.stderr)
        return 1
    try:
        committed = json.loads(snapshot_path.read_text(encoding="utf-8"))
    except ValueError as error:
        print(f"snapshot is not valid JSON: {error}", file=sys.stderr)
        return 1
    problems = diff_snapshot(committed, snapshot)
    if problems:
        print("system prompt snapshot is stale:", file=sys.stderr)
        for problem in problems:
            print("  - " + problem, file=sys.stderr)
        print("run: python3 -B evals/tools/system_prompt_snapshot.py --write", file=sys.stderr)
        return 1
    print(f"snapshot OK: {len(snapshot['source_files'])} source files, "
          f"{len(snapshot['variants'])} prompt variants")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
