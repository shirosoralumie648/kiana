"""Independent, read-only export and v2 grading of retained Element 1077729a workspaces."""
import argparse
from contextlib import contextmanager
import errno
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import time
from types import FunctionType, SimpleNamespace
from tempfile import mkdtemp

import controls
import public_verifier

HERE = Path(__file__).resolve().parent
TOOLS = HERE.parents[1]/'tools'
sys.path.insert(0,str(TOOLS))
from harbor_snapshot import file_sha256, task_sha256
from review_nodebb_retained import outcome

DATA = Path('/data/kiana-evals')
AUDIT = DATA/'reports/element-web-1077729a-retained-export-v1'
TASK = 'instance_element-hq__element-web-1077729a19c0ce902e713cf6fab42c91fb7907f1-vnan'
EXPORTER = HERE.parent/'engineering/swe-evo/run_candidate.py'
GIB = 2**30


def require(ok, message):
    if not ok:
        raise ValueError(message)


def read(p):
    return json.loads(p.read_bytes())


def emit(p,value):
    with p.open('x') as f:
        json.dump(value,f,indent=2,ensure_ascii=False,allow_nan=False)
        f.write('\n')


def ref(p):
    require(p.is_file() and not p.is_symlink(),f'missing or redirected file: {p}')
    return dict(path=str(p),sha256=file_sha256(p),bytes=p.stat().st_size)


def walk_error(error):
    raise error


def tree(root):
    """Stable byte identity of regular files, link targets and Git-relevant modes; never follow symlinks."""
    require(root.resolve()==root and root.is_dir(),'missing or redirected workspace root')
    digest=hashlib.sha256()
    files=total=0
    for parent, dirs, names in os.walk(root,followlinks=False,onerror=walk_error):
        dirs.sort()
        for name in sorted([*dirs,*names]):
            p=Path(parent)/name
            st=p.lstat()
            if stat.S_ISREG(st.st_mode):
                h=file_sha256(p)
                files+=1
                total+=st.st_size
            elif stat.S_ISLNK(st.st_mode):
                h=hashlib.sha256(os.fsencode(os.readlink(p))).hexdigest()
            elif stat.S_ISDIR(st.st_mode):
                h=''
            else:
                raise ValueError('unexpected special entry in retained source')
            digest.update(os.fsencode(p.relative_to(root))+b'\0'+str(st.st_mode).encode()+b'\0'+h.encode()+b'\0')
    return dict(path=str(root),tree_sha256=digest.hexdigest(),regular_files=files,regular_bytes=total)


def prefix(partial,complete):
    full=hashlib.sha256()
    original=hashlib.sha256()
    total=length=0
    with partial.open('rb') as left, complete.open('rb') as right:
        while block:=left.read(1<<20):
            same=right.read(len(block))
            require(same==block,'original bytes differ from supplemental prefix')
            original.update(block)
            full.update(same)
            length+=len(block)
        prefix_sha256=full.hexdigest()
        total=length
        while block:=right.read(1<<20):
            full.update(block)
            total+=len(block)
    require(0<length<total,'original is empty, as long as, or longer than the supplemental export')
    return dict(original_bytes=length,original_sha256=original.hexdigest(),full_bytes=total,
                full_sha256=full.hexdigest(),full_prefix_sha256=prefix_sha256,recovered_tail_bytes=total-length)


def image_id(tag):
    return subprocess.check_output(['docker','image','inspect','--format','{{.Id}}',tag],text=True).strip()


def active_workspace(path):
    ids=subprocess.check_output(['docker','ps','-q'],text=True).split()
    for cid in ids:
        result=subprocess.run(['docker','inspect','--format','{{json .Mounts}}',cid],capture_output=True,text=True)
        if result.returncode:
            require('No such' in result.stderr,'Docker container inspection failed')
            continue
        if any(m.get('Source')==str(path) for m in json.loads(result.stdout)):
            return True
    return False


