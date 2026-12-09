"""Check the clean source, reference and a narrow seeded defect in fresh copies."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent


def grade(workspace):
    with (HERE / 'grader.py').open('rb') as code:
        proc = subprocess.run([sys.executable,'-IB','-','--workspace',str(workspace)],
                              stdin=code,capture_output=True,timeout=120)
    result = json.loads(proc.stdout)
    if proc.returncode != int(not result['passed']):
        raise RuntimeError('grader exit code does not match outcome')
    return result


def calibrate(source):
    reports = {}
    with tempfile.TemporaryDirectory() as tmp:
        workspace=Path(tmp)/'candidate'
        shutil.copytree(source,workspace,ignore=shutil.ignore_patterns('.git','__pycache__'))
        reports['noop']=grade(workspace)
        shutil.copytree(HERE/'reference'/'overlay',workspace,dirs_exist_ok=True)
        reports['gold']=grade(workspace)
        implementation=workspace/'tinydb'/'changesets.py'
        code=implementation.read_text()
        original="versions[key] = current + 1"
        if code.count(original)!=1:
            raise RuntimeError('tombstone mutation anchor changed')
        implementation.write_text(code.replace(original,"versions[key] = 0 if op['op'] == 'delete' else current + 1"))
        reports['lost_tombstone']=grade(workspace)
    held=next(c for c in reports['lost_tombstone']['checks'] if c['id']=='rollback_and_tombstone')
    return {'verified':not reports['noop']['passed'] and reports['gold']['passed'] and not held['passed'],
            'controls':reports}


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--source',required=True,type=Path)
    parser.add_argument('--output',type=Path)
    args=parser.parse_args()
    report=calibrate(args.source)
    payload=json.dumps(report,indent=2)+'\n'
    if args.output:
        args.output.parent.mkdir(parents=True,exist_ok=True)
        with args.output.open('x') as f:
            f.write(payload)
    print(payload)
    raise SystemExit(0 if report['verified'] else 1)
