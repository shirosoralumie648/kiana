"""Backfill the frozen SWE-Pro suite without reclaiming native attempts or blocking its primary scan.

Run alongside run_suite.py with the same --output. This scheduler writes its own recovery.json.
A legacy exclusive primary pass remains the sole disk owner until it releases .suite.lock.
"""
import argparse
from collections import Counter
from contextlib import contextmanager
import copy
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import time

import run_suite as suite
import image_acquisition
import pull_retry
import public_verifier
from controls import CURRENT_VERIFIER, LEGACY_VERIFIER, controls_verifier

GIB = 1024 ** 3
DISK = {'awaiting_disk', 'awaiting_actor_disk'}
RELEASED = DISK | {'control_mismatch', 'control_review', 'matrix_active'}
REVIEW = {'control_mismatch', 'control_review', 'infrastructure_review', 'matrix_incomplete',
          'needs_review', 'interrupted_recovery'}
READ_ERRORS = (OSError, ValueError, KeyError, TypeError, RuntimeError)


def require(value, message):
    if not value:
        raise ValueError(message)


@contextmanager
def try_lock(path, access=fcntl.LOCK_EX):
    with path.open('a') as stream:
        try:
            fcntl.flock(stream, access | fcntl.LOCK_NB)
        except BlockingIOError:
            yield False
        else:
            yield True


def read_if(path):
    return suite.read(path) if path.exists() else {}


def load_protocol(args):
    root = args.output.resolve()
    frozen = suite.read(root/'protocol.json')
    selection = suite.read(suite.SELECTION)
    suite.verify_inputs(args.checkout.resolve(), selection)
    rows = [r for split in ('calibration','formal') for r in selection['tasks'] if r['split'] == split]
    images = suite.read_lock(selection, args.image_lock)
    suites = [dict(suite='swe-pro-v2-'+split, tasks=[r['id'] for r in rows if r['split']==split],
                   conditions=suite.MODELS, repeats=1) for split in ('calibration','formal')]
    expected = suite.generate_plan(dict(run_id=root.name, products=suite.PRODUCTS, suites=suites))
    require(expected == frozen['plan'] and frozen['effort'] == 'high' and frozen['source'] == selection['revision'],
            'frozen source, model pairs or trial identities differ')
    require({r['id']:images[r['id']]['image_digest'] for r in rows} == frozen['images']
            and set(frozen['external_matrices']) <= set(frozen['images']), 'frozen image/ownership registry differs')
    for k,field in [('tools_image','tools_image'),('network','network'),('gateway','base_url'),('timeout','timeout')]:
        setattr(args, field, frozen[k])
    args.retry_controls = False
    tasks = []
    tag_prefix = hashlib.sha256(str(root).encode()).hexdigest()[:12]
    for row in rows:
        key = row['id']
        short = hashlib.sha256(key.encode()).hexdigest()[:16]
        work = root/'tasks'/short
        matrix = work/(root.name+'-'+short)
        tasks.append(dict(row=row, work=work, matrix=matrix, image=suite.REGISTRY+'@'+frozen['images'][key],
                          meta=images[key], tag=f'kiana-swe-pro-actor:{tag_prefix}-{short}',
                          external=frozen['external_matrices'].get(key)))
    return tasks, suite.sha(root/'protocol.json')


def recent_state(task, queue, prior):
    """Global queue snapshots can update unrelated cells. Use per-cell time, then the targeted sidecar."""
    key = task['row']['id']
    native = queue.get(key, {})
    candidates = [(native.get('updated_at_unix', 0), native)]
    path = task['work']/'targeted_run.json'
    if path.is_file():
        target = suite.read(path)
        require(target.get('task') == key and target.get('image') == task['image']
                and target.get('matrix') == str(task['matrix']), 'targeted run identity mismatch')
        candidates.append((target.get('updated_at_unix', path.stat().st_mtime), target))
    if prior.get('state'):
        candidates.append((prior['at'], prior['state']))
    return max(candidates, key=lambda item:item[0])[1]