@contextmanager
def seed_stage():
    stage=Path(mkdtemp(dir=AUDIT,prefix='.verify-seed-'))
    try:
        yield stage
    finally:
        # The original seed builder's Git commit can start asynchronous gc in this private reconstruction.
        for attempt in range(8):
            try:
                shutil.rmtree(stage)
                break
            except OSError as exc:
                if not stage.exists():
                    break
                if exc.errno not in (errno.ENOTEMPTY,errno.ENOENT) or attempt==7:
                    raise
                time.sleep(1)


def seed_proof():
    import run_matrix
    pins=read(AUDIT/'pinned-images.json')
    matrix=Path(pins['matrix'])
    protocol=read(matrix/'protocol.json')
    seed=matrix/'seed'
    official=pins['images']['official']
    require(pins['task']==TASK and pins['protocol_sha256']==file_sha256(matrix/'protocol.json') and
            image_id(official['temporary_ref'])==official['id'] and official['original']==protocol['official_image'],
            'unbound pinned image or matrix')
    upstream=DATA/'datasets/swe-bench-pro-66f9276'
    def git(repo,*args):
        return subprocess.check_output(['git','--no-optional-locks','-C',str(repo),*args],text=True).strip()
    task_tree=git(upstream,'rev-parse','HEAD:v2/tasks/'+TASK)
    require(task_tree==protocol['task_tree'],'frozen upstream task tree differs')
    with seed_stage() as tmp:
        archive=tmp/'base.tar'
        command=['docker','run','--rm','--network','none','--entrypoint','/bin/sh',official['id'],'-ec',
                 'cd /app 2>/dev/null || cd /testbed; git -c safe.directory="*" archive HEAD']
        with archive.open('xb') as output:
            subprocess.run(command,stdout=output,check=True,timeout=300)
        reference=tmp/'seed'
        run_matrix.seed_from_git_archive(archive,reference)
        expected=git(reference,'rev-parse','HEAD^{tree}')
        require(expected==git(seed,'rev-parse','HEAD^{tree}') and
                file_sha256(reference/'.git/config')==file_sha256(seed/'.git/config') and
                (seed/'node_modules').is_symlink() and os.readlink(seed/'node_modules')=='/node_modules' and
                (seed/'.git/info/exclude').read_bytes()==b'\n/node_modules\n',
                'frozen seed differs from the upstream image archive or its registered exclusion')
        result=dict(task=TASK,upstream_task_tree=task_tree,original_seed=str(seed),seed_head=git(seed,'rev-parse','HEAD'),
                    official_git_tree=expected,original_seed_git_tree=expected,seed_git_config=ref(seed/'.git/config'),
                    registered_node_modules_exclusion=ref(seed/'.git/info/exclude'),official_archive_bytes=archive.stat().st_size,
                    official_archive_sha256=file_sha256(archive),official_image=official,command=command,
                    reconstruct_source=ref(Path(run_matrix.__file__)),checked_unix=time.time())
    emit(AUDIT/'seed-proof.json',result)
    print(json.dumps({'phase':'seed','tree':expected}))


def ownership_evidence(task_dir,pins):
    file=task_dir/'image_ownership.json'
    record=read(file)
    original=dict(record)
    actor,base=(pins['images'][k]['original'] for k in ('actor','official'))
    initial=[actor] if record['base_preexisted'] else [actor,base]
    original['pending_cleanup']=initial
    # run_suite.retire only shortens this list. Rebuild the original byte stream using
    # prepare.atomic_json's writer and compare it to the digest captured before retirement.
    encoded=(json.dumps(original,indent=2)+'\n').encode()
    require(record['actor']==actor and record['base']==base and
            hashlib.sha256(encoded).hexdigest()==pins['ownership_sha256'] and
            record['pending_cleanup']==[tag for tag in initial if tag in record['pending_cleanup']],
            'image ownership differs from its original captured identity')
    cleanup=task_dir/'cleanup.json'
    return dict(initial_sha256=pins['ownership_sha256'],observed=ref(file),
                pending_cleanup=record['pending_cleanup'],cleanup=ref(cleanup) if cleanup.exists() else None)


