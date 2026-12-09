"""Schedule frozen SWE Pro tasks in order, with local controls and six paired candidates.

  python3 run_suite.py --output /data/kiana-evals/runs/swe-pro-six-high-v1 \
    --reuse-controls /data/kiana-evals/runs/swe-pro-v2-nodebb-controls-a \
    --reuse-matrix /data/kiana-evals/runs/swe-pro-nodebb-six-high-dec01-a

Default scope is the six calibration tasks. Resume with the same output and
--phase all to add the 60 formal tasks. Explicitly registered external matrices
are observed only. Existing receipts and submitted patches are never rerun.
"""
import argparse
from contextlib import contextmanager, ExitStack
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time

from prepare import IMAGE_LOCK, REGISTRY, SELECTION, SOURCE, atomic_json, read_lock, verify_inputs
from controls import run_control
from control_queue import verified_pair
import image_acquisition
import cache_import
import pull_retry
import public_verifier

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / 'tools'))
from eval_manifest import generate_plan, reconcile

PRODUCTS = ['kiana', 'codex', 'claude-code']
MODELS = ['workbuddy/deepseek-v4.1-flash', 'workbuddy/glm-5.3-flash']


def read(path):
    return json.loads(path.read_text())


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def image_info(image):
    p = subprocess.run(['docker','image','inspect','--format','{{.Id}} {{.Size}}',image],
                       capture_output=True,text=True)
    if p.returncode:
        if 'no such' in p.stderr.lower():
            return None
        raise RuntimeError(p.stderr.strip())
    id_,size=p.stdout.split()
    return id_,int(size)


def external_matrices(paths, rows):
    assignments={}
    for arg in paths:
        if '=' in arg:
            key,name=arg.split('=',1)
            loc=Path(name).resolve()
        else:
            loc=Path(arg).resolve()
            protocol=loc/'protocol.json'
            if protocol.exists():
                key=read(protocol)['plan']['trials'][0]['task']
            elif loc.name.startswith('swe-pro-nodebb-'):
                key=next(r['id'] for r in rows if r['project']=='NodeBB/NodeBB' and r['split']=='calibration')
            else:
                raise ValueError('register a not-yet-started external matrix as TASK_ID=PATH')
        if key in assignments or key not in {r['id'] for r in rows}:
            raise ValueError(f'invalid external matrix task: {key}')
        assignments[key]=loc
    return assignments


def matrix_rows(directory, row, image):
    protocol=directory/'protocol.json'
    if not protocol.is_file():
        return []
    frozen=read(protocol)
    plan=frozen['plan']
    expected={(p,m) for p in PRODUCTS for m in MODELS}
    actual={(r['product'],r['condition']) for r in plan['trials']}
    if (frozen['effort']!='high' or frozen['official_image']!=image or
        frozen['task_tree']!=row['task_tree'] or actual!=expected or len(plan['trials'])!=6 or
        any(r['task']!=row['id'] or r['repeat']!=1 for r in plan['trials'])):
        raise ValueError(f'{directory}: incompatible protocol')
    rows=[]
    for cell in plan['trials']:
        file=directory/cell['trial_id']/'receipt.json'
        if file.is_file():
            rec=read(file)
            if rec['trial_id']!=cell['trial_id']:
                raise ValueError(f'{file}: receipt ID mismatch')
            rows.append((cell,rec))
    reconcile(plan,[r for _,r in rows])
    return rows


def pending_cleanup(work, claim):
    if 'pending_cleanup' not in claim:
        # First calibration runs issued a cleanup receipt without storing the
        # outstanding references in the ownership record.
        prior = work / 'cleanup.json'
        images = [claim['actor']] if claim['base_preexisted'] else [claim['actor'], claim['base']]
        if prior.is_file():
            notes = read(prior)['retained']
            images = [image for image in images if any(n.startswith(image + ':') for n in notes)]
        claim['pending_cleanup'] = images
    return claim['pending_cleanup']


def claim_images(work, base, tag):
    """Record prior existence before acquisition. A resumed owner can retire its tags."""
    path=work/'image_ownership.json'
    if path.is_file():
        result=read(path)
        if result['base']!=base or result['actor']!=tag:
            raise ValueError('image ownership disagrees with frozen task')
        if pending_cleanup(work, result):
            return result
    if image_info(tag):
        raise ValueError(f'unexpected actor image under new run-owned tag {tag}')
    existed = bool(image_info(base))
    result = {'base': base, 'base_preexisted': existed, 'actor': tag,
              'pending_cleanup': [tag] if existed else [tag, base]}
    atomic_json(path,result)
    return result


