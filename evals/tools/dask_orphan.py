"""Reconcile the two original running receipts affected by the 2026-12-01 Dask recorder loss."""
from datetime import datetime
import hashlib
import json
from pathlib import Path
import re

RUN='evo-dask-high-formal-dec01-a'
TASK='dask__dask_2023.6.0_2023.6.1'
MODEL='workbuddy/glm-5.3-flash'
INCIDENT='wiretap-continuity-dec01-1957'
PINS={
    'admission':'6fd6ccd2f64a1160cdffefebc70fe9af579f0b73ad141967030f663397fb3c79',
    'incident':'5202624adc0efefb0c3176f6268ad40775a56019cddde5655c9e0858f66ce840',
    'deadline':'7844983d68931f42d745636cb3b314448830f15a5704b93532b65f99e75707dd',
    'postdeadline':'888b083ecaf948cf35025a8fe8ea90491710a73d5b412ad0f12c87c85c8682a3',
    'claude-code':'57b8002871e1d324284cb2a053298fbbff565153e5371ad9a768bddf0a4d18a1',
    'kiana':'616f79c13b78f99f893ab015cf0222f0bbab2c7f11d044c35ea5daf53b9611af',
}


def require(ok, message):
    if not ok:
        raise ValueError('Dask actor recovery: '+message)


def exact(root,job):
    return (root.name==RUN and job.get('model')==MODEL and job.get('product') in ('claude-code','kiana')
            and type(job.get('repeat')) is int and job['repeat']==2
            and job['trial_id']==f"{RUN}__glm-5.3-flash__{job['product']}__r2")


