"""Recover the three named GLM worktrees without presenting a later artifact as an on-time submission."""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time

import cache_import
import controls
from prepare import IMAGE_LOCK, SELECTION, read_lock
import public_verifier
from eval_manifest import index_plan
from harbor_snapshot import task_sha256

ROOT=Path('/data/kiana-evals/runs/swe-pro-six-high-suite-dec01')
WORK=ROOT/'tasks/03f203cc93b17365'
MATRIX=WORK/(ROOT.name+'-03f203cc93b17365')
DEFAULT=ROOT.parent/'swe-pro-nodebb-00c70-glm-retained-review-a'
WIRE=Path('/data/kiana-evals/wiretap/isolated-actors-dec01')
TASK='instance_NodeBB__NodeBB-00c70ce7b0541cfc94afe567921d7668cdc8f4ac-vnan'
IMAGE='ghcr.io/scaleapi/swe-bench_pro-v2@sha256:59acd02e331ac2cd1fb9f3d4d72e8922b01b4e7c1dc1e9130c3cd2cf44c9786d'
REG_SHA='18cda466e53493768598bc9b6060c491db70e706d5a4b38398fa986a960ac60a'
MATRIX_SHA='7b5e992477ad52d521b5a7eb498ac17c76b4321bdbd32e6e977eb8432610e36d'
SEED_HEAD='0bdd3885fd6f0027c77e29a7bf8d18d4d34de811'
SEED_CONFIG='cfe7ba1238c9a78be7535d7c63bcaf5a4d5011d46b07c9b45d3bbf7d6c312dfe'
CELLS={
    'kiana': ('74269abeb7a2e185ced15bab49a5ba91cf32dced34c50d5b9e51b27310cc6901',
              'a1cab329835733626a892952a9f76b413d9a055b9a8d508c21c1f3642e05ca18',
              'd8d7682af5402163f81803ceba4fb20b8e648f0d8239c64477a4bb1f80278d0e'),
    'codex': ('ec2c8088ede00a57d6e190e94b0dd1e8f6c4792892b73c68e0f243199b5f9cb0',
              'fd7777a8ec2c03e4a60d26eb688d6c98f4e7ae380a1c9e38f8ddb0210c9c4586',
              '899813d19fb08da5e1452f372c12a7288ccb104eb4981af75edf87139e422213'),
    'claude-code': ('7bdbb3a5767cc36ac974a0ac51f69f9152a1b192780e15a1b2fe7b6fec63444e',
              'f895d184c5e60b1bfcf0867a8de343acfe2d1252217e4de4a2b8d5505a045c93',
              hashlib.sha256(b'').hexdigest()),
}
# The two states are independent. Neither a recovered score nor a missing
# deliverable establishes whether the original actor completed before its deadline.
ORIGINAL={'status':'unclassified_error','reason':'interrupted_before_submission','on_time':None,
          'submitted_at_unix':None,'reward':None}


def check(ok,why):
    if not ok:
        raise ValueError(why)


def digest(path):
    check(path.is_file() and path==path.resolve(),'missing or redirected evidence')
    return hashlib.sha256(path.read_bytes()).hexdigest()


def read(path):
    digest(path)
    return json.loads(path.read_bytes())


def emit(path,value):
    with path.open('x') as stream:
        json.dump(value,stream,indent=2,allow_nan=False)
        stream.write('\n')


def sources():
    check(digest(MATRIX/'protocol.json')==MATRIX_SHA and digest(WORK/public_verifier.NAME)==REG_SHA,
          'frozen matrix or registered protocol mismatch')
    reg,_=public_verifier.read_registration(WORK,TASK,IMAGE)
    ctl,pair,sha=public_verifier.validated_pair(WORK,TASK,IMAGE)
    m=read(MATRIX/'protocol.json')
    task=Path(reg['task_toml']).parent
    check(sha==REG_SHA and reg['matrix']==str(MATRIX) and m['official_image']==IMAGE and
          m['task_input_sha256']==task_sha256(task) and m['controls']==pair and m['verifier_registration_sha256']==sha,
          'official source or control mismatch')
    tr=index_plan(m['plan'])
    for product,(tid,rec_sha,_) in CELLS.items():
        row=tr[tid]
        loc=MATRIX/tid
        check(row['product']==product and row['condition']=='workbuddy/glm-5.3-flash' and row['task']==TASK
              and row['repeat']==1 and tid in reg['native_trial_ids'],'registered GLM identity mismatch')
        check(digest(loc/'receipt.json')==rec_sha and not any(os.path.lexists(loc/n) for n in
              ('submitted.json','candidate.patch','grade')),'original receipt or delivery changed')
        r=read(loc/'receipt.json')
        check((r['trial_id'],r['attempt'],r['status'],r['reason'],r['evidence'],r['reward'])==
              (tid,1,ORIGINAL['status'],ORIGINAL['reason'],str(loc),None),'invalid interruption receipt')
    return task, {name: {'path':str(ctl/name/'result.json'),'sha256':digest(ctl/name/'result.json')}
                  for name in ('oracle','nop')}


