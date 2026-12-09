"""Check the upstream starter, reference overlay and seeded defects with the external grader."""
import argparse
import json
import hashlib
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent


def exercise(source, label, expected_failure=None):
    completed = subprocess.run([sys.executable, '-IB', '-', '--workspace', str(source)],
                               input=(ROOT / 'grader.py').read_text(), capture_output=True, text=True, timeout=45)
    report = json.loads(completed.stdout)
    missing = {row['id'] for row in report['checks'] if not row['passed']}
    if expected_failure is None:
        ok = not missing and completed.returncode == 0
    else:
        ok = set(expected_failure).issubset(missing) and completed.returncode == 1
    if not ok:
        raise ValueError(f'{label} unexpected observation: {report}')
    return {'control': label, 'passed': report['passed'], 'failed_checks': sorted(missing)}


def main(base):
    controls = [exercise(base, 'starter', ['dispatch', 'incremental', 'validation', 'crash_recovery'])]
    target = Path('src/click/batch.py')
    reference = (ROOT / 'reference' / target).read_text()
    mutations = [
        ('drop_stderr', '"stderr": result.stderr', '"stderr": ""', ['dispatch']),
        ('ignore_completed_prefix', 'first = db.execute("SELECT COUNT(*) FROM results").fetchone()[0]',
         'first = 0', ['incremental', 'crash_recovery']),
        ('ignore_manifest_conflict', 'raise BatchError("manifest differs from the existing batch")',
         'pass', ['validation']),
        ('unlocked_writer', 'lease.execute("BEGIN IMMEDIATE")', 'pass', ['crash_recovery']),
        ('empty_limits_run_all', 'else first + limit', 'else first + (limit or len(manifest["commands"]))',
         ['incremental']),
    ]
    with tempfile.TemporaryDirectory() as tmp:
        source = Path(tmp) / 'click'
        shutil.copytree(base, source, symlinks=True, ignore=shutil.ignore_patterns('.git', '__pycache__'))
        shutil.copytree(ROOT / 'reference', source, dirs_exist_ok=True)
        controls.append(exercise(source, 'gold'))
        for label, old, new, failed in mutations:
            if reference.count(old) != 1:
                raise ValueError(f'{label} mutation does not identify one site')
            (source / target).write_text(reference.replace(old, new))
            controls.append(exercise(source, label, failed))
    evidence = {"starter_pass": controls[0]["passed"], "reference_pass": controls[1]["passed"],
                "mutations_pass": any(result["passed"] for result in controls[2:]), "controls": controls,
                "grader_sha256": hashlib.sha256((ROOT / "grader.py").read_bytes()).hexdigest(),
                "prompt_sha256": hashlib.sha256((ROOT / "instruction.md").read_bytes()).hexdigest(),
                "reference_sha256": hashlib.sha256((ROOT / "reference" / target).read_bytes()).hexdigest()}
    print(json.dumps(evidence, indent=2))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--workspace', type=Path, required=True)
    main(parser.parse_args().workspace)