def inputs(tid):
    pins=read(AUDIT/'pinned-images.json')
    matrix=Path(pins['matrix'])
    protocol=read(matrix/'protocol.json')
    require(pins['task']==TASK and ref(matrix/'protocol.json')['sha256']==pins['protocol_sha256'],'frozen matrix changed')
    ownership=ownership_evidence(matrix.parent,pins)
    matches=[c for c in protocol['plan']['trials'] if c['trial_id']==tid and c['task']==TASK]
    require(len(matches)==1,'unknown or ambiguous original trial')
    cell=matches[0]
    for image in pins['images'].values():
        require(image_id(image['temporary_ref'])==image['id'],'retained image identity changed')
    actor,official=pins['images']['actor'],pins['images']['official']
    require(actor['id']==protocol['actors_image'] and official['original']==protocol['official_image'] and
            official['original'] in official['repo_digests'],'wrong official or actor image binding')
    task=DATA/'datasets/swe-bench-pro-66f9276/v2/tasks'/TASK
    require(task_sha256(task)==protocol['task_input_sha256'],'frozen upstream task content changed')
    pair=[]
    for file in sorted(matrix.parent.glob('controls/attempt-*/oracle/result.json')):
        base=file.parent.parent
        order=[base/k/'result.json' for k in ('oracle','nop')]
        if all(p.is_file() for p in order) and [read(p) for p in order]==protocol['controls']:
            pair.append(order)
    require(len(pair)==1 and controls.controls_verifier(protocol['controls'])==controls.CURRENT_VERIFIER,
            'v2 controls do not match the original image and attempt')
    for f,kind,reward in zip(pair[0],('oracle','nop'),('1','0')):
        c=read(f)
        require(c['consistent'] and c['verified'] and c['control']==kind and c['reward']==reward and
                c['task']==TASK and c['image']==official['original'] and
                all(ref(f.parent/name)['sha256']==h for name,h in c['artifacts_sha256'].items()),'original controls changed')
    trial=matrix/tid
    require(not (trial/'submitted.json').exists() and not (trial/'grade/result.json').exists(),'original submission or score exists')
    ws=trial/'actor/workspace'
    events=DATA/'reports/swe-original-candidate-events-v1/trials'/tid
    start,die=[read(events/n) for n in ('start.json','die.json')]
    require(start['trial_id']==die['trial_id']==tid and start['task']==TASK and start['matrix']==str(matrix) and
            start['workspace']==str(ws) and start['image']==die['image']==actor['id'] and start['product']==cell['product'] and
            start['model']==cell['condition'] and die['start_sha256']==file_sha256(events/'start.json') and
            die['container_id']==start['container_id'],'native start/die events are not bound to the retained trial')
    evidence=dict(task=TASK,cell=cell,protocol=ref(matrix/'protocol.json'),pinned_images=ref(AUDIT/'pinned-images.json'),
                  image_ownership=ownership,
                  official_controls=[ref(f) for f in pair[0]],native_start=ref(events/'start.json'),native_end=ref(events/'die.json'),
                  native_exit_code=die['exit_code'],original_partial=ref(trial/'candidate.patch'),
                  original_receipt=ref(trial/'receipt.json') if (trial/'receipt.json').exists() else None,
                  supplemental_only=True,changes_original_score=False,model_attempts_added=0)
    return trial,ws,matrix/'seed',task,actor['id'],official['id'],evidence