def extract(seed, workspace, seed_commit):
    check(seed==seed.resolve() and workspace==workspace.resolve() and seed.is_dir() and workspace.is_dir(),
          'missing or redirected source workspace')
    db=seed/'.git'
    check(digest(db/'config')==SEED_CONFIG and not any(p.is_symlink() for p in db.rglob('*'))
          and not (db/'objects/info/alternates').exists(), 'untrusted baseline Git configuration')
    with tempfile.TemporaryDirectory() as tmp:
        tmp=Path(tmp)
        db_copy=tmp/'git'
        shutil.copytree(db,db_copy)
        env={'PATH':'/usr/bin:/bin','HOME':str(tmp),'LC_ALL':'C','GIT_DIR':str(db_copy),
             'GIT_WORK_TREE':str(workspace),'GIT_CONFIG_NOSYSTEM':'1','GIT_CONFIG_GLOBAL':'/dev/null'}
        def git(*args):
            return subprocess.check_output(['git',*args],cwd=tmp,env=env,timeout=120)
        check(git('rev-parse','HEAD').decode().strip()==seed_commit,'seed commit changed')
        git('fsck','--no-reflogs','--no-progress',seed_commit)
        git('add','-A')
        patch=git('diff','--cached','--binary','--no-ext-diff',seed_commit)
        paths=[os.fsdecode(p) for p in git('diff','--cached','--name-only','-z',seed_commit).split(b'\0') if p]
        return patch,paths


def wire(product,tid):
    trace=WIRE/(product+'__'+tid)
    check(trace.is_dir() and trace.resolve()==trace,'wiretap tag missing')
    times=[]; states={}; refs=[]
    for f in sorted(trace.glob('turn-*.meta.json')):
        r=read(f)
        check(r['trial_id']==trace.name and f.name==f"turn-{r['turn']:04d}.meta.json",'wrong metadata identity')
        times.append(r['timestamp_unix'])
        state=str(r['status_code']);states[state]=states.get(state,0)+1
        refs.append({'path':str(f),'sha256':digest(f)})
    reqs={f.name.split('.')[0] for f in trace.glob('turn-*.req.*')}
    completed={Path(r['path']).name.split('.')[0] for r in refs}
    return {'trace':str(trace),'metadata':refs,'completed_http_statuses':states,'pending_request_stems':sorted(reqs-completed),
            'first_completed_request_unix':min(times,default=None),'last_completed_request_unix':max(times,default=None),
            'provider_outage_causality':None}


