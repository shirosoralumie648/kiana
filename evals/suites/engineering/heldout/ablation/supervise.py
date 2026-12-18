"""Release the registered Work comparison, analyze its receipts, and publish the final comparison."""
import argparse
import fcntl
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import NamedTemporaryFile
import time


HERE = Path(__file__).resolve().parent
REPO = HERE.parents[4]


def save(path, **fields):
    with NamedTemporaryFile(mode='w', dir=path.parent, delete=False) as stream:
        json.dump(dict(time_unix=time.time(), pid=os.getpid(), **fields), stream, indent=2)
        stream.write('\n')
    os.replace(stream.name, path)


def invoke(script, *arguments, allowed=(0,)):
    result = subprocess.run([sys.executable, '-B', str(script), *map(str, arguments)],
                            cwd=REPO, stdout=subprocess.PIPE, text=True)
    if result.returncode not in allowed:
        raise RuntimeError(f'{script.name} exited with code {result.returncode}')
    return result.stdout


def release(data, state):
    decision = json.loads(invoke(REPO/'evals/tools/seal_formal.py', '--data', data, '--publish', allowed=(0, 3)))
    if decision['status'] == 'pending':
        save(state, state='awaiting_primary', **{k:v for k,v in decision.items() if k != 'status'})
        return False
    if decision['status'] != 'sealed':
        raise ValueError('unrecognized primary seal state')
    seal = data/'reports/formal-900-sealed/seal.json'
    save(state, state='executing_registered_arms', seal=str(seal))
    outcome = json.loads(invoke(HERE/'execute.py', '--data-root', data, '--execute', '--primary-seal', seal))
    if not outcome['seal_valid'] or outcome['selected'] != 360:
        raise ValueError('unexpected ablation matrix')
    counts = outcome['dispatch']
    total = counts.get('existing_terminal', 0) + counts.get('started', 0)
    # A started actor can lose its final receipt. Wait for independent analysis to verify all 360.
    report = data/'reports/kiana-work-ablation-v1.json'
    verified = report.is_file() and json.loads(report.read_bytes()).get('terminal_receipts') == 360
    done = verified and total == 360
    save(state, state='complete' if done else 'awaiting_verified_receipts', counts=counts)
    return done


def observe(data, state):
    root = data/'counterfactuals/kiana-work-ablation-v1'
    if not next(root.glob('*/*/receipt.json'), None):
        save(state, state='awaiting_first_receipt')
        return False
    output = data/'reports/kiana-work-ablation-v1.json'
    invoke(HERE/'analyze.py', '--data-root', data, '--json', output, '--markdown',
           REPO/'target/kiana-eval-reports/three-way-work-ablation.md')
    total = json.loads(output.read_bytes())['terminal_receipts']
    save(state, state='complete' if total == 360 else 'observing', terminal_receipts=total)
    return total == 360


def finalize(data, state):
    decision = json.loads(invoke(REPO/'evals/tools/three_way_final.py',
                                 '--data-root', data, '--publish', allowed=(0, 2, 3)))
    if decision['status'] == 'pending':
        save(state, state='awaiting_final_evidence', decision=decision)
        return False
    if decision['status'] == 'invalid':
        raise ValueError(f"final comparison rejected its inputs: {decision['reason']}")
    if (decision['status'] != 'published' or decision.get('primary_trials') != 900
            or decision.get('ablation_trials') != 360):
        raise ValueError('unexpected final comparison state')
    save(state, state='complete', decision=decision)
    return True


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    roles = {'release': (release, 'state.json', 'supervisor.lock'),
             'observe': (observe, 'analysis-state.json', 'analysis.lock'),
             'finalize': (finalize, 'final-state.json', 'final.lock')}
    parser.add_argument('task', choices=roles)
    parser.add_argument('--data-root', type=Path, default=Path('/data/kiana-evals'))
    parser.add_argument('--interval', type=int, default=240)
    parser.add_argument('--once', action='store_true')
    args = parser.parse_args()
    if args.interval < 1:
        parser.error('interval must be positive')
    os.umask(0o077)
    data = args.data_root.resolve()
    folder = data/'jobs/formal-then-work-ablation-dec01'
    folder.mkdir(parents=True, exist_ok=True)
    operation, state_name, lock_name = roles[args.task]
    state = folder/state_name
    with (folder/lock_name).open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        while True:
            try:
                done = operation(data, state)
            except (OSError, ValueError, KeyError, RuntimeError) as exc:
                save(state, state='needs_review', error=str(exc))
                if args.once:
                    raise
                done = False
            if done or args.once:
                break
            time.sleep(args.interval)


if __name__ == '__main__':
    main()
