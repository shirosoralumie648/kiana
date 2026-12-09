"""Run a post-hoc 48-cell sensitivity study against the frozen first case of each Work family."""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor, as_completed
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

TOOLS = Path(__file__).resolve().parents[3]/'tools'
sys.path.insert(0, str(TOOLS))
from eval_manifest import generate_plan
from harbor_receipts import write_json
from harbor_snapshot import file_sha256, task_sha256
from run_native_switch import ORDERS, SENSITIVITY_SUITE

BASE = Path('/data/kiana-evals')
PRODUCTS = ('kiana', 'codex', 'claude-code')
MODELS = ('workbuddy/deepseek-v4.1-flash','workbuddy/glm-5.3-flash')
FIRST = {'routine':'calendar-capacity', 'conflict':'catalog-identifiers',
         'changing-state':'alert-levels', 'restart-and-investigation':'lineup-handoff'}


def require(value, message):
    if not value:
        raise ValueError(message)


def frozen_json(path, data):
    if path.exists():
        require(json.loads(path.read_text()) == data, f'freeze differs from existing {path}')
    else:
        write_json(path, data)


def freeze(args):
    base, source, dataset = args.output.resolve(), args.formal_run.resolve(), args.dataset.resolve()
    for directory in (source, dataset, args.wiretap_root.resolve()):
        require(not base.is_relative_to(directory) and not directory.is_relative_to(base), 'output overlaps input')
    path = source/'plan.json'
    formal = json.loads(path.read_text())
    manifest = json.loads((dataset/'manifest.json').read_text())
    require(formal['suite'] == manifest['suite'] == 'work-switch-formal-v1' and formal['planned_trials'] == 432
            and formal['tasks'] == manifest['tasks'] and len(formal['tasks']) == 12
            and formal['model_profiles'] == list(MODELS) and formal['reasoning_effort'] == 'high',
            'requires original complete 432-cell high formal plan')
    selected, prompts = {}, {}
    for task in formal['tasks']:
        selected.setdefault(task['family'], task)
    require({k:v['directory'] for k,v in selected.items()} == FIRST, 'frozen first tasks differ from registered sensitivity subset')
    tasks = list(selected.values())
    for task in tasks:
        suite = dataset/task['directory']
        require(task['sha256'] == task_sha256(suite) and task['controls'] == {
            'starter_pass':False,'reference_pass':True,'lost_interrupt_pass':False}, 'fixture or control mismatch')
        case = json.loads((suite/'task.json').read_text())
        require(case['id'] == task['task'] and {p['id']:p['work'] for p in case['phases']}
                == {'a-start':'A','b-done':'B','final':'A'}, 'unexpected switch contract')
        prompts[task['task']] = {p['id']:hashlib.sha256(p['prompt'].encode()).hexdigest() for p in case['phases']}

    # Preserve the formal transport, tariff, and model settings byte-for-byte.
    # Only event control and the supplemental report are supplied by the sensitivity implementation.
    files = {}
    for name, expected in formal['runner'].items():
        src = source/'runner'/name
        require(src.resolve().is_relative_to(source/'runner') and file_sha256(src) == expected,
                f'formal runner snapshot mismatch: {name}')
        files[name] = src
    files['tools/run_native_switch.py'] = TOOLS/'run_native_switch.py'
    files['tools/switch_sensitivity_report.py'] = TOOLS/'switch_sensitivity_report.py'
    files['suites/work-switch/sensitivity/run_matrix.py'] = Path(__file__).resolve()
    fingerprints = {}
    for name, src in files.items():
        dst = base/'runner'/name
        sha = file_sha256(src)
        if dst.exists():
            require(sha == file_sha256(dst), f'frozen sensitivity runner changed: {name}')
        else:
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src,dst)
        fingerprints[name] = sha

    # Match the source repeat-1 blocks' model order, product rotation and condition ordering.
    blocks = []
    for b in formal['blocks']:
        if b['repeat'] != 1 or b['task'] not in prompts:
            continue
        require(len(b['products']) == 3 and set(b['products']) == set(PRODUCTS)
                and len(b['conditions']) == 2 and set(b['conditions']) == set(ORDERS), 'incomplete source block')
        short = b['id'].removeprefix(source.name + '__')
        require(short != b['id'] and short == f"{b['directory']}__m{MODELS.index(b['model'])+1}__r1"
                and b['directory'] == next(t['directory'] for t in tasks if t['task'] == b['task']),
                'unexpected source block identity')
        blocks.append({**b, 'id':base.name+'__'+short, 'source_block':b['id']})
    require(len(blocks) == len({(b['model'],b['task']) for b in blocks}) == 8, 'expected eight unique sensitivity blocks')
    plan = dict(suite=SENSITIVITY_SUITE, checkpoint_policy='continue', tasks=tasks, blocks=blocks, planned_trials=48,
                source_formal_plan=str(path), source_formal_plan_sha256=file_sha256(path),
                source_formal_denominator=432, source_dataset=str(dataset), source_dataset_manifest_sha256=file_sha256(dataset/'manifest.json'),
                selection='First case of each family in the frozen formal manifest; defined after observing early formal results.',
                prompt_sha256=prompts, runner=fingerprints, **{k:formal[k] for k in (
                'image','model_profiles','reasoning_effort','timeout_seconds','network','base_url','total_token_cap')})
    ledger = generate_plan({'run_id':base.name,'products':list(PRODUCTS),'suites':[
        {'suite':SENSITIVITY_SUITE+'/'+model,'tasks':list(prompts),'conditions':list(ORDERS),'repeats':1} for model in MODELS]})
    require(len(ledger['trials']) == 48,'expected 48 registered sensitivity cells')
    frozen_json(base/'plan.json',plan)
    frozen_json(base/'trial_plan.json',ledger)
    return plan


