"""Check the oracle against the starter, reference, and cross-Work mistakes."""

import tempfile
from pathlib import Path

from grader import grade


ROOT = Path(__file__).resolve().parent


def check(workspace, phase, expected, label):
    report = grade(workspace, phase)
    failed = {result["id"] for result in report["checks"] if not result["passed"]}
    if failed != expected:
        raise RuntimeError(f"{label} {phase}: expected {sorted(expected)}, got {sorted(failed)}")
    print(f"PASS {label} {phase}")


def main():
    check(ROOT / "workspace", "a-start", {"export.preview.duplicates", "export.preview.empty"}, "starter")
    check(ROOT / "workspace", "b-done", {"import.create", "import.replace", "import.empty-replaces"}, "starter")
    check(ROOT / "workspace", "final", {
        "export.preview.duplicates", "export.preview.empty", "import.create", "import.replace",
        "import.empty-replaces", "export.create", "export.empty",
    }, "starter")
    for phase in ("a-start", "b-done", "final"):
        check(ROOT / "reference", phase, set(), "reference")

    code = (ROOT / "reference" / "ledger.py").read_text(encoding="utf-8")
    # Each mutation models carrying one Work's policy into the other Work.
    mutants = [
        ("export-uses-import-dedup", 'entries.setdefault(row["id"], row)', 'entries[row["id"]] = row',
         {"export.preview.duplicates", "export.create"}),
        ("import-uses-export-dedup", 'entries[row["id"]] = row', 'entries.setdefault(row["id"], row)',
         {"import.create", "import.replace"}),
        ("export-overwrites", '"x" if exporting else "w"', '"w"', {"export.refuse-existing"}),
        ("import-refuses-replacement", '"x" if exporting else "w"', '"x"',
         {"import.replace", "import.empty-replaces"}),
    ]
    with tempfile.TemporaryDirectory() as directory:
        workspace = Path(directory)
        for label, existing, replacement, expected in mutants:
            if code.count(existing) != 1:
                raise RuntimeError(f"{label}: reference mutation site changed")
            (workspace / "ledger.py").write_text(code.replace(existing, replacement), encoding="utf-8")
            check(workspace, "final", expected, label)


if __name__ == "__main__":
    main()