def read(root,plan,job,actor):
    root=Path(root)
    if not exact(root,job):
        return None
    refs={}
    def pinned(name,path,digest=None,as_bytes=False):
        require(path.resolve()==path and path.is_file(),'missing or redirected '+name)
        raw=path.read_bytes()
        sha=hashlib.sha256(raw).hexdigest()
        require(not digest or sha==digest,'changed '+name)
        refs['dask_orphan_'+name]={'path':str(path),'sha256':sha}
        return raw if as_bytes else json.loads(raw)

    tid,product=job['trial_id'],job['product']
    require(root.parent.name=='runs' and plan['instance']==TASK and plan['stage']=='formal'
            and plan['effort']=='high' and plan['timeout_seconds']==5400 and [j for j in plan['jobs'] if j['trial_id']==tid]==[job],
            'wrong frozen job')
    data=root.parent.parent
    incident=data/'jobs'/INCIDENT
    proof=pinned('admission',data/'jobs/dask-native-continuation-dec01/admission.json',PINS['admission'])
    require(proof['original_run']==str(root) and pinned('plan',root/'plan.json',proof['plan_sha256'])==plan
            and tid in proof['prior_entered'] and tid not in proof['untouched']
            and proof['terminal_report_requires_affected_actor_reconciliation'] is True,'continuation identity mismatch')
    work=root/tid
    cap=pinned('capture',incident/'frozen-actors'/tid/'capture.json',PINS[product])
    require(cap['trial']==tid and cap['original_receipt']==str(work/'receipt.json')
            and cap['workspace']==str(work/'actor/workspace') and Path(cap['seed']).parent==work
            and cap['native_image']==plan['image'] and cap['exporter_sha256']==plan['files']['run_candidate.py'],
            'snapshot identity mismatch')
    require(pinned('running_receipt',work/'receipt.json',cap['original_receipt_sha256'])==actor
            and (actor['task'],actor['model'],actor['product'],actor['wiretap_tag'])==(TASK,MODEL,product,tid)
            and actor['status']=='running' and actor['timeout']==plan['timeout_seconds'] and actor['image']==plan['image']
            and actor['requested_effort']==actor['effective_effort']=='high' and actor['prompt_sha256']==plan['prompt_sha256']
            and actor.get('reward') is None and not (work/'scored.json').exists() and not (work/'candidate.patch').exists(),
            'original actor is no longer the recorded unresolved attempt')
    change=incident/'frozen-actors'/tid/'retained-workspace.patch'
    require(len(pinned('retained_patch',change,cap['patch_sha256'],as_bytes=True))==cap['patch_bytes'],
            'retained workspace size differs')
    boundary=pinned('incident',incident/'boundary.json',PINS['incident'])
    require(boundary['kind']=='evaluation_infrastructure_incident' and boundary['pre_recovery_tcp']=='ECONNREFUSED'
            and boundary['health']['ok'] is True and boundary['exact_outage_start_unix'] is None,'unbound wiretap interruption')
    traces=[x for x in boundary['boundary_traces'] if x['trace']==tid]
    require(len(traces)==1 and traces[0]['last_before'] and bool(traces[0]['first_after'])==(product=='claude-code'),
            'wrong original incident trace')
    for side in ('last_before','first_after'):
        sample=traces[0][side]
        if sample:
            path=data/'wiretap/isolated-actors-dec01'/tid/f"turn-{sample['turn']:04d}.meta.json"
            require(sample['path']==str(path),'neighboring wire sample')
            meta=pinned(side,path,sample['sha256'])
            require(meta['trial_id']==tid and meta['turn']==sample['turn']
                    and meta['status_code']==sample['http_status']==200,'wire sample identity mismatch')
    fields=dict(raw_status='running',infrastructure_incident=INCIDENT,product_causality='unverified',
                timed_submission_proven=False,retained_artifact_timing='exact_deadline_workspace_unproven',
                grade_disposition='orphan_retained_workspace_only')
    if product=='kiana':
        fields.update(status='unverified',reason='original native terminal event unavailable after recorder interruption')
    else:
        deadline=pinned('deadline',incident/'dask-glm-claude-r2-deadline.json',PINS['deadline'])
        observed=pinned('postdeadline',incident/'dask-glm-claude-r2-postdeadline-stat.json',PINS['postdeadline'])
        start=deadline['native_start_utc']
        require(re.fullmatch(r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{6,9}Z',start),'invalid native UTC start')
        native_start=datetime.fromisoformat(start[:26]+'+00:00').timestamp()
        upper=deadline['deadline_upper_unix']
        require((deadline['trial'],deadline['actor_receipt_path'],deadline['running_receipt_sha256'],deadline['image'])==
                (tid,cap['original_receipt'],cap['original_receipt_sha256'],cap['native_image'])
                and re.fullmatch(r'[0-9a-f]{64}',deadline['container'])
                and cap['observed_container_states']==[deadline['container']+' true']
                and deadline['time_limit_seconds']==plan['timeout_seconds'] and abs(native_start+plan['timeout_seconds']-upper)<1e-5
                and upper<deadline['observed_running_unix']<=deadline['paused_unix']<=cap['sampled_unix']
                and abs(deadline['paused_unix']-upper-deadline['late_freeze_seconds'])<1e-5,'invalid native deadline witness')
        require(observed['freeze_record_sha256']==refs['dask_orphan_deadline']['sha256']
                and deadline['paused_unix']<=observed['sampled_unix']<=cap['sampled_unix']
                and observed['workspace']==cap['workspace']
                and any(re.search(r'\bclaude$',p) for p in observed['processes'])
                and any(upper*1e9<f['mtime_ns']<=deadline['paused_unix']*1e9 and f['ctime_ns']>upper*1e9
                        for f in observed['files']),'late native workspace evidence differs')
        fields.update(status='timeout',reason='original native actor remained active past its frozen deadline',
                      late_freeze_seconds=deadline['late_freeze_seconds'],deadline_upper_unix=upper)
    return fields,refs


def verify_cell(cell, root):
    if not exact(root,cell):
        return False
    require(cell['track']=='engineering' and cell['task']==TASK and cell['condition']=='project'
            and cell['run']==str(root),'wrong report coordinates')
    plan=json.loads((root/'plan.json').read_bytes())
    jobs=[j for j in plan['jobs'] if j['trial_id']==cell['trial_id']]
    require(len(jobs)==1,'missing original trial')
    receipt=root/cell['trial_id']/'receipt.json'
    raw=receipt.read_bytes()
    expected,refs=read(root,plan,jobs[0],json.loads(raw))
    artifacts=cell['artifacts']
    require(artifacts.get('receipt')=={'path':str(receipt),'sha256':hashlib.sha256(raw).hexdigest()}
            and all(cell.get(k)==v for k,v in expected.items())
            and {k:v for k,v in artifacts.items() if k.startswith('dask_orphan_')}==refs
            and not set(artifacts).intersection({'scored','patch','official_grade'}),
            'primary attribution differs from the original running actor and independent review')
    return True