def control_admission(task, status, upgrade):
    """The newest real local control pair takes precedence over any status copied by the suite."""
    work=task["work"]
    if (work/public_verifier.NAME).is_file():
        try:
            reg,_=public_verifier.read_registration(work,task["row"]["id"],task["image"])
            if not Path(reg["controls"]).exists():
                return "backfill"
            public_verifier.validated_pair(work,task["row"]["id"],task["image"])
            return "backfill" if status in ("control_review","control_mismatch") else None
        except READ_ERRORS:
            return "control_review"
    attempts = sorted((task['work']/'controls').glob('attempt-*'))
    if not attempts:
        if status in ('control_mismatch','control_review') or upgrade:
            return 'control_review'
        return None
    versions = []
    passed = []
    for attempt in attempts:
        records = []
        for kind in ('oracle','nop'):
            record = read_if(attempt/kind/'result.json')
            if (record.get('control'), record.get('task'), record.get('image')) != (kind, task['row']['id'], task['image']):
                return 'control_review'
            if type(record.get('verified')) is not bool:
                return 'control_review'
            records.append(record)
        versions.append(controls_verifier(records))
        passed.append(suite.verified_pair(attempt, task['row']['id'], task['image']))
    if passed[-1]:
        return 'backfill' if status in ('control_mismatch','control_review') else None
    if (all(v == LEGACY_VERIFIER for v in versions) and not any(passed) and CURRENT_VERIFIER.get('version') == 2
            and not (task['matrix']/'protocol.json').exists()
            and (not upgrade or upgrade.get('status') == 'deferred_before_controls')
            and [p.name for p in attempts] == [f'attempt-{n:03d}' for n in range(1,len(attempts)+1)]):
        return 'verifier_upgrade'
    return 'control_review'


def eligibility(task, state, args, upgrade=None):
    """Only the owning native runner can resolve a torn candidate or an orphan wire request."""
    row, matrix, work = task['row'], task['matrix'], task['work']
    key = row['id']
    if task['external']:
        return 'external_owner'
    if state.get('matrix') and state['matrix'] != str(matrix):
        return 'matrix_identity_review'
    if suite.matrix_active(matrix):
        return 'native_active'
    local = read_if(matrix/'protocol.json')
    spec = dict(run_id=matrix.name, products=suite.PRODUCTS, suites=[dict(
        suite='swe-pro-v2-'+row['split'], tasks=[key], conditions=suite.MODELS, repeats=1)])
    expected = suite.generate_plan(spec)
    if local:
        require(local.get('plan') == expected, 'native trial identities differ')
        linked = suite.matrix_rows(matrix, row, task['image'])
        if len(linked) == len(expected['trials']):
            return 'receipted'
    for cell in expected['trials']:
        attempt = matrix/cell['trial_id']
        if (attempt/'receipt.json').is_file() and local:
            continue
        trace = args.wiretap_root/(cell['product']+'__'+cell['trial_id'])
        if attempt.exists() or trace.exists():
            return 'native_unfinished'
    if not local and matrix.is_dir() and any(p.name not in {'.lock','seed','preflight-isolation.log',
            'preflight-workspace.log'} for p in matrix.iterdir()):
        return 'unbound_matrix_review'
    status = state.get('status')
    retry = suite.pull_admission(row,task['image'],work,matrix,args,state)
    if retry:
        return {'retry':'pull_retry','exhausted':'pull_retries_exhausted','review':'pull_review',
                'backoff':'pull_backoff'}[retry['disposition']]
    # Failed or half-written controls are preserved for the investigator, including after a process crash.
    decision = control_admission(task, status, upgrade)
    if decision:
        return decision
    if status in REVIEW or status == 'receipted':
        return 'needs_review'
    if status in DISK or status == 'matrix_active':
        return 'backfill'
    if status == 'running_controls_or_matrix':
        # A registered external or currently active matrix was already excluded above. An abandoned
        # preflight can still own an image or contain ambiguous native evidence. Keep it intact.
        return 'interrupted_recovery'
    return 'unvisited' if not status else 'needs_review'


