"""Compare immutable Rust acceptance evidence against hypothetical edits.

Only compile the tiny built-in fixture, once. No command from a receipt, user
input or workspace is executed. The subsequent checks read snapshots only.
"""
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

SUBJECT = "src/lib.rs"
METADATA = frozenset({"Cargo.toml", "Cargo.lock"})
FILES = {
    "Cargo.toml": '[package]\nname="receipt"\nversion="0.1.0"\nedition="2021"\n',
    "Cargo.lock": 'version = 3\n\n[[package]]\nname = "receipt"\nversion = "0.1.0"\n',
    SUBJECT: "mod service;\npub const FACTOR: u32 = 3;\n"
             "#[test] fn invoice() { assert_eq!(service::total(), 6); }\n",
    "src/service.rs": "mod rate;\npub fn total() -> u32 { rate::value() * 2 }\n",
    # The return reference forms a cycle in the symbol-use graph. rustc
    # traverses the module graph and reports each physical file once.
    "src/service/rate.rs": "pub fn value() -> u32 { crate::FACTOR }\n",
    "README.md": "Notes",
    "src/unreferenced.rs": "fn other() {}",
}
STRATEGIES = ("whole", "subject", "cone")


def digest(paths, files):
    """Bind paths, contents, additions and missing members unambiguously."""
    payload = [(path, files.get(path)) for path in sorted(set(paths))]
    return hashlib.sha256(json.dumps(payload, separators=(",", ":")).encode()).hexdigest()


@dataclass(frozen=True)
class Receipt:
    subject: str
    command: tuple[str, ...]
    dependencies: frozenset[str]
    digests: dict[str, str]
    toolchain: str
    tests: int


def _parse_dep_info(line):
    paths = frozenset(part.replace("\\", "/") for part in line.partition(": ")[2].split())
    if not paths or SUBJECT not in paths or not paths.issubset(FILES):
        raise ValueError("unexpected dep-info in fixed fixture")
    return paths


def capture():
    """Produce real dep-info and a passing receipt without accessing Cargo caches."""
    with tempfile.TemporaryDirectory() as folder:
        for path, text in FILES.items():
            file = Path(folder, path)
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text(text, encoding="utf-8")
        binary = "receipt-test.exe" if os.name == "nt" else "receipt-test"
        command = ("rustc", "--edition=2021", "--test", SUBJECT,
                   "--emit=dep-info=inputs.d,link=" + binary)
        subprocess.run(command, cwd=folder, check=True, capture_output=True)
        test = (str(Path(folder, binary).resolve()), "--exact", "invoice")
        run = subprocess.run(test, cwd=folder, text=True, check=True, capture_output=True)
        if "1 passed; 0 failed" not in run.stdout:
            raise ValueError("test receipt must contain one passing test")
        line = Path(folder, "inputs.d").read_text().splitlines()[0]
        paths = _parse_dep_info(line)
        deps = paths | METADATA
        return Receipt(SUBJECT, command + ("&&",) + test, deps, {
            "whole": digest(FILES, FILES),
            "subject": digest([SUBJECT], FILES),
            "cone": digest(deps, FILES),
        }, subprocess.check_output(["rustc", "--version"], text=True).strip(), 1)


def diagnostic(receipt, after, strategy):
    """Fail closed outside this single-package, single-target fixture."""
    if strategy == "whole":
        scope = after.keys()
    elif strategy == "subject":
        scope = [receipt.subject]
    elif strategy == "cone":
        deps = receipt.dependencies
        if not deps or receipt.subject not in deps or not METADATA.issubset(deps):
            return "unknown", "missing compiler evidence"
        if not deps.issubset(after):
            return "stale", "required input deleted"
        if "build.rs" in after:
            return "unknown", "build script"
        for path, body in after.items():
            if path.endswith((".c", ".cpp", ".so", ".wasm")):
                return "unknown", "cross-language input"
            if path not in deps or not path.endswith(".rs"):
                continue
            if any(token in body for token in ("include!", "include_str!", "include_bytes!",
                                               "libloading", "env!", "extern ", "#[path")):
                return "unknown", "dynamic or unresolved input"
            if body.count("{") != body.count("}"):
                return "unknown", "unbalanced Rust source"
        if any(path not in FILES and path.endswith(".rs") for path in after):
            return "unknown", "new module resolution needs compiler evidence"
        scope = deps
    else:
        raise ValueError(strategy)
    if digest(scope, after) == receipt.digests[strategy]:
        return "fresh", "same content digest"
    return "stale", "content digest changed"


# Ground truth is independent of the diagnostic. None means the fixture no
# longer belongs to the supported class and no freshness claim is warranted.
CASES = [
    ("unchanged", {}, False),
    ("same_bytes", {SUBJECT: FILES[SUBJECT]}, False),
    ("subject", {SUBJECT: FILES[SUBJECT].replace("= 3", "= 4")}, True),
    ("direct", {"src/service.rs": FILES["src/service.rs"].replace("* 2", "* 3")}, True),
    ("indirect", {"src/service/rate.rs": "pub fn value() -> u32 { 7 }"}, True),
    ("unrelated", {"README.md": "Revision"}, False),
    ("unrelated_rust", {"src/unreferenced.rs": "fn unchanged_scope() {}"}, False),
    ("deleted", {"src/service/rate.rs": None}, True),
    ("manifest", {"Cargo.toml": FILES["Cargo.toml"] + 'autotests=false\n'}, True),
    ("lockfile", {"Cargo.lock": FILES["Cargo.lock"] + "# changed\n"}, True),
    ("cycle", {"src/service/rate.rs": "pub fn value() -> u32 { crate::FACTOR + 1 }"}, True),
    ("parse_failure", {"src/service.rs": "mod rate; fn broken() {"}, None),
    ("build", {"build.rs": "fn main() {}"}, None),
    ("dynamic", {"src/service.rs": 'include!("generated.rs");'}, None),
    ("cross_language", {"src/ffi.c": "int value(void);"}, None),
    ("unresolved", {"src/service.rs": '#[path = "missing.rs"] mod missing;'}, None),
]


def run(receipt=None, iterations=100):
    receipt = receipt or capture()
    rows = []
    for name, changes, expected in CASES:
        after = dict(FILES)
        for key, value in changes.items():
            if value is None:
                del after[key]
            else:
                after[key] = value
        row = {"case": name, "expected_stale": expected}
        for strategy in STRATEGIES:
            start = time.perf_counter_ns()
            for _ in range(iterations):
                state, why = diagnostic(receipt, after, strategy)
            elapsed_us = (time.perf_counter_ns() - start) / iterations / 1000
            row[strategy] = {"state": state, "reason": why, "recompute_us": round(elapsed_us, 3)}
        rows.append(row)
    metrics = {}
    for strategy in STRATEGIES:
        metrics[strategy] = {
            "false_stale": sum(r["expected_stale"] is False and r[strategy]["state"] == "stale" for r in rows),
            "missed_stale": sum(r["expected_stale"] is True and r[strategy]["state"] == "fresh" for r in rows),
            "unknown": sum(r[strategy]["state"] == "unknown" for r in rows),
            "unknown_called_fresh": sum(r["expected_stale"] is None and r[strategy]["state"] == "fresh" for r in rows),
            "mean_us": round(sum(r[strategy]["recompute_us"] for r in rows) / len(rows), 3),
        }
    return {"receipt": {**vars(receipt), "dependencies": sorted(receipt.dependencies)},
            "iterations": iterations, "metrics": metrics, "cases": rows}


if __name__ == "__main__":
    print(json.dumps(run(), indent=2))