def snapshot(out):
    _,pair=sources()
    check(not os.path.lexists(out) and out.parent.is_dir(),'review destination must be new')
    with tempfile.TemporaryDirectory(prefix='.nodebb-retained-',dir=out.parent) as temp:
        stage=Path(temp)/'review'
        stage.mkdir()
        for product,(tid,rsha,expected) in CELLS.items():
            src=MATRIX/tid/'actor/workspace'
            data,names=extract(MATRIX/'seed',src,SEED_HEAD)
            check(hashlib.sha256(data).hexdigest()==expected,'later workspace differs from first read-only capture')
            cell=stage/tid
            cell.mkdir()
            (cell/'retained.patch').write_bytes(data)
            emit(cell/'snapshot.json',{'schema':1,'disposition':'later_retained_workspace','model_attempts_added':0,
                'task':TASK,'product':product,'model':'workbuddy/glm-5.3-flash','trial_id':tid,'original':ORIGINAL,
                'original_receipt':{'path':str(MATRIX/tid/'receipt.json'),'sha256':rsha},'seed_commit':SEED_HEAD,
                'workspace':str(src),'captured_unix':time.time(),'retained_patch_sha256':expected,
                'bytes':len(data),'changed_paths':names,'wire':wire(product,tid)})
        emit(stage/'manifest.json',{'task':TASK,'matrix':str(MATRIX),'matrix_sha256':MATRIX_SHA,'seed_commit':SEED_HEAD,
             'official_image':IMAGE,'verifier_registration_sha256':REG_SHA,'v3_controls':pair,'original':ORIGINAL,
             'review_protocol_sha256':digest(Path(__file__).resolve()),'cell_ids':[v[0] for v in CELLS.values()]})
        os.rename(stage,out)
    print(out/'manifest.json',flush=True)


def validate_snapshot(out):
    task,pair=sources()
    m=read(out/'manifest.json')
    check(m['matrix_sha256']==MATRIX_SHA and m['verifier_registration_sha256']==REG_SHA and m['v3_controls']==pair
          and m.get('review_protocol_sha256')==digest(Path(__file__).resolve()) and m['original']==ORIGINAL and m['cell_ids']==[v[0] for v in CELLS.values()]
          and m['seed_commit']==SEED_HEAD and m['official_image']==IMAGE and m['matrix']==str(MATRIX) and m['task']==TASK,
          'snapshot manifest mismatch')
    for product,(tid,rs,expected) in CELLS.items():
        rec=read(out/tid/'snapshot.json')
        check(rec['trial_id']==tid and rec['product']==product and rec['original']==ORIGINAL and rec['seed_commit']==SEED_HEAD and
              rec['task']==TASK and rec['model']=='workbuddy/glm-5.3-flash' and rec['disposition']=='later_retained_workspace'
              and rec['original_receipt']=={'path':str(MATRIX/tid/'receipt.json'),'sha256':rs}
              and rec['retained_patch_sha256']==digest(out/tid/'retained.patch')==expected
              and rec['workspace']==str(MATRIX/tid/'actor/workspace') and rec['bytes']==(out/tid/'retained.patch').stat().st_size,
              'snapshot cell mismatch')
    return task


def outcome(dest,task,exit_code,hashes):
    required=public_verifier.required_names(task)
    check(set(hashes)==set(public_verifier.RAW) and all(digest(dest/n)==v for n,v in hashes.items()),
          'official raw artifacts incomplete or changed')
    tests=read(dest/'output.json')['tests']
    passed={r['name'] for r in tests if r.get('status')=='PASSED'}
    log=(dest/'verifier.log').read_text(errors='replace')
    n=re.findall(r'^Required tests: (\d+)$',log,re.M)
    k=re.findall(r'^Required tests that passed: (\d+)$',log,re.M)
    reward=(dest/'reward.txt').read_text().strip()
    check(reward in ('0','1') and n==[str(len(required))] and k==[str(len(required & passed))]
          and (reward=='1')==(required<=passed)==(exit_code==0),'official score or named assertions inconsistent')
    return {'reward':int(reward),'required':len(required),'passed':len(required & passed),'passed_labels':sorted(required & passed),
            'required_labels':sorted(required),'artifacts_sha256':hashes}


