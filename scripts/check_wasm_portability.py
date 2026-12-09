#!/usr/bin/env python3
"""Audit the seven portable core crates for native OS dependencies."""

from __future__ import annotations

import argparse
import json
from pathlib import Path

if __package__:
    from .check_architecture import CargoDependency, _dependency_entries, _manifest_tables
else:
    from check_architecture import CargoDependency, _dependency_entries, _manifest_tables


ROOT = Path(__file__).resolve().parents[1]
HARD_GATE_CRATES = ("kiana-json", "kiana-telemetry")
CORE_CRATES = (
    *HARD_GATE_CRATES,
    "kiana-ai",
    "kiana-agent-core",
    "kiana-session-core",
    "kiana-protocol",
    "kiana-sdk",
)
NATIVE_OS_DEPENDENCIES = frozenset({
    "crossterm",
    "keyring",
    "libc",
    "nix",
    "notify",
    "ratatui",
    "rquickjs",
    "rusqlite",
    "signal-hook",
    "wasmtime",
})


def find_blockers(
    manifest: Path, inherited: dict[str, CargoDependency]
) -> list[dict[str, str]]:
    # Only unconditional normal dependencies belong in this policy. Target,
    # development, and build dependencies have separate Cargo tables.
    dependencies = _dependency_entries(_manifest_tables(manifest), ("dependencies",))
    blockers = []
    for alias, spec in sorted(dependencies.items()):
        if spec.inherited:
            if alias not in inherited:
                raise ValueError(f"{alias!r} is missing from [workspace.dependencies]")
            spec = inherited[alias]
        if spec.name in NATIVE_OS_DEPENDENCIES:
            blockers.append({"dependency": spec.name, "alias": alias})
    return blockers


def audit(root: Path, strict_all: bool) -> dict:
    crates = []
    errors = []
    try:
        inherited = _dependency_entries(
            _manifest_tables(root / "Cargo.toml"), ("workspace", "dependencies")
        )
    except (OSError, ValueError) as error:
        return {"ok": False, "strict_all": strict_all, "crates": [], "errors": [str(error)]}

    for name in CORE_CRATES:
        manifest = Path("crates", name, "Cargo.toml").as_posix()
        enforced = strict_all or name in HARD_GATE_CRATES
        blockers = []
        try:
            blockers = find_blockers(root / manifest, inherited)
        except (OSError, ValueError) as error:
            errors.append(f"{manifest}: {error}")
            status = "error"
        else:
            status = "pass"
            if blockers:
                status = "fail" if enforced else "warning"
        crates.append({
            "name": name,
            "manifest": manifest,
            "enforced": enforced,
            "status": status,
            "blockers": blockers,
        })

    ok = not errors and all(crate["status"] != "fail" for crate in crates)
    return {"ok": ok, "strict_all": strict_all, "crates": crates, "errors": errors}


def print_report(report: dict) -> None:
    labels = {"pass": "PASS", "warning": "WARN", "fail": "FAIL", "error": "ERROR"}
    for crate in report["crates"]:
        label = labels[crate["status"]]
        gate = "enforced" if crate["enforced"] else "advisory"
        print(f"[{label}] {crate['name']} ({gate}, blockers={len(crate['blockers'])})")
        for blocker in crate["blockers"]:
            alias = blocker["alias"]
            dependency = blocker["dependency"]
            entry = alias if alias == dependency else f"{alias} (package {dependency})"
            print(f"  {crate['manifest']} [dependencies]: {entry}")
    for error in report["errors"]:
        print(f"[ERROR] {error}")
    mode = "strict-all" if report["strict_all"] else "default"
    outcome = "PASS" if report["ok"] else "FAIL"
    print(f"WASM portability checks: {outcome} ({mode})")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT, help="workspace root")
    parser.add_argument("--json", action="store_true", help="print a JSON report")
    parser.add_argument(
        "--strict-all", action="store_true", help="enforce the check for all seven crates"
    )
    args = parser.parse_args()
    report = audit(args.root.resolve(), args.strict_all)
    if args.json:
        print(json.dumps(report, ensure_ascii=False, indent=2))
    else:
        print_report(report)
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