def export(trial_id):
    trial,work,seed,_,actor,_,evidence=inputs(trial_id)
    require(not active_workspace(work),'original actor or exporter still has this workspace mounted')
    require(shutil.disk_usage(AUDIT).free>15*GIB and shutil.disk_usage('/').free>8*GIB,'insufficient free space')
    dest=AUDIT/trial_id
    dest.mkdir(mode=0o700,exist_ok=False)
    original=trial/'candidate.patch'
    partial=evidence['original_partial']
    require(partial['bytes']>0,'empty original cannot authenticate a nonempty prefix')
    before={'seed':tree(seed),'workspace':tree(work)}
    require(not active_workspace(work) and ref(original)==partial,'source still active or partial changed')
    seed_head=subprocess.check_output(['git','-C',str(seed),'rev-parse','HEAD'],text=True).strip()
    emit(dest/'before.json',dict(**evidence,seed_head=seed_head,started_unix=time.time(),**before))

    spec=importlib.util.spec_from_file_location('retained_original_exporter',EXPORTER)
    module=importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    source=module.docker_git_diff
    # Execute the original function unchanged. Substitute only its host subprocess deadline.
    def extended_run(argv,*,cwd,stdout,timeout,check):
        require(timeout==120 and check is True and cwd==seed and argv[-3]==actor,'unexpected original exporter invocation')
        require(f'type=bind,src={seed},dst=/base,readonly' in argv and
                f'type=bind,src={work},dst=/workspace,readonly' in argv and '--rm' in argv,'source mount changed')
        emit(dest/'export-invocation.json',dict(argv=argv,cwd=str(cwd),exporter=ref(EXPORTER),
             original_timeout_seconds=timeout,supplemental_timeout_seconds=1800,started_unix=time.time()))
        with (dest/'export.stderr').open('xb') as err:
            return subprocess.run(argv,cwd=cwd,stdout=stdout,stderr=err,timeout=1800,check=check)
    replay=FunctionType(source.__code__,{**source.__globals__,'subprocess':SimpleNamespace(run=extended_run)})
    full=dest/'retained.patch'
    replay(actor,seed,work,full)
    proof=prefix(original,full)
    require(proof['original_sha256']==partial['sha256'] and ref(original)==partial and not active_workspace(work) and
            tree(seed)==before['seed'] and tree(work)==before['workspace'] and not (trial/'submitted.json').exists(),
            'original material changed during supplemental export')
    full.chmod(0o400)
    emit(dest/'export.json',dict(**proof,original=partial,supplemental=ref(full),sources=ref(dest/'before.json'),
         invocation=ref(dest/'export-invocation.json'),stable_work_tree=True,stable_seed=True,finished_unix=time.time()))
    print(json.dumps({'cell':trial_id,'phase':'export','bytes':proof['full_bytes'],'prefix':proof['original_bytes']}),flush=True)


def docker_metadata(cid,fmt):
    raw=subprocess.check_output(['docker','inspect','--format',fmt,cid],text=True)
    return [json.loads(line) for line in raw.splitlines()]


class GradeDocker:
    """Observe only our newly created verifier. Forward the official runner's original commands unchanged."""
    def __init__(self,directory,official,full):
        self.directory=directory
        self.image=official
        self.patch=full
        self.begin=time.time()
        self.cid=None

    def __getattr__(self,key):
        return getattr(subprocess,key)

    def check_output(self,argv,**kwargs):
        require(argv[:2]==['docker','create'],'unexpected verifier command')
        result=subprocess.check_output(argv,**kwargs)
        cid=result.strip()
        self.cid=cid
        image,memory,cpus,network,mounts=docker_metadata(cid,'{{json .Image}}\n{{json .HostConfig.Memory}}\n'
                '{{json .HostConfig.NanoCpus}}\n{{json .HostConfig.NetworkMode}}\n{{json .Mounts}}')
        require(image==self.image and memory==4*GIB and cpus==10**9 and network=='none' and any(
            m['Source']==str(self.patch) and m['Destination']=='/tmp/submission.patch' and not m['RW'] for m in mounts),
            'supplemental verifier differs from official image, resource envelope, or read-only patch')
        emit(self.directory/'container.json',dict(id=cid,image=image,memory_bytes=memory,nano_cpus=cpus,
                network=network,mounts=[{k:m[k] for k in ('Source','Destination','RW')} for m in mounts],created_unix=self.begin))
        return result

    def run(self,argv,**kwargs):
        if self.cid and argv==['docker','rm','-f',self.cid]:
            status=docker_metadata(self.cid,'{{json .State.ExitCode}}\n{{json .State.OOMKilled}}\n{{json .State.FinishedAt}}')
            lines=subprocess.check_output(['docker','events','--since',str(int(self.begin)-2),'--until',str(int(time.time())+1),
                '--filter','type=container','--filter','container='+self.cid,'--format',
                '{{.Action}}|{{.Actor.ID}}|{{index .Actor.Attributes "exitCode"}}|{{.TimeNano}}'],text=True,timeout=20)
            events=[]
            for line in lines.splitlines():
                action,cid,rc,ts=line.split('|')
                require(cid==self.cid,'verifier event identity changed')
                events.append(dict(action=action,container_id=cid,exit_code=int(rc) if rc else None,time_ns=int(ts)))
            emit(self.directory/'docker-events.json',dict(container_id=self.cid,exit_code=status[0],
                docker_oom_killed=status[1],finished_at=status[2],events=events))
        return subprocess.run(argv,**kwargs)