def grade_one(out,task,tid,timeout):
    cell=out/tid
    dest=cell/'official-retained-review'
    dest.mkdir(mode=0o700)
    patch=cell/'retained.patch'
    argv=controls.verifier_command(task,IMAGE,'patch',patch,public_verifier.PUBLIC_VERIFIER)
    emit(dest/'invocation.json',{'trial_id':tid,'kind':'retained_workspace_grade','image':IMAGE,
         'verifier_registration_sha256':REG_SHA,'snapshot_sha256':digest(cell/'snapshot.json'),
         'retained_patch_sha256':digest(patch),'verifier_protocol':public_verifier.PUBLIC_VERIFIER,'argv':argv,
         'original':ORIGINAL,'model_attempts_added':0,'started_unix':time.time(),'timeout_seconds':timeout})
    cid=subprocess.check_output(argv,text=True).strip()
    check(re.fullmatch('[0-9a-f]{64}',cid),'Docker did not return the newly created verifier ID')
    emit(dest/'container.json',{'id':cid,'purpose':'new dedicated official retained-workspace verifier'})
    try:
        with (dest/'verifier.log').open('xb') as log:
            try:
                p=subprocess.run(['docker','start','-a',cid],stdout=log,stderr=subprocess.STDOUT,timeout=timeout)
            except subprocess.TimeoutExpired:
                subprocess.run(['docker','kill',cid],capture_output=True,check=False)
                controls.collect_verifier_files(cid,dest)
                raise
        hashes=controls.collect_verifier_files(cid,dest)
        score=outcome(dest,task,p.returncode,hashes)
        emit(dest/'result.json',{'trial_id':tid,'disposition':'official_retained_workspace_scored','original':ORIGINAL,
             'model_attempts_added':0,'verifier_registration_sha256':REG_SHA,'retained_patch_sha256':digest(patch),
             'invocation_sha256':digest(dest/'invocation.json'),'snapshot_sha256':digest(cell/'snapshot.json'),
             'finished_unix':time.time(),'exit_code':p.returncode,'artifact':score})
    finally:
        subprocess.run(['docker','rm','-f',cid],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,check=False)


def inspect_image():
    """Distinguish a confirmed absent digest from daemon/transport or identity errors."""
    spec='{{json .RepoDigests}} {{.Os}} {{.Architecture}} {{.Id}}'
    proc=subprocess.run(['docker','image','inspect','--format',spec,IMAGE],capture_output=True,text=True,timeout=30)
    if proc.returncode:
        msg=proc.stderr.lower()
        check('no such image:' in msg or 'no such object:' in msg, 'Docker image presence is unknown')
        return None
    refs,platform,arch,ident=proc.stdout.strip().rsplit(' ',3)
    digests=json.loads(refs)
    check(IMAGE in digests and (platform,arch)==('linux','amd64') and re.fullmatch('sha256:[a-f0-9]{64}',ident),
          'wrong local frozen digest/platform')
    return {'image_id':ident,'repo_digests':sorted(digests),'platform':'linux/amd64'}


def sufficient_space(out,additional):
    return shutil.disk_usage('/').free>=8*1024**3+additional and shutil.disk_usage(out).free>=5*1024**3


def retire_import(loaded):
    try:
        current=inspect_image()
        if current is None:
            return 'already_absent'
        if current!=loaded or current['repo_digests']!=[IMAGE]:
            return 'retained_changed_or_shared_image_identity'
        users=subprocess.run(['docker','ps','-a','-q','--no-trunc','--filter','ancestor='+loaded['image_id']],
                             text=True,capture_output=True,timeout=30)
        if users.returncode or users.stdout.strip():
            return 'retained_container_use_or_unknown'
        removed=subprocess.run(['docker','image','rm',IMAGE],text=True,capture_output=True,timeout=90)
        if removed.returncode or inspect_image() is not None:
            return 'retained_release_unconfirmed'
        return 'retired_exact_imported_reference'
    except (ValueError,OSError,subprocess.SubprocessError):
        return 'retained_release_unconfirmed'