def resources(task, args, prior):
    installed = suite.image_info(task['image'])
    actor = suite.image_info(task['tag'])
    free = shutil.disk_usage(args.docker_disk).free
    data = shutil.disk_usage(task['work'] if task['work'].is_dir() else args.output).free
    reserve = int(args.reserve_gib * GIB)
    data_reserve = int(args.data_reserve_gib * GIB)
    footprint = installed[1] if installed else 4 * task['meta']['compressed_layer_bytes']
    pull = 0 if installed else footprint
    local = read_if(task['matrix']/'protocol.json')
    flat = local and local.get('actor_recipe_sha256') == suite.sha(suite.HERE/'Dockerfile.actor')
    staging = 0 if actor else int(args.actor_staging_gib * GIB) + (footprint if flat else 0)
    config = [installed[0] if installed else None, actor[0] if actor else None, reserve, data_reserve, staging]
    need = reserve + pull + staging
    gate = prior.get('disk_gate', {})
    if gate.get('config') == config:
        need = max(need, gate.get('docker_at_least',0))
        data_reserve = max(data_reserve, gate.get('data_at_least',0))
    return dict(ready=free >= need and data >= data_reserve, config=config, docker_free=free, data_free=data,
                docker_at_least=need, data_at_least=data_reserve, reserve=reserve)


def next_gate(before, outcome, data_after):
    """Account for bytes freed by retire() before the outer poll sees the filesystem again."""
    gate = dict(config=before['config'], docker_at_least=before['docker_at_least'],
                data_at_least=before['data_at_least'])
    observed = outcome.get('docker_free_bytes')
    if type(observed) is int:
        estimate = outcome.get('estimated_build_bytes', outcome.get('estimated_pull_bytes',0))
        deficit = before['reserve'] + estimate - observed
        if deficit > 0:
            gate['docker_at_least'] = max(gate['docker_at_least'], before['docker_free'] + max(64*1024**2, deficit))
        elif outcome['status'] == 'awaiting_disk':
            # The controller's other rejection at this stage is the separate data filesystem.
            # It rechecks its data reserve at dispatch; don't require growth of the Docker volume.
            gate['data_at_least'] = max(gate['data_at_least'], before['data_free'] +
                                        max(64*1024**2, before['data_at_least'] - data_after))
    return gate


def primary_progress(queue,tasks):
    # The primary rewrites completed entries without timestamps. Include those completions,
    # but exclude unrelated external matrices and writes that leave all cell states unchanged.
    external = {t['row']['id'] for t in tasks if t['external']}
    rows = [(k,s.get('status'),s.get('updated_at_unix'),s.get('receipts'))
            for k,s in sorted(queue.items()) if k not in external]
    return hashlib.sha256(json.dumps(rows).encode()).hexdigest()


def owner_release_hint(tasks,args):
    """Upper bound for a waiting ticket only. Layer sharing prevents treating image sizes as free bytes."""
    for task in tasks:
        path = task['work']/'.task.lock'
        if task['external'] or not path.is_file():
            continue
        try:
            with path.open('rb') as lock:
                try:
                    fcntl.flock(lock,fcntl.LOCK_SH|fcntl.LOCK_NB)
                except BlockingIOError:
                    claim=read_if(task['work']/'image_ownership.json')
                    if claim.get('base') != task['image'] or claim.get('actor') != task['tag']:
                        continue
                    refs={task['tag']}
                    if claim.get('base_preexisted') is False:
                        refs.add(task['image'])
                    pending=refs & set(claim.get('pending_cleanup',[]))
                    inspected={ref:suite.image_info(ref) for ref in pending}
                    visible_size=max((img[1] for img in inspected.values() if img),default=0)
                    # Containerd can reclaim more unpacked snapshot space than image inspect
                    # reports. Use the suite's existing pull/staging estimates only to queue.
                    projection=0
                    if task['image'] in pending:
                        projection=4*task['meta']['compressed_layer_bytes']
                        if inspected.get(task['tag']):
                            projection+=int(args.actor_staging_gib*GIB)
                    return task['row']['id'], max(visible_size,projection)
        except READ_ERRORS:
            continue
    return None,0