def unknown_grade(result,events,log,has_raw_score):
    oom=any(e['action']=='oom' for e in events['events'])
    require(events['exit_code']==result['exit_code'],'verifier return code differs from observed Docker status')
    apply_killed=(oom and result['exit_code']==137 and b'Killed' in log and b'git apply' in log and
                  not has_raw_score and b'Required tests:' not in log)
    return dict(disposition='official_v2_oom_during_full_patch_application' if apply_killed else 'official_v2_unscored',
                required=None,passed=None,reward=None)


def grade(tid,recheck=False):
    _,_,_,task,_,official,evidence=inputs(tid)
    dest=AUDIT/tid
    proof=read(dest/'export.json');full=dest/'retained.patch'
    require(proof['supplemental']==ref(full) and proof['original']==evidence['original_partial'] and
            ref(dest/'before.json')==proof['sources'] and ref(dest/'export-invocation.json')==proof['invocation'],
            'export proof changed')
    require(shutil.disk_usage('/').free>8*GIB,'insufficient verifier disk')
    seed_check=read(AUDIT/'seed-proof.json')
    require(seed_check['seed_head']==read(dest/'before.json')['seed_head'],'seed reconstruction differs')
    score_dest=dest/('official-v2-recheck' if recheck else 'official-v2')
    require(not score_dest.exists(),'supplemental grader output already exists')
    if recheck:
        previous=dest/'official-v2'
        require((previous/'invocation.json').is_file() and any(e['action']=='oom' for e in
                read(previous/'docker-events.json')['events']),'no original supplemental verifier OOM to recheck')
    source=controls.run_verifier
    recorder=GradeDocker(score_dest,official,full)
    runner=FunctionType(source.__code__,{**source.__globals__,'subprocess':recorder},argdefs=source.__defaults__)
    runner.__kwdefaults__=source.__kwdefaults__
    result=runner(task,official,'patch',full,score_dest,3000,controls.CURRENT_VERIFIER)
    emit(score_dest/'result.json',result)
    expected=read(Path(evidence['official_controls'][0]['path']))['required']
    if result['consistent']:
        exact=outcome(score_dest,task,result['exit_code'],result['artifacts_sha256'])
        require(exact['required']==expected and exact['passed']==result['passed'],'official test set changed')
        fields=dict(disposition='later_retained_workspace_official_v2',required=exact['required'],
                    passed=exact['passed'],reward=exact['reward'])
    else:
        events=read(score_dest/'docker-events.json')
        log=(score_dest/'verifier.log').read_bytes()
        fields=unknown_grade(result,events,log,(score_dest/'output.json').exists() or (score_dest/'reward.txt').exists())
    require(proof['supplemental']==ref(full),'submitted supplemental patch changed')
    emit(dest/'supplemental.json',dict(**evidence,**fields,registered_required=expected,export=ref(dest/'export.json'),
         supplemental_patch=ref(full),official_image_content_id=official,seed_proof=ref(AUDIT/'seed-proof.json'),
         official_verifier=ref(score_dest/'result.json'),verifier_invocation=ref(score_dest/'invocation.json'),
         verifier_container=ref(score_dest/'container.json'),verifier_events=ref(score_dest/'docker-events.json'),
         preceding_attempt=ref(dest/'official-v2/docker-events.json') if recheck else None,finished_unix=time.time()))
    print(json.dumps({'cell':tid,'phase':'grade',**fields}),flush=True)


