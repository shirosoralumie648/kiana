"""Publish the original Dask continuation draft unchanged after independently reconciling all 18 seats."""
import argparse
from collections import Counter
import fcntl
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
import time

sys.path.insert(0,str(Path(__file__).resolve().parents[3]/'tools'))
import dask_orphan
from engineering_overlap import GROUPS, bind_grader, outcomes, project_files
from evo_grade_review import ORIGINAL_FAILURES, failed_as, grading_paths, unchanged_inputs
from review_grade import original_cause

DEFAULT=Path('/data/kiana-evals')


def require(ok,why):
    if not ok:
        raise ValueError(why)


def raw(path):
    require(path.resolve()==path and path.is_file(),'missing or redirected evidence: '+str(path))
    return path.read_bytes()


def doc(path):
    return json.loads(raw(path))


def sha(path):
    return hashlib.sha256(raw(path)).hexdigest()


def admitted(data):
    root=data/'runs'/dask_orphan.RUN
    state=data/'jobs/dask-native-continuation-dec01'
    registration=raw(state/'admission.json')
    require(hashlib.sha256(registration).hexdigest()==dask_orphan.PINS['admission'],'continuation admission changed')
    a=json.loads(registration);p=doc(root/'plan.json')
    require(a['original_run']==str(root) and a['workers']==2 and a['preserve_staged_inputs'] is True
            and a['terminal_report_requires_affected_actor_reconciliation'] is True and p['instance']==dask_orphan.TASK
            and sha(root/'plan.json')==a['plan_sha256'],'wrong original matrix plan or continuation')
    ids={j['trial_id'] for j in p['jobs']}
    require(all(j['trial_id']==f"{root.name}__{j['model'].removeprefix('workbuddy/')}__{j['product']}__r{j['repeat']}" for j in p['jobs']),
            'unregistered native trial identity')
    before=set(a['prior_entered']);after=set(a['untouched'])
    require(len(before)==len(a['prior_entered'])==11 and len(after)==len(a['untouched'])==7 and
            not before & after and before|after==ids and len(ids)==len(p['jobs'])==18,'original 11+7 partition differs')
    prior=a['prior_evidence_sha256']
    require(len(prior)==16 and Counter(Path(k).name for k in prior)=={'candidate.patch':9,'scored.json':7},
            'wrong original evidence inventory')
    for name,digest in prior.items():
        file=Path(name)
        require(file.parent.parent==root and file.parent.name in before and file.name in ('scored.json','candidate.patch')
                and sha(file)==digest,'original scored row or patch changed: '+name)
    return root,state,p,a


def recovered(root,plan,job,actor,spec):
    fields,refs=dask_orphan.read(root,plan,job,actor)
    cap=Path(refs['dask_orphan_capture']['path']).parent
    original=cap/'retained-workspace.patch'
    verdict=doc(cap/'retained-grade.json')
    require(verdict['trial']==job['trial_id'] and verdict['capture_sha256']==refs['dask_orphan_capture']['sha256']
            and verdict['patch_sha256']==refs['dask_orphan_retained_patch']['sha256'] and verdict['scope']=='retained artifact only'
            and verdict['timed_submission_proven'] is False and verdict['official'] is None
            and type(verdict['official_exit']) is int and verdict['official_exit']!=0,'unbound retained artifact review')
    files=grading_paths(cap/'official',plan['instance'])
    unchanged_inputs(files,spec,original.read_text(),True)
    require(not list((cap/'official').rglob('report.json')) and failed_as(files,'patch_apply_failed'),
            'retained artifact has no reproducible independent scoring disposition')
    return fields['status']


def reconcile(root,plan,draft,context,orphans):
    spec,labels,_,inputs=context
    jobs={j['trial_id']:j for j in plan['jobs']}
    rows=draft['rows']
    require(type(draft['planned']) is int and len(rows)==draft['planned']==18 and
            [r['trial_id'] for r in rows]==list(jobs),'draft does not contain the ordered original 18 seats')
    for r in rows:
        tid=r['trial_id'];j=jobs[tid];w=root/tid
        require(all(r[k]==v for k,v in j.items()),'draft row identity differs')
        actor=doc(w/'receipt.json')
        require((actor['task'],actor['model'],actor['product'],actor['wiretap_tag'])==
                (plan['instance'],j['model'],j['product'],tid) and actor['image']==plan['image']
                and actor['timeout']==plan['timeout_seconds'] and actor['prompt_sha256']==plan['prompt_sha256']
                and actor['base_commit']==spec['base_commit'] and actor['requested_effort']==actor['effective_effort']=='high',
                'actor receipt differs from frozen trial')
        score=w/'scored.json';patch=w/'candidate.patch';directory=root/('grade-'+tid)
        if score.exists():
            require(tid not in orphans and doc(score)==r and actor['status']==r['status']
                    and r['status'] in ('submitted','agent_timeout','product_error') and sha(patch)==r['patch_sha256']
                    and r['seconds']==actor['agent_seconds'],'draft differs from original scored actor or patch')
            paths=grading_paths(directory,plan['instance']);report=paths['report'];g=r['grade']
            require(list(directory.rglob('report.json'))==[report] and g['report']==str(report),'ambiguous original official grade')
            bind_grader(directory,plan['instance'],report,spec,patch.read_text(),inputs['gold']['test_script']['sha256'])
            graded=doc(report)[plan['instance']];got=outcomes(graded,labels)
            counts={k:{s:len(v) for s,v in graded['tests_status'][k].items()} for k in GROUPS}
            require(sha(report)==g['sha256'] and type(graded['resolved']) is bool
                    and r['resolved'] is g['resolved'] is graded['resolved'] and all(v is not None for v in got.values())
                    and g['tests']==counts and r['on_time_pass'] is (r['status']=='submitted' and r['resolved']),
                    'draft differs from official test population, scores or delivery')
        else:
            require(r['status']=='infra_review' and r['resolved'] is None and r['on_time_pass'] is None
                    and r['error_type'] in ('RuntimeError','CalledProcessError'),'unrecognized unscored native disposition')
            if tid in orphans:
                require(r['error_type']=='RuntimeError' and actor['status']=='running','orphan draft mutation')
                continue
            require(actor['status'] in ('submitted','agent_timeout','product_error'),'unresolved original native actor')
            cause=original_cause(directory,spec['image'],spec)
            require(cause in ORIGINAL_FAILURES,'unclassified original verifier failure: '+tid)
            files=grading_paths(directory,plan['instance'])
            unchanged_inputs(files,spec,patch.read_text(),cause=='patch_apply_failed')
    n=sum(r['resolved'] is not None for r in rows)
    passed=sum(r['on_time_pass'] is True for r in rows)
    require(type(draft['scored']) is int and draft['scored']==n and type(draft['on_time_passes']) is int
            and draft['on_time_passes']==passed,'original matrix totals differ')
    return n,passed