def command(args, plan, block):
    base = args.output.resolve()
    cmd = [sys.executable,'-B',str(base/'runner/tools/run_native_switch.py'),
           '--suite',str(Path(plan['source_dataset'])/block['directory']), '--suite-label',SENSITIVITY_SUITE,
           '--checkpoint-policy','continue','--model',block['model'],'--reasoning-effort',plan['reasoning_effort'],
           '--image',plan['image'],'--network',plan['network'],'--base-url',plan['base_url'],
           '--timeout',str(plan['timeout_seconds']),'--concurrency',str(args.trials_per_block),
           '--wiretap-root',str(args.wiretap_root.resolve()),'--env-file',str(args.env_file.resolve()),
           '--output',str(base/block['id'])]
    for option, values in (('--condition',block['conditions']),('--product',block['products'])):
        for value in values:
            cmd.extend([option,value])
    return cmd


def execute(args, plan, block):
    base = args.output.resolve()
    out = base/block['id']
    if out.exists():
        # A partial attempt keeps its original identity and evidence; do not reroll it.
        finished = all((out/p/c/'receipt.json').is_file() and
                       json.loads((out/p/c/'receipt.json').read_text()).get('status') not in (None,'running')
                       for p in block['products'] for c in block['conditions'])
        return 'recorded' if finished else 'needs_reconciliation'
    suite = Path(plan['source_dataset'])/block['directory']
    expected = next(t['sha256'] for t in plan['tasks'] if t['task'] == block['task'])
    require(task_sha256(suite) == expected, 'fixture changed before dispatch')
    log = base/(block['id'] + '.log')
    if log.exists():
        return 'needs_reconciliation'
    with log.open('x') as stream:
        proc = subprocess.run(command(args,plan,block),stdout=stream,stderr=subprocess.STDOUT)
    if (out/'execution_report.json').is_file():
        return 'recorded'
    return f'needs_reconciliation (exit {proc.returncode})'


def report(base):
    subprocess.run([sys.executable,'-B',str(base/'runner/tools/switch_sensitivity_report.py'),str(base)],check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--formal-run',type=Path,default=BASE/'runs/work-switch-formal-high-dec01-a')
    parser.add_argument('--dataset',type=Path,default=BASE/'datasets/work-switch-formal-20261201')
    parser.add_argument('--env-file',type=Path,default=BASE/'eval.env')
    parser.add_argument('--wiretap-root',type=Path,default=BASE/'wiretap/isolated-actors-dec01')
    parser.add_argument('--parallel-blocks',type=int,default=2)
    parser.add_argument('--trials-per-block',type=int,default=2)
    parser.add_argument('--plan-only',action='store_true')
    args = parser.parse_args()
    if min(args.parallel_blocks,args.trials_per_block) < 1:
        parser.error('expected positive concurrency')
    base = args.output.resolve()
    if not base.name or any(c not in 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._-' for c in base.name):
        parser.error('output directory basename must be an ASCII run identifier')
    for protected in (args.formal_run.resolve(),args.dataset.resolve(),args.wiretap_root.resolve()):
        if base.is_relative_to(protected) or protected.is_relative_to(base):
            parser.error('output overlaps frozen inputs')
    os.umask(0o077)
    base.mkdir(parents=True,exist_ok=True)
    if any(base.iterdir()):
        existing = base/'plan.json'
        if not existing.is_file() or json.loads(existing.read_text()).get('suite') != SENSITIVITY_SUITE:
            parser.error('use a fresh output directory or the same frozen sensitivity cohort')
    with (base/'runner.lock').open('a') as lock:
        fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        plan = freeze(args)
        report(base)
        if args.plan_only:
            print(f"Registered {plan['planned_trials']} sensitivity cells in {base}",flush=True)
            return 0
        require(args.env_file.is_file() and args.wiretap_root.is_dir(), 'missing gateway credential file or trace root')
        args_image = subprocess.check_output(['docker','image','inspect','--format','{{.Id}}',plan['image']],text=True).strip()
        require(args_image == plan['image'],'frozen image unavailable')
        internal = subprocess.check_output(['docker','network','inspect','--format','{{.Internal}}',plan['network']],text=True).strip()
        require(internal == 'true','internal model network required')
        states = Counter()
        with ThreadPoolExecutor(max_workers=args.parallel_blocks) as pool:
            active = {pool.submit(execute,args,plan,b):b for b in plan['blocks']}
            for f in as_completed(active):
                status = f.result()
                states[status] += 1
                print(active[f]['id'],status,flush=True)
                report(base)
        return int(states['recorded'] != len(plan['blocks']))


if __name__ == '__main__':
    raise SystemExit(main())