def finalize():
    pins=read(AUDIT/'pinned-images.json')
    matrix=Path(pins['matrix'])
    plan=read(matrix/'protocol.json')['plan']['trials']
    require(len(plan)==6 and len({c['trial_id'] for c in plan})==6,'original matrix incomplete')
    rows=[]
    raw_log=matrix.parent/'matrix.log'
    matrix_log=raw_log.read_bytes()
    for c in plan:
        tid=c['trial_id']
        d=matrix/tid
        latest=read(d/'receipt.json') if (d/'receipt.json').is_file() else None
        row=dict(trial_id=tid,product=c['product'],model=c['condition'],
                 original_receipt=ref(d/'receipt.json') if latest else None,
                 original_status=latest.get('status') if latest else None,
                 original_reward=latest.get('reward') if latest else None,
                 explicit_120s_traceback_with_this_trial=any(tid.encode() in line and b'timed out after 120 seconds' in line
                                                            for line in matrix_log.splitlines()))
        submitted=d/'submitted.json'
        if submitted.exists():
            sub=read(submitted)
            require(latest and sub['product']==c['product'] and sub['model']==c['condition'] and
                    sub['patch_sha256']==file_sha256(d/'candidate.patch')==latest['patch_sha256'],
                    'original submitted cell still awaits a terminal receipt or digest agreement')
            grade_file=d/'grade/result.json'
            official=read(grade_file)
            require(official['verifier_protocol']==controls.CURRENT_VERIFIER and
                    all(ref(grade_file.parent/name)['sha256']==sha for name,sha in official['artifacts_sha256'].items()),
                    'original grading artifacts or verifier version differ')
            row.update(original_submission=ref(submitted),review='original_submission_exists',supplemental=None,
                       original_official_grade=ref(grade_file),original_official_passed=official['passed'],
                       original_official_required=official['required'],original_official_reward=official['reward'])
        else:
            try:
                target=AUDIT/tid
                evidence=read(target/'supplemental.json')
                _,_,_,_,_,_,current=inputs(tid)
                require(not active_workspace(d/'actor/workspace'),'an original or supplemental actor is still active')
                proof=read(target/'export.json')
                pair=prefix(d/'candidate.patch',target/'retained.patch')
                require(all(proof[k]==v for k,v in pair.items()) and current['original_partial']==proof['original'] and
                        evidence['export']==ref(target/'export.json') and evidence['supplemental_patch']==ref(target/'retained.patch'),
                        'final byte or source verification failed')
                for key in ('official_verifier','verifier_invocation','verifier_container','verifier_events','seed_proof'):
                    require(evidence[key]==ref(Path(evidence[key]['path'])),'supplemental verifier source changed')
                graders=[]
                for invocation in sorted(target.glob('official-v2*/invocation.json')):
                    v=invocation.parent
                    args=read(invocation)
                    require(args['image']==pins['images']['official']['id'] and args['task']==TASK and
                            args['verifier_protocol']==controls.CURRENT_VERIFIER and args['kind']=='patch' and
                            any(str(target/'retained.patch') in arg for arg in args['argv']),
                            'supplemental verifier invocation identity changed')
                    graders.append({name:ref(v/name) for name in ('invocation.json','verifier.log','docker-events.json',
                                    'container.json','result.json','output.json','reward.txt') if (v/name).is_file()})
                scored=Path(evidence['official_verifier']['path'])
                grade_record=read(scored)
                if not grade_record['consistent']:
                    current_grade=unknown_grade(grade_record,read(Path(evidence['verifier_events']['path'])),
                            (scored.parent/'verifier.log').read_bytes(),
                            (scored.parent/'output.json').exists() or (scored.parent/'reward.txt').exists())
                    require(all(evidence[k]==v for k,v in current_grade.items()),'supplemental verdict no longer agrees with its outputs')
            except FileNotFoundError as exc:
                raise ValueError('incomplete original and no independently dispositioned supplement: '+tid) from exc
            row.update(original_submission=None,review=evidence['disposition'],original_partial=current['original_partial'],
                       supplemental=ref(target/'supplemental.json'),native_exit_code=current['native_exit_code'],
                       partial_prefix=pair,supplemental_reward=evidence['reward'],supplemental_passed=evidence['passed'],
                       supplemental_required=evidence['required'],registered_required=evidence['registered_required'],
                       review_grader_attempts=graders)
        rows.append(row)
    sources=AUDIT/'review-code'
    sources.mkdir(mode=0o700)
    source_index=[]
    for f in (Path(__file__).resolve(),HERE/'test_review_partial_export.py',HERE/'review_nodebb_retained.py',
              HERE/'run_matrix.py',HERE/'controls.py',HERE/'public_verifier.py',EXPORTER,TOOLS/'harbor_snapshot.py'):
        name=f.relative_to(HERE.parents[1])
        copy=sources/name
        copy.parent.mkdir(parents=True,exist_ok=True)
        copy.write_bytes(f.read_bytes())
        copy.chmod(0o400)
        source_index.append(dict(original=ref(f),archived=ref(copy)))
    incident=AUDIT.parent/'element-web-1077729a-glm-codex-export-incident.json'
    if incident.exists():
        record=read(incident)
        require(record['task']==TASK and record['matrix']==str(matrix) and record['original_trial_id'] in
                {r['trial_id'] for r in rows if r['original_submission'] is None},'historical incident identity mismatch')
    queue=read(matrix.parents[2]/'queue.json')[TASK]
    emit(AUDIT/'summary.json',dict(schema='element-web-1077729a-retained-full-export-v1',
         cutoff_unix=time.time(),task=TASK,matrix=str(matrix),original_queue_status=queue['status'],trials=rows,
         pinned_images=ref(AUDIT/'pinned-images.json'),seed=ref(AUDIT/'seed-proof.json'),matrix_log=ref(raw_log),
         original_incident=ref(incident) if incident.exists() else None,review_code=source_index,
         changes_original_score=False,model_attempts_added=0,
         interpretation='Supplemental export reproduced the entire original partial prefix and used a longer host deadline. '
                        'The frozen official verifier used the complete patch and the original 4 GiB envelope. '
                        'A verifier OOM during git apply leaves functional test results unknown.'))
    return rows