def publish(path,body):
    if path.exists() or path.is_symlink():
        require(raw(path)==body,'refusing to replace a different original final report')
        return 'already_published'
    with tempfile.NamedTemporaryFile(dir=path.parent,prefix='.dask-final-',delete=False) as f:
        temp=Path(f.name)
        try:
            f.write(body);f.flush();os.fsync(f.fileno())
            try:
                os.link(temp,path)
            except FileExistsError:
                require(raw(path)==body,'competing different final report')
                return 'already_published'
            parent=os.open(path.parent,os.O_RDONLY|os.O_DIRECTORY)
            try:
                os.fsync(parent)
            finally:
                os.close(parent)
            return 'published'
        finally:
            temp.unlink(missing_ok=True)


def tick(data,check_only=False):
    root,state,plan,admission=admitted(data)
    draft=state/'pending-report.json';done=state/'queue-finished.json'
    spec=doc(data/'datasets/engineering-public-reserve-b/verifier'/plan['instance']/'task.json')
    require(sha(data/'datasets/engineering-public-reserve-b/verifier'/plan['instance']/'task.json')==plan['verifier_sha256'],
            'frozen verifier task changed')
    orphans={}
    affected=[j for j in plan['jobs'] if dask_orphan.exact(root,j)]
    require(len(affected)==2,'wrong number of incident-exposed seats')
    waiting=[]
    for j in affected:
        tid=j['trial_id']
        verdict=data/'jobs'/dask_orphan.INCIDENT/'frozen-actors'/tid/'retained-grade.json'
        if not verdict.exists():
            waiting.append(tid)
            continue
        orphans[tid]=recovered(root,plan,j,doc(root/tid/'receipt.json'),spec)
    state_info=dict(previously_entered=11,originally_unissued=7,prior_artifacts_verified=16,orphan_states=orphans)
    if waiting:
        require(not (root/'report.json').exists(),'final report exists despite missing host reviews')
        return dict(status='waiting_for_host_reviews',waiting=waiting,**state_info)
    require(Counter(orphans.values())==Counter(('timeout','unverified')),'expected two reconciled orphan receipts')
    if not (draft.is_file() and done.is_file()):
        require(not (root/'report.json').exists(),'unexpected final report before continuation closure')
        return dict(status='waiting_for_queue',**state_info)
    with (root/'runner.lock').open('rb') as lock:
        try:
            fcntl.flock(lock,fcntl.LOCK_SH|fcntl.LOCK_NB)
        except BlockingIOError:
            return dict(status='waiting_for_queue_lock',**state_info)
        body=raw(draft);matrix=json.loads(body);finished=doc(done)
        context=project_files(root/'plan.json',plan,admission['plan_sha256'])
        n,passed=reconcile(root,plan,matrix,context,orphans)
        require(finished.get('pending_final_reconciliation') is True and type(finished.get('native_return_code')) is int
                and finished['native_return_code']==int(n<18),'queue exit marker contradicts draft')
        require(raw(draft)==body,'draft changed during final verification')
        path=root/'report.json'
        require(not path.is_symlink(),'unexpected original final report symlink')
        if check_only and not path.exists():
            status='verified'
        else:
            status=publish(path,body)
        return dict(status=status,original_scored=n,original_on_time_passes=passed,
                    draft_sha256=hashlib.sha256(body).hexdigest(),**state_info)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--once',action='store_true',help='run one check and publish if ready')
    parser.add_argument('--check',action='store_true',help='one read-only preflight or final validation')
    parser.add_argument('--interval',type=int,default=60)
    args=parser.parse_args()
    require(1<=args.interval<=3600,'invalid polling interval')
    last=None
    while True:
        state=tick(DEFAULT,check_only=args.check)
        if last!=state:
            print(json.dumps(state),flush=True);last=state
        if args.once or args.check or not state['status'].startswith('waiting'):
            return
        time.sleep(args.interval)


if __name__=='__main__':
    main()
