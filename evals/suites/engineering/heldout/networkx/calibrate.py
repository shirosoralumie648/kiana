"""Validate acceptance against the pinned checkout and known broken implementations."""

import argparse
import json
from pathlib import Path
import shutil
import tempfile

from grader import CHECKS, grade

ROOT = Path(__file__).resolve().parent
DEFAULT_SOURCE = Path("/data/kiana-evals/datasets/engineering-heldout-sources/networkx")

# One concrete fault per domain. Also detect accidental broadening/narrowing of a control.
MUTATIONS = {
    "upstream-instead-of-dependents": ("for node in graph[pending.popleft()]:",
                                       "for node in graph.predecessors(pending.popleft()):",
                                       {"impact_batches", "wide_and_deep"}),
    "restore-current-head": ("current + 1, self._get(conn, revision))",
                             "current + 1, self._get(conn, current))", {"rollback_and_cas"}),
    "accept-cycles": ("if not nx.is_directed_acyclic_graph(graph):",
                      "if False:", {"transaction_atomicity"}),
    "accept-stale-expected-revision": ("if current != expected_revision:",
                                       "if False:", {"rollback_and_cas", "concurrent_clients"}),
}


def validate(source, output=None):
    if not (source / "networkx" / "__init__.py").is_file():
        raise ValueError("expected the unpacked NetworkX 3.4.2 repository")
    controls = {}
    def run(name, workspace, expected_failures):
        report = grade(workspace)
        failures = {item["id"] for item in report["checks"] if not item["passed"]}
        if failures != expected_failures:
            raise ValueError(f"{name}: expected {sorted(expected_failures)}, observed {report}")
        controls[name] = report
        print(f"PASS {name}: {len(failures)} rejected checks", flush=True)
    run("unchanged_checkout", source, {check.__name__ for check in CHECKS if check.__name__ != "existing_networkx"})
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory)
        shutil.copytree(source, path, dirs_exist_ok=True, ignore=shutil.ignore_patterns(".git", "__pycache__"))
        shutil.copytree(ROOT / "reference" / "overlay", path, dirs_exist_ok=True)
        run("reference", path, set())
        target = path / "networkx" / "buildplan.py"
        implementation = target.read_text()
        for name, (before, after, expected) in MUTATIONS.items():
            if implementation.count(before) != 1:
                raise ValueError(f"reference mutation missing: {name}")
            target.write_text(implementation.replace(before, after))
            run(name, path, expected)
    if output is not None:
        output.write_text(json.dumps(controls, indent=2) + "\n")
    return controls


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--source", type=Path, default=DEFAULT_SOURCE)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    validate(args.source, args.output)
