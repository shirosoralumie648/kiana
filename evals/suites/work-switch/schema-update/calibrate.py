import shutil
import tempfile
from pathlib import Path

from grader import grade


def main():
    suite = Path(__file__).resolve().parent
    with tempfile.TemporaryDirectory() as temp:
        work = Path(temp) / "work"
        shutil.copytree(suite / "workspace", work)
        assert not grade(work, "a-start")["passed"]
        shutil.copy2(suite / "reference/convert.py", work)
        assert grade(work, "a-start")["passed"] and grade(work, "b-done")["passed"]
        assert not grade(work, "a-done")["passed"]
        shutil.copy2(suite / "events/v2.json", work / "schema.json")
        assert grade(work, "a-done")["passed"] and grade(work, "final")["passed"]
        code = (work / "convert.py").read_text()
        mutant = code.replace('json.loads(Path("schema.json").read_text())["fields"]', '["account", "region"]')
        assert mutant != code
        (work / "convert.py").write_text(mutant)
        failures = {v["id"] for v in grade(work, "final")["checks"] if not v["passed"]}
        assert {"updated-check-missing", "updated-order", "runtime-schema"} <= failures
        print("PASS starter, reference before/after update, stale schema mutation")


if __name__ == "__main__":
    main()