def retire(work, claim):
    # Remember successful releases across restarts. A later independent pull
    # of the same digest doesn't belong to the completed task.
    notes = []
    for image in list(pending_cleanup(work, claim)):
        if image_info(image) is not None:
            proc = subprocess.run(['docker', 'image', 'rm', image], capture_output=True, text=True)
            if proc.returncode:
                notes.append(f'{image}: {proc.stderr.strip()}')
                continue
        claim['pending_cleanup'].remove(image)
        atomic_json(work / 'image_ownership.json', claim)
    return notes


def matrix_active(matrix):
    marker = matrix / '.lock'
    if not marker.exists():
        return False
    with marker.open('r') as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_SH | fcntl.LOCK_NB)
        except BlockingIOError:
            return True
    return False


@contextmanager
def coordinator(root, only_task):
    """Share the new dispatch protocol; detect an older, exclusive, one-pass scheduler."""
    with ExitStack() as stack:
        gate = stack.enter_context((root / '.suite.lock').open('a'))
        try:
            fcntl.flock(gate, fcntl.LOCK_SH | fcntl.LOCK_NB)
        except BlockingIOError:
            if not only_task:
                raise
            yield True
            return
        if not only_task:
            leader = stack.enter_context((root / '.scheduler.lock').open('a'))
            fcntl.flock(leader, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield False


def acquire_dispatch(root, disk, *, wait=True):
    """Hold admission order while waiting, then release it for the next coordinator."""
    flags = fcntl.LOCK_EX if wait else fcntl.LOCK_EX | fcntl.LOCK_NB
    with (root/'.dispatch-admission.lock').open('a') as admission:
        fcntl.flock(admission, flags)
        fcntl.flock(disk, flags)


@contextmanager
def task_dispatch(root, work):
    with (root / '.dispatch.lock').open('a') as disk, (work / '.task.lock').open('a') as task:
        acquire_dispatch(root, disk)
        fcntl.flock(task, fcntl.LOCK_EX)
        yield


def check_legacy_turn(ordered, key, states, work, matrix, image, tag):
    """A legacy pass can safely coexist only after it demonstrably released this task."""
    ids = [r['id'] for r in ordered]
    state = states.get(key, {})
    later = ids[ids.index(key) + 1:]
    if (state.get('status') != 'matrix_incomplete' or state.get('matrix') != str(matrix)
            or state.get('receipts') != 0 or not any(
                states.get(item, {}).get('status') == 'running_controls_or_matrix' for item in later)):
        raise ValueError('legacy suite has not demonstrated that it passed the selected task')
    claim = read(work / 'image_ownership.json')
    if (claim.get('base') != image or claim.get('actor') != tag or claim.get('pending_cleanup') != []
            or read(work / 'cleanup.json').get('retained') != []
            or not verified_pair(Path(state['controls']), key, image) or matrix_active(matrix)):
        raise ValueError('legacy task has outstanding ownership, controls, or an active matrix')
    if not (matrix / 'protocol.json').exists() and any(p.name not in {'.lock', 'seed'} for p in matrix.iterdir()):
        raise ValueError('unbound matrix contains previous candidate evidence')


def recover_interrupted(matrix, row, image, wiretap_root=None):
    if not (matrix/'protocol.json').exists():
        return []
    with (matrix/'.lock').open('a') as lock:
        fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        matrix_rows(matrix,row,image)
        empty, recoverable = [], []
        for cell in read(matrix/'protocol.json')['plan']['trials']:
            out=matrix/cell['trial_id']
            if (out/'receipt.json').exists() or (out/'submitted.json').exists():
                continue
            tag = cell['product']+'__'+cell['trial_id']
            # A Docker CLI can keep spending and writing its mounted workspace
            # after its Python coordinator and matrix lock have disappeared.
            if (out.is_dir() and any(out.iterdir())) or (wiretap_root and (wiretap_root/tag).exists()):
                recoverable.append(cell['trial_id'])
            elif out.is_dir():
                empty.append(out)
        if recoverable:
            return recoverable
        for out in empty:
            atomic_json(out/'receipt.json',{'trial_id':out.name,'attempt':1,'status':'unclassified_error',
                'reward':None,'cost_usd':None,'evidence':str(out),'reason':'interrupted_before_submission'})
    return []

    
def compact_scored_workspaces(matrix, row, image):
    """Only discard reproducible successful working trees after independent evidence validation."""
    linked = matrix_rows(matrix, row, image)
    if len(linked) != 6:
        return
    cleared = []
    retained = []
    for cell, receipt in linked:
        out = matrix / cell['trial_id']
        submission = out / 'submitted.json'
        patch = out / 'candidate.patch'
        grade = out / 'grade' / 'result.json'
        if (receipt['status'] != 'completed' or receipt.get('reward') != 1
                or not receipt.get('profile_observed') or not submission.is_file()
                or not patch.is_file() or not grade.is_file() or read(grade).get('reward') != 1
                or read(submission).get('patch_sha256') != receipt.get('patch_sha256')
                or sha(patch) != receipt.get('patch_sha256')):
            retained.append(cell['trial_id'])
            continue
        workspace = out / 'actor' / 'workspace'
        if workspace.exists():
            if workspace.resolve() != matrix.resolve() / cell['trial_id'] / 'actor' / 'workspace':
                raise ValueError(f'unexpected workspace path: {workspace}')
            shutil.rmtree(workspace)
        cleared.append(cell['trial_id'])
    seed = matrix / 'seed'
    # Preserve the common checkout whenever any cell still needs failure review.
    if not retained and seed.exists():
        if seed.resolve() != matrix.resolve() / 'seed':
            raise ValueError(f'unexpected seed path: {seed}')
        shutil.rmtree(seed)
    atomic_json(matrix / 'retention.json', {'verified_and_compacted': cleared, 'retained_for_review': retained})


def execute(row, image, image_meta, work, matrix, tag, args):
    key=row['id']
    claim=claim_images(work,image,tag)
    status={'matrix':str(matrix)}
    try:
        controls=work/'controls'
        prior=sorted(controls.glob('attempt-*'))
        registered=(work/public_verifier.NAME).exists()
        if registered:
            reg,binding=public_verifier.read_registration(work,key,image)
            if Path(reg["matrix"])!=matrix.resolve() or reg["actor_network"]!=args.network:
                raise ValueError("registered matrix or actor network changed")
            status["verifier_registration_sha256"]=binding
            fresh=Path(reg["controls"])
            verified=None
            if fresh.exists():
                try:
                    verified,_,_=public_verifier.validated_pair(work,key,image)
                except (OSError,ValueError,KeyError,TypeError):
                    return {**status,'status':'control_review','evidence':str(fresh)}
        else:
            candidates=[p.resolve() for p in args.reuse_controls]+prior
            verified=next((p for p in candidates if verified_pair(p,key,image)),None)
            if verified is None and prior and not args.retry_controls:
                return {**status,'status':'control_review','evidence':str(prior[-1])}
            fresh=controls/f'attempt-{len(prior)+1:03d}'
        reserve=args.reserve_gib*1024**3
        compressed=image_meta['compressed_layer_bytes']
        free=shutil.disk_usage(args.docker_disk).free
        installed=image_info(image)
        need=4*compressed if installed is None else 0
        if free < reserve+need or shutil.disk_usage(work).free<args.data_reserve_gib*1024**3:
            return {**status,'status':'awaiting_disk','docker_free_bytes':free,'estimated_pull_bytes':need}
        if installed is None:
            timeout=getattr(args,'image_pull_timeout',image_acquisition.DEFAULT_PULL_TIMEOUT)
            cache=getattr(args,'prefetch_cache',None)
            if not cache_import.consume(cache,work,key,image,image_meta,timeout):
                # A failed local import may have unpacked blobs into Docker's store.
                if cache is not None:
                    free=shutil.disk_usage(args.docker_disk).free
                    if free<reserve+need or shutil.disk_usage(work).free<args.data_reserve_gib*1024**3:
                        return {**status,'status':'awaiting_disk','docker_free_bytes':free,'estimated_pull_bytes':need}
                acquired=image_acquisition.pull(work,image,timeout)
                if acquired['status']!='succeeded':
                    failure={'timeout':'image_pull_timeout','transient_error':'image_pull_transient_error'}
                    evidence=work/'image-pull'/f"attempt-{acquired['attempt']:03d}.json"
                    return {**status,'status':failure.get(acquired['status'],'image_pull_review'),
                            'image_pull_evidence':str(evidence),'image':image,'stage':'image_pull'}
        if verified is None:
            controls.mkdir(exist_ok=True)
            verified=fresh
            options={"registration":work} if registered else {}
            results=[run_control(args.checkout/'v2/tasks'/key,image,k,verified/k,args.verifier_timeout,**options) for k in ('oracle','nop')]
            if not all(results):
                return {**status,'status':'control_mismatch','evidence':str(verified)}
            if registered:
                public_verifier.validated_pair(work,key,image)
        status['controls']=str(verified)
        free=shutil.disk_usage(args.docker_disk).free
        # New actors share the upstream layers. Only the archived, already-frozen
        # scratch recipe duplicates the task filesystem while flattening.
        protocol = matrix / 'protocol.json'
        flattened = protocol.exists() and read(protocol).get('actor_recipe_sha256') == sha(HERE / 'Dockerfile.actor')
        need = args.actor_staging_gib * 1024**3
        if flattened:
            need += image_info(image)[1]
        if not image_info(tag) and free<reserve+need:
            return {**status,'status':'awaiting_actor_disk','docker_free_bytes':free,'estimated_build_bytes':need}
        command=[sys.executable,'-B',str(HERE/'run_matrix.py'),'--checkout',str(args.checkout),'--output',str(matrix),
                 '--controls',str(verified),'--workers',str(args.workers),'--timeout',str(args.timeout),
                 '--tools-image',args.tools_image,'--actor-tag',tag,'--base-url',args.base_url,
                 '--network',args.network,'--env-file',str(args.env_file),'--wiretap-root',str(args.wiretap_root)]
        with (work/'matrix.log').open('a') as log:
            proc=subprocess.run(command,stdout=log,stderr=subprocess.STDOUT)
        status['matrix_exit']=proc.returncode
        count=len(matrix_rows(matrix,row,image))
        if count==6:
            compact_scored_workspaces(matrix,row,image)
        return {**status,'status':'receipted' if count==6 else 'matrix_incomplete','receipts':count}
    finally:
        issues=retire(work, claim)
        atomic_json(work/'cleanup.json',{'retained':issues})


def schedule(args):
    public=getattr(args,"verifier_profile",None)=="upstream-public"
    proof_hash=getattr(args,"public_review_sha256",None)
    if proof_hash is not None and (not public or not re.fullmatch("[0-9a-f]{64}",proof_hash)):
        raise ValueError("an exact public review SHA requires --verifier-profile upstream-public")
    if public and (not args.only_task or not args.retry_controls):
        raise ValueError("--verifier-profile upstream-public requires --only-task and --retry-controls")
    selection=read(SELECTION)
    args.checkout=args.checkout.resolve()
    verify_inputs(args.checkout,selection)
    locked=read_lock(selection,args.image_lock)
    root=args.output.resolve()
    root.mkdir(parents=True,exist_ok=True,mode=0o700)
    with coordinator(root, args.only_task) as legacy:
        ordered=[row for split in ('calibration','formal') for row in selection['tasks'] if row['split']==split]
        if any(r['id'] not in locked for r in ordered):
            raise ValueError('incomplete image lock; run prepare.py --freeze-images')
        protocol=root/'protocol.json'
        if args.only_task:
            if args.only_task not in locked or not protocol.is_file():
                raise ValueError('--only-task requires a selected task and a pre-existing frozen suite')
            if not args.reuse_matrix:
                args.reuse_matrix=[f'{k}={v}' for k,v in read(protocol)['external_matrices'].items()]
        external=external_matrices(args.reuse_matrix,ordered)
        if public and args.only_task in external:
            raise ValueError("cannot register public grading for an externally owned matrix")
        suites=[dict(suite='swe-pro-v2-'+split,tasks=[r['id'] for r in ordered if r['split']==split],
                     conditions=MODELS,repeats=1) for split in ('calibration','formal')]
        plan=generate_plan(dict(run_id=root.name,products=PRODUCTS,suites=suites))
        identity={'source':selection['revision'],'plan':plan,'effort':'high','tools_image':args.tools_image,
                  'network':args.network,'gateway':args.base_url,'timeout':args.timeout,
                  'images':{r['id']:locked[r['id']]['image_digest'] for r in ordered},
                  'external_matrices':{k:str(v) for k,v in external.items()}}
        if protocol.exists() and read(protocol)!=identity:
            raise ValueError('suite protocol changed; use the original run settings')
        if not protocol.exists():
            atomic_json(protocol,identity)
        master_ids={(r['task'],r['product'],r['condition']):r['trial_id'] for r in plan['trials']}
        states=read(root/'queue.json') if (root/'queue.json').exists() else {}
        source_tag=hashlib.sha256(str(root).encode()).hexdigest()[:12]
        def task_paths(row):
            short=hashlib.sha256(row['id'].encode()).hexdigest()[:16]
            work=root/'tasks'/short
            return work,external.get(row['id'],work/f'{root.name}-{short}'),f'kiana-swe-pro-actor:{source_tag}-{short}'
        def report():
            if args.only_task:
                return
            receipts=[]
            for row in ordered:
                _,matrix,_=task_paths(row)
                image=REGISTRY+'@'+locked[row['id']]['image_digest']
                linked=matrix_rows(matrix,row,image)
                if linked and (row['id'] in external or len(linked)==6):
                    states[row['id']]={'status':'receipted' if len(linked)==6 else 'external_pending',
                                      'matrix':str(matrix),'receipts':len(linked)}
                for cell,result in linked:
                    receipts.append({**result,'source_trial_id':cell['trial_id'],'source_matrix':str(matrix),
                                     'trial_id':master_ids[row['id'],cell['product'],cell['condition']]})
            atomic_json(root/'queue.json',states)
            atomic_json(root/'execution_report.json',reconcile(plan,receipts))
        report()
        for row in ordered:
            if args.only_task and args.only_task!=row['id']:
                continue
            if not args.only_task and args.phase=='calibration' and row['split']=='formal':
                break
            key=row['id']
            work,matrix,tag=task_paths(row)
            image=REGISTRY+'@'+locked[key]['image_digest']
            if key in external:
                if args.only_task:
                    raise ValueError('external matrix is owned by its registered runner')
                states.setdefault(key,{'status':'external_pending','matrix':str(matrix)})
                continue
            work.mkdir(parents=True,exist_ok=True)
            with task_dispatch(root, work):
                if legacy:
                    states = read(root/'queue.json')
                    check_legacy_turn(ordered,key,states,work,matrix,image,tag)
                def save(state):
                    states[key]={**state,'updated_at_unix':time.time()}
                    if args.only_task:
                        atomic_json(work/'targeted_run.json',{'task':key,'image':image,**states[key]})
                    report()
                if public:
                    task=args.checkout/"v2/tasks"/key
                    proof=None
                    if proof_hash:
                        import review_public_controls
                        proof=review_public_controls.eligibility(work,row,image,matrix,task,args.wiretap_root)
                        if review_public_controls.proof_sha(proof)!=proof_hash:
                            raise ValueError("public verifier eligibility evidence changed since scan")
                    public_verifier.register(work,row,image,matrix,task,args.wiretap_root,review=proof)
                state = run_task(row,image,locked[key],work,matrix,tag,args,save,states.get(key,{}))
                save(state)
            print(row['split'],key,state['status'],flush=True)
        report()
        selected = [args.only_task] if args.only_task else [
            r['id'] for r in ordered if args.phase=='all' or r['split']=='calibration']
        return int(any(states.get(key,{}).get('status')!='receipted' for key in selected))


def pull_admission(row,image,work,matrix,args,previous,*,bind=False):
    if not (work/'image-pull').is_dir() and previous.get('status') not in pull_retry.PULL_OUTCOMES and (
            pull_retry.legacy_timeout(previous,image) is None):
        return None
    trials=generate_plan(dict(run_id=matrix.name,products=PRODUCTS,suites=[dict(
        suite='swe-pro-v2-'+row['split'],tasks=[row['id']],conditions=MODELS,repeats=1)]))['trials']
    return pull_retry.admission(row,image,work,matrix,args,trials,previous,bind=bind)


def run_task(row, image, image_meta, work, matrix, tag, args, save, previous=None):
    if matrix_active(matrix):
        return {'status':'matrix_active', 'matrix':str(matrix)}
    try:
        recoverable = recover_interrupted(matrix,row,image,getattr(args,'wiretap_root',None))
    except BlockingIOError:
        return {'status':'matrix_active','matrix':str(matrix)}
    if recoverable:
        return {'status':'native_unfinished','matrix':str(matrix),'trial_ids':recoverable}
    if len(matrix_rows(matrix,row,image))==6:
        compact_scored_workspaces(matrix,row,image)
        if (work/'image_ownership.json').exists():
            notes=retire(work, read(work/'image_ownership.json'))
            atomic_json(work/'cleanup.json',{'retained':notes})
        return {'status':'receipted','matrix':str(matrix),'receipts':6}
    try:
        # A full pass and an --only-task pass publish separate views. Preserve an exact
        # old timeout from either view before this owner can replace the state with "running".
        for path, is_queue in ((work/'targeted_run.json',False),(args.output/'queue.json',True)):
            if not path.is_file():
                continue
            old=read(path)
            old=old.get(row['id'],{}) if is_queue else old
            if (old.get('task',row['id'])==row['id'] and old.get('matrix')==str(matrix)
                    and pull_retry.legacy_timeout(old,image) is not None):
                pull_admission(row,image,work,matrix,args,old,bind=True)
        retry=pull_admission(row,image,work,matrix,args,previous or {},bind=True)
    except (ValueError,OSError,KeyError,TypeError) as exc:
        return {'status':'image_pull_review','matrix':str(matrix),'reason':type(exc).__name__}
    if retry and retry['disposition']!='retry':
        outcome={'exhausted':'image_pull_retries_exhausted','review':'image_pull_review',
                 'backoff':'image_pull_timeout' if retry.get('pull_status')=='timeout' else 'image_pull_transient_error'}
        return {**retry,'status':outcome[retry['disposition']],'matrix':str(matrix)}
    save({'status':'running_controls_or_matrix', 'matrix':str(matrix)})
    try:
        return execute(row,image,image_meta,work,matrix,tag,args)
    except (OSError,ValueError,RuntimeError,subprocess.SubprocessError) as exc:
        return {'status':'infrastructure_review','error':f'{type(exc).__name__}: {exc}','matrix':str(matrix)}


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--checkout',type=Path,default=SOURCE)
    parser.add_argument('--output',type=Path,required=True)
    parser.add_argument('--phase',choices=['calibration','all'],default='calibration')
    parser.add_argument('--only-task',metavar='TASK_ID',help='run one registered task in the existing complete protocol')
    parser.add_argument('--image-lock',type=Path,default=IMAGE_LOCK)
    parser.add_argument('--reuse-matrix',action='append',default=[],metavar='[TASK_ID=]DIR')
    parser.add_argument('--reuse-controls',action='append',type=Path,default=[])
    parser.add_argument('--retry-controls',action='store_true')
    parser.add_argument('--verifier-profile',choices=['upstream-public'],
                        help='register public bridge for the upstream-declared verifier of a single unstarted task')
    parser.add_argument('--public-review-sha256',help='recheck a read-only v2 double-negative eligibility proof under dispatch locks')
    parser.add_argument('--docker-disk',type=Path,default=Path('/'))
    parser.add_argument('--prefetch-cache',type=Path,help='consume verified frozen OCI images from this local cache')
    parser.add_argument('--reserve-gib',type=float,default=8)
    parser.add_argument('--actor-staging-gib',type=float,default=2)
    parser.add_argument('--data-reserve-gib',type=float,default=5)
    parser.add_argument('--workers',type=int,default=2)
    parser.add_argument('--timeout',type=int,default=3000)
    parser.add_argument('--verifier-timeout',type=int,default=3000)
    parser.add_argument('--image-pull-timeout',type=int,default=image_acquisition.DEFAULT_PULL_TIMEOUT,
                        help='official Docker image download timeout in seconds (default 7200)')
    parser.add_argument('--tools-image',default='kiana-eval-native:20261201')
    parser.add_argument('--network',default='kiana-eval-actors')
    parser.add_argument('--wiretap-root',type=Path,default='/data/kiana-evals/wiretap/isolated-actors-dec01')
    parser.add_argument('--base-url',default='http://172.23.0.1:3437')
    parser.add_argument('--env-file',type=Path,default='/data/kiana-evals/eval.env')
    args=parser.parse_args()
    if any(v<0 for v in (args.reserve_gib,args.actor_staging_gib,args.data_reserve_gib)) or args.workers<1 or min(args.timeout,args.verifier_timeout,args.image_pull_timeout)<1:
        parser.error('invalid resource limits')
    os.umask(0o077)
    raise SystemExit(schedule(args))