def release_pins():
    require((AUDIT/'summary.json').is_file(),'finalize the supplemental evidence before releasing review image tags')
    pins=read(AUDIT/'pinned-images.json')['images']
    changes=[]
    for name in ('actor','official'):
        record=pins[name]
        tag='kiana-swe-supplement-1077729a:'+name+'-v1'
        require(record['temporary_ref']==tag and image_id(tag)==record['id'],'refusing to release an unbound image tag')
        subprocess.run(['docker','image','rm',tag],check=True,stdout=subprocess.DEVNULL)
        result=subprocess.run(['docker','image','inspect','--format','{{.Id}}',tag],text=True,capture_output=True)
        require(result.returncode!=0 and 'no such' in result.stderr.lower(),'supplemental image tag still present')
        changes.append(dict(tag=tag,previous_content_id=record['id'],absent=True))
    emit(AUDIT/'released-images.json',dict(scope='only the two newly created review labels',changes=changes,
         summary=ref(AUDIT/'summary.json'),finished_unix=time.time()))


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('phase',choices=('seed','export','grade','regrade','finalize','release'))
    parser.add_argument('trial_id',nargs='?')
    args=parser.parse_args()
    os.umask(0o077)
    if args.phase=='seed':
        seed_proof()
    elif args.phase=='finalize':
        finalize()
    elif args.phase=='release':
        release_pins()
    elif args.trial_id:
        if args.phase=='export':
            export(args.trial_id)
        else:
            grade(args.trial_id,recheck=args.phase=='regrade')
    else:
        parser.error('export and grade require a trial ID')