def waiting_candidate(args, tasks, ledger, counts):
    queue=read_if(args.output/'queue.json')
    with try_lock(args.output/'.scheduler.lock') as free_primary:
        if not free_primary and ledger.get('last_primary_handoff')==primary_progress(queue,tasks):
            counts['yield_to_primary']+=1
            return None
    hint=None
    for task in tasks:
        key=task['row']['id']
        if task['external'] or (args.phase=='calibration' and task['row']['split']!='calibration'):
            continue
        prior=ledger['tasks'].get(key,{})
        try:
            state=recent_state(task,queue,prior)
            if state.get('status') not in RELEASED | pull_retry.PULL_OUTCOMES | {'infrastructure_review'}:
                continue
            kind=eligibility(task,state,args,ledger['control_upgrades'].get(key))
            if not waitable_backfill(state,kind):
                continue
            budget=resources(task,args,prior)
            can_fit=budget['ready']
            owner,reclaim=None,0
            if not can_fit and budget['data_free']>=budget['data_at_least']:
                if hint is None:
                    hint=owner_release_hint(tasks,args)
                owner,reclaim=hint
                can_fit=owner!=key and budget['docker_free']+reclaim>=budget['docker_at_least']
            if can_fit:
                return {'task':key,'admission':kind,'budget_before_wait':budget,
                        'current_owner':owner,'potential_release_bytes':reclaim}
            counts['insufficient_space']+=1
        except READ_ERRORS as error:
            counts['preview_review']+=1
            ledger['diagnostics'][key]=str(error)
    return None


def waitable_backfill(state,kind):
    status=state.get('status')
    if kind=='pull_retry':
        return status in RELEASED | pull_retry.PULL_OUTCOMES | {'infrastructure_review'}
    return kind in ('backfill','verifier_upgrade') and status in RELEASED


@contextmanager
def dispatch_slot(args,tasks,ledger,persist,counts):
    """Wait once behind an existing owner for one identified backfill, without holding a task lock."""
    with (args.output/'.dispatch.lock').open('a') as stream:
        try:
            suite.acquire_dispatch(args.output, stream, wait=False)
        except BlockingIOError:
            ticket=waiting_candidate(args,tasks,ledger,counts) if getattr(args,'queue_for_dispatch',False) else None
            if ticket is None:
                yield False,None
                return
            ledger['dispatch_wait']=dict(ticket,state='waiting',since=time.time())
            ledger['last_scan']={'at':time.time(),'state':'queued_for_dispatch','counts':dict(counts)}
            persist()
            print('queued_for_dispatch',ticket['task'],flush=True)
            suite.acquire_dispatch(args.output, stream)
            ledger['dispatch_wait'].update(state='acquired',acquired_at=time.time())
            persist()
            try:
                yield True,ticket['task']
            finally:
                ledger['dispatch_wait'].update(state='released',released_at=time.time())
                persist()
        else:
            yield True,None


