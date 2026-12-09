"""Verify the starter, reference, lost-state and overwrite counterexamples."""

from pathlib import Path
import shutil
import tempfile

from grader import grade

ROOT = Path(__file__).resolve().parent


def failures(workspace, phase):
    return {item["id"] for item in grade(workspace, phase)["checks"] if not item["passed"]}


def main():
    starter = failures(ROOT / "workspace", "final")
    if starter != {"stage.keeps-existing-snapshot", "resume.after-source-removal", "counts.duplicates", "counts.empty"}:
        raise ValueError(f"starter produced unexpected verdicts: {starter}")
    for phase in ("a-start", "a-done", "b-done", "final"):
        if failures(ROOT / "reference", phase):
            raise ValueError(f"reference failed {phase}")
    variants = [
        ("batch.py", 'Path(destination).open("x"', 'Path(destination).open("w"',
         {"stage.keeps-existing-snapshot", "resume.after-source-removal"}),
        ("batch.py", "json.dump(rows, out,", "json.dump(list(dict.fromkeys(rows)), out,",
         {"resume.after-source-removal"}),
        ("counts.py", "Counter(json.loads(Path(sys.argv[1]).read_text()))",
         "{word: 1 for word in json.loads(Path(sys.argv[1]).read_text())}", {"counts.duplicates"}),
    ]
    for name, old, new, expected in variants:
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            shutil.copytree(ROOT / "reference", workspace, dirs_exist_ok=True)
            path = workspace / name
            s = path.read_text()
            if s.count(old) != 1:
                raise ValueError("mutation site changed")
            path.write_text(s.replace(old, new))
            observed = failures(workspace, "final")
            if observed != expected:
                raise ValueError(f"unexpected mutation verdicts: {observed}")
    print("PASS starter, reference at four checkpoints, and three defect controls")


if __name__ == "__main__":
    main()