@contextmanager
def verifier_image(out,cache):
    meta=read_lock(read(SELECTION),IMAGE_LOCK)[TASK]
    check(meta=={'image_digest':IMAGE.split('@')[1],'compressed_layer_bytes':978630918},'frozen image size/digest changed')
    history=out/'image-attempts'
    check(history.resolve()==history,'redirected review image history')
    history.mkdir(mode=0o700,exist_ok=True)
    work=history/f'attempt-{time.time_ns()}'
    work.mkdir(mode=0o700)
    event={'image':IMAGE,'started_unix':time.time(),'cache':str(cache) if cache else None,
           'root_reserve_bytes':8*1024**3,'data_reserve_bytes':5*1024**3,'compressed_layer_bytes':meta['compressed_layer_bytes']}
    emit(work/'intent.json',event)
    loaded=None
    cleanup='no_review_owned_reference'
    try:
        before=inspect_image()
        event['preexisting']=before
        need=0 if before else 4*meta['compressed_layer_bytes']
        event['additional_root_bytes']=need
        event.update(state='checking_free_space',free_root_bytes=shutil.disk_usage('/').free,free_data_bytes=shutil.disk_usage(out).free)
        check(sufficient_space(out,need),'disk gate deferred; original queue and cache unchanged, retry later')
        if before is None:
            check(cache and cache.is_dir() and cache.resolve()==cache,'official digest absent and no verified local cache configured')
            # A configuration may already be present under a separate reference.
            # Never retire a shared pre-existing Docker image from this review.
            listing=subprocess.run(['docker','image','ls','-aq','--no-trunc'],text=True,capture_output=True,timeout=30)
            check(listing.returncode==0,'cannot establish previously installed image IDs')
            known_ids=set(listing.stdout.splitlines())
            check(all(re.fullmatch('sha256:[a-f0-9]{64}',item) for item in known_ids),'ambiguous prior Docker image ID')
            event['state']='importing_verified_local_cache'
            cleanup='retained_unconfirmed_cache_import'
            check(cache_import.consume(cache,work,TASK,IMAGE,meta,7200),'verified local cache import unavailable; no network pull')
            after=inspect_image()
            check(after is not None,'digest absent after verified import')
            event['inspected_after_import']=after
            if after['image_id'] in known_ids:
                cleanup='retained_preexisting_shared_image_id'
            else:
                loaded=after
                cleanup='retirement_pending'
        event.update(admitted=True,state='running_registered_verifiers')
        emit(work/'admission.json',event)
        yield
        event['state']='verifiers_complete'
    finally:
        if loaded is not None:
            cleanup=retire_import(loaded)
        emit(work/'finish.json',{**event,'finished_unix':time.time(),'reference_disposition':cleanup})


def existing_result(out,task,tid):
    cell=out/tid
    dest=cell/'official-retained-review'
    if not dest.exists():
        return False
    check((dest/'result.json').is_file(),'partial review exists; inspect it before manual recovery')
    prior=read(dest/'result.json')
    inv=read(dest/'invocation.json')
    check(inv['trial_id']==tid and inv['kind']=='retained_workspace_grade' and inv['image']==IMAGE
          and inv['verifier_protocol']==public_verifier.PUBLIC_VERIFIER and inv['verifier_registration_sha256']==REG_SHA
          and inv['argv']==controls.verifier_command(task,IMAGE,'patch',cell/'retained.patch',public_verifier.PUBLIC_VERIFIER)
          and inv['retained_patch_sha256']==prior['retained_patch_sha256']==digest(cell/'retained.patch')
          and inv['snapshot_sha256']==prior['snapshot_sha256']==digest(cell/'snapshot.json')
          and prior['trial_id']==tid and prior['model_attempts_added']==0 and prior['verifier_registration_sha256']==REG_SHA
          and prior['invocation_sha256']==digest(dest/'invocation.json') and prior['original']==ORIGINAL and
          prior['artifact']==outcome(dest,task,prior['exit_code'],prior['artifact']['artifacts_sha256']),
          'existing official retained score differs')
    return True


def grade(out,cache=None):
    from run_suite import task_dispatch
    task=validate_snapshot(out)
    if all(existing_result(out,task,tid) for tid,_,_ in CELLS.values()):
        print('already verified',out,flush=True)
        return
    with task_dispatch(ROOT,WORK):
        task=validate_snapshot(out)
        pending=[tid for tid,_,_ in CELLS.values() if not existing_result(out,task,tid)]
        if not pending:
            return
        with verifier_image(out,cache):
            for tid in pending:
                check(sufficient_space(out,0),'disk reserve exhausted before next verifier')
                grade_one(out,task,tid,3000)
        print(out,flush=True)


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('action',choices=['snapshot','grade','check'])
    p.add_argument('--output',type=Path,default=DEFAULT)
    p.add_argument('--prefetch-cache',type=Path,help='verified local OCI window for grade only')
    args=p.parse_args()
    os.umask(0o077)
    target=args.output.absolute()
    check(target==target.resolve() and not target.is_relative_to(ROOT),'review must use a separate regular path')
    if args.action=='snapshot':snapshot(target)
    elif args.action=='grade':grade(target,args.prefetch_cache)
    else:
        validate_snapshot(target)
        print('verified',target)