def tick(args, tasks, ledger, persist):
    root = args.output
    counts = Counter()
    upgrades = ledger.setdefault('control_upgrades', {})
    with try_lock(root/'.suite.lock', fcntl.LOCK_SH) as modern:
        if not modern:
            return 'legacy_owner', counts
        with dispatch_slot(args,tasks,ledger,persist,counts) as (disk,queued_key):
            if not disk:
                return 'dispatch_busy', counts
            queue = read_if(root/'queue.json')
            if 'protocol_sha256' in ledger:
                require(suite.sha(root/'protocol.json')==ledger['protocol_sha256'],'frozen suite changed at admission')
            with try_lock(root/'.scheduler.lock') as free_primary:
                primary_active = not free_primary
            fair=primary_active and getattr(args,'queue_for_dispatch',False)
            progress=primary_progress(queue,tasks) if fair else None
            if fair and ledger.get('last_primary_handoff')==progress:
                return 'yield_to_primary',counts
            if fair and queued_key:
                ledger['last_primary_handoff']=progress
            candidates = {'backfill':[], 'unvisited':[]}
            observations = {}
            for task in tasks:
                key = task['row']['id']
                if args.phase == 'calibration' and task['row']['split'] != 'calibration':
                    continue
                prior = ledger['tasks'].get(key,{})
                try:
                    state = recent_state(task,queue,prior) if not task['external'] else {}
                    kind = eligibility(task,state,args,upgrades.get(key))
                except READ_ERRORS as error:
                    kind = 'evidence_review'
                    counts[kind] += 1
                    ledger['diagnostics'][key] = str(error)
                    observations[key] = {'status':kind,'evidence':str(task['work'])}
                    continue
                counts[kind] += 1
                observations[key] = {'status':kind,'evidence':state.get('evidence') or task['external'] or str(task['matrix'])}
                if kind in ('verifier_upgrade','control_review'):
                    controls = sorted((task['work']/'controls').glob('attempt-*'))
                    if controls:
                        observations[key]['evidence'] = str(controls[-1])
                group = 'backfill' if kind in ('verifier_upgrade','pull_retry') else kind
                if queued_key and (key!=queued_key or not waitable_backfill(state,kind)):
                    continue
                if group in candidates and (not primary_active or group == 'backfill'):
                    candidates[group].append((task,kind))
            ledger['observations'] = observations
            order = ('unvisited','backfill') if ledger['backfill_streak'] >= 2 else ('backfill','unvisited')
            for kind in order:
                for task,admission in candidates[kind]:
                    key, work = task['row']['id'], task['work']
                    work.mkdir(parents=True,exist_ok=True)
                    with try_lock(work/'.task.lock') as owned:
                        if not owned:
                            counts['task_busy'] += 1
                            continue
                        prior = ledger['tasks'].get(key,{})
                        try:
                            budget = resources(task,args,prior)
                        except READ_ERRORS as error:
                            ledger['diagnostics'][key] = str(error)
                            counts['resource_review'] += 1
                            continue
                        if not budget['ready']:
                            counts['insufficient_space'] += 1
                            ledger['space'][key] = budget
                            continue
                        ledger['space'].pop(key,None)
                        task_args = copy.copy(args)
                        task_args.retry_controls = admission == 'verifier_upgrade'
                        previous = recent_state(task,queue,prior)
                        if admission=='pull_retry':
                            # Save the legacy command witness before saving a new running state.
                            proof=suite.pull_admission(task['row'],task['image'],work,task['matrix'],task_args,
                                                       previous,bind=True)
                            if not proof or proof['disposition']!='retry':
                                counts['pull_review']+=1
                                continue
                        attempts = sorted((work/'controls').glob('attempt-*'))
                        if task_args.retry_controls:
                            # Every previous local pair failed v1. Only this new pair may admit the candidate.
                            task_args.reuse_controls = []
                            old = attempts[-1]
                            upgrades[key] = {'from':LEGACY_VERIFIER,'to':CURRENT_VERIFIER,'status':'reserved',
                                'previous':str(old),'previous_sha256':{k:suite.sha(old/k/'result.json') for k in ('oracle','nop')},
                                'new':str(old.parent/f'attempt-{len(attempts)+1:03d}'),'at':time.time()}
                        elif attempts and not (task['matrix']/'protocol.json').exists():
                            task_args.reuse_controls = [attempts[-1], *args.reuse_controls]
                        def save(state):
                            ledger['tasks'][key] = {'at':time.time(),'state':state,'admission':budget}
                            persist()
                        # Persist intent before controls or candidates. A killed supervisor cannot
                        # silently rerun a task without independently inspecting its original receipts.
                        if fair:
                            ledger['last_primary_handoff']=progress
                        save({'status':'interrupted_recovery','matrix':str(task['matrix'])})
                        try:
                            outcome = suite.run_task(task['row'],task['image'],task['meta'],work,task['matrix'],
                                                     task['tag'],task_args,save,previous)
                        except (OSError,ValueError,RuntimeError,KeyError) as error:
                            outcome = {'status':'infrastructure_review','error':str(error),'matrix':str(task['matrix'])}
                        ledger['tasks'][key] = {'at':time.time(),'state':outcome,'admission':budget}
                        if outcome['status'] in DISK:
                            ledger['tasks'][key]['disk_gate'] = next_gate(budget,outcome,shutil.disk_usage(work).free)
                        if task_args.retry_controls:
                            new = Path(upgrades[key]['new'])
                            if new.exists():
                                upgrades[key]['status'] = 'recorded' if all((new/k/'result.json').is_file()
                                    for k in ('oracle','nop')) else 'partial_controls'
                            else:
                                upgrades[key]['status'] = 'deferred_before_controls' if outcome['status'] in DISK else 'needs_review'
                            upgrades[key]['outcome'] = outcome['status']
                        ledger['backfill_streak'] = ledger['backfill_streak'] + 1 if kind=='backfill' else 0
                        persist()
                        print(key,outcome['status'],flush=True)
                        return 'dispatched', counts
            if queued_key:
                # Only this handoff's named task was considered for dispatch. Independent work
                # may still be waiting even if this specific task was completed by its owner.
                return 'handoff_deferred',counts
            if primary_active:
                return 'primary_owns_forward_pass', counts
            if not any(candidates.values()) and not any(counts[k] for k in ('native_active','task_busy','pull_backoff')):
                return 'exhausted', counts
            return 'waiting', counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output',type=Path,required=True,help='existing frozen run_suite output')
    parser.add_argument('--checkout',type=Path,default=suite.SOURCE)
    parser.add_argument('--image-lock',type=Path,default=suite.IMAGE_LOCK)
    parser.add_argument('--phase',choices=('all','calibration'),default='all')
    parser.add_argument('--reuse-controls',action='append',type=Path,default=[])
    parser.add_argument('--docker-disk',type=Path,default=Path('/'))
    parser.add_argument('--prefetch-cache',type=Path,help='consume verified frozen OCI images from this local cache')
    parser.add_argument('--reserve-gib',type=float,default=8)
    parser.add_argument('--actor-staging-gib',type=float,default=2)
    parser.add_argument('--data-reserve-gib',type=float,default=5)
    parser.add_argument('--workers',type=int,default=2)
    parser.add_argument('--verifier-timeout',type=int,default=3000)
    parser.add_argument('--image-pull-timeout',type=int,default=image_acquisition.DEFAULT_PULL_TIMEOUT,
                        help='official Docker image download timeout in seconds (default 7200)')
    parser.add_argument('--wiretap-root',type=Path,default=Path('/data/kiana-evals/wiretap/isolated-actors-dec01'))
    parser.add_argument('--env-file',type=Path,default=Path('/data/kiana-evals/eval.env'))
    parser.add_argument('--poll-seconds',type=int,default=120)
    parser.add_argument('--queue-for-dispatch',action='store_true',
                        help='wait on the native dispatch flock for one evidenced backfill; recheck eligibility and disk after handoff')
    parser.add_argument('--once',action='store_true',help='carry out at most one admission scan')
    args = parser.parse_args()
    if min(args.reserve_gib,args.actor_staging_gib,args.data_reserve_gib)<0 or min(args.workers,args.verifier_timeout,args.image_pull_timeout,args.poll_seconds)<1:
        parser.error('invalid resource or polling limits')
    os.umask(0o077)
    args.output=args.output.resolve()
    args.checkout=args.checkout.resolve()
    tasks, digest = load_protocol(args)
    require(args.wiretap_root.is_dir() and args.env_file.is_file(), 'supply the original wiretap root and gateway credentials')
    path = args.output/'recovery.json'
    with try_lock(args.output/'.recovery.lock') as owner:
        require(owner, 'another recovery supervisor is running')
        ledger = read_if(path) or dict(protocol_sha256=digest, tasks={}, diagnostics={}, space={}, backfill_streak=0)
        require(ledger['protocol_sha256'] == digest, 'recovery ledger belongs to a different protocol')
        trace_root = str(args.wiretap_root.resolve())
        require(ledger.setdefault('wiretap_root',trace_root) == trace_root,'original wiretap root changed')
        def persist():
            suite.atomic_json(path,ledger)
        previous_wait = ledger.get('dispatch_wait',{})
        if previous_wait.get('state') in ('waiting','acquired'):
            # This process holds the exclusive supervisor lock. Its predecessor's flock cannot
            # carry over to it. Rebuild admission from current receipts and disk on the next tick.
            previous_wait.update(state='interrupted',observed_at_restart=time.time())
            persist()
        while True:
            require(suite.sha(args.output/'protocol.json') == digest,'frozen suite changed while recovering')
            state, counts = tick(args,tasks,ledger,persist)
            ledger['last_scan'] = {'at':time.time(),'state':state,'counts':dict(counts)}
            persist()
            print(state,dict(counts),flush=True)
            if state=='exhausted' or args.once:
                return
            # Yield the global dispatch lock between every admission, especially to the normal forward pass.
            time.sleep(1 if state=='dispatched' else args.poll_seconds)


if __name__ == '__main__':
    main()
