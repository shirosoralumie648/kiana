"""Reconcile a frozen SWE-EVO actor's mutable receipt for usage attribution only."""
import hashlib
import json
import math
from pathlib import Path
import time

import formal_report
import swe_trace_binding


WRITER_SHA='44389c9faa78dad9f5896ca97348c52433d08bc807c5c872af6f5a3fdbfa5040'
FINAL={'submitted','agent_timeout','product_error'}


def require(ok,message):
    if not ok:
        raise ValueError(message)


def newly_observed(row,plan,plan_sha,group):
    """Resolve a first actor receipt published after a ledger still reported the job missing."""
    require(row['status']=='missing' and not row['artifacts'] and plan['files']['run_candidate.py']==WRITER_SHA,
            'previous ledger has conflicting SWE-EVO identity evidence')
    stage='formal' if group=='formal' else 'calibration'
    root=Path(row['run'])
    observed_plans={}
    candidates=formal_report.public_rows(root,formal_report.Snapshot(),observed_plans,time.time(),
                reserved=stage=='formal' and plan['instance']!=formal_report.DVC,
                stage=stage,expected_instance=row['task'])
    current=next((r for r in candidates if r.get('trial_id')==row['trial_id']),None)
    dimensions=('track','task','model','repeat','condition','product','run','manifest','trial_id')
    require(observed_plans.get(row['manifest'])==plan_sha and current and
            all(current[k]==row[k] for k in dimensions) and current['status'] not in ('stale','missing','unbound')
            and current['artifacts'].get('receipt'),'no independently admitted current SWE-EVO actor receipt')
    return current


def original_artifacts(row,job,rec,folder,files,*,transition):
    """If the old ledger or a subsequent score names a patch, require that very patch."""
    refs=[]
    old=row['artifacts']
    patch=folder/'candidate.patch'
    score=folder/'scored.json'
    scored_ref=old.get('scored')
    declared=[old[k] for k in ('patch','unscored_patch') if k in old]
    observed_score=scored_ref or score.is_file()
    if not (observed_score or declared or (transition and patch.is_file())):
        return refs
    require(patch.is_file() and patch.resolve()==patch,'missing or redirected original SWE-EVO patch')
    patch_hash=formal_report.digest_file(patch)
    proof={'path':str(patch),'sha256':patch_hash}
    require(all(ref==proof for ref in declared),'original SWE-EVO patch differs from ledger')
    refs.append(proof)
    if observed_score:
        require(rec['status'] in FINAL,'SWE-EVO score precedes terminal actor receipt')
        require(not scored_ref or scored_ref['path']==str(score),'wrong original SWE-EVO scored path')
        doc,ref=files.get(score,scored_ref['sha256'] if scored_ref else None)
        require(all(doc[k]==job[k] for k in ('trial_id','product','model','repeat')) and
                doc['status']==rec['status'] and doc['patch_sha256']==patch_hash,
                'original SWE-EVO score names a different actor or patch')
        refs.append(ref)
    return refs


def actor_context(row,plan,rec,folder,files):
    dataset='engineering-public-reserve-b' if plan['instance'] in (formal_report.DVC,formal_report.DASK) else 'engineering-public-20261201'
    task_path=Path(row['run']).parent.parent/'datasets'/dataset/'actor'/plan['instance']/'task.json'
    task,tref=files.get(task_path,plan['public_sha256'])
    require(task.get('base_commit') and rec.get('base_commit')==task['base_commit'],'wrong original SWE-EVO base commit')
    refs=[tref]
    model,product=row['model'],row['product']
    url=plan['gateway'].rstrip('/')+'/trial/'+folder.name
    home=folder/'actor/home'
    context={'registered_actor_route':url}
    if product in ('codex','kiana'):
        cfg=home/('.codex/config.toml' if product=='codex' else '.kiana/agent/models.json')
        if cfg.exists() or cfg.is_symlink():
            raw,ref=swe_trace_binding.source(cfg)
            if product=='codex':
                swe_trace_binding.codex_config(raw,url)
            else:
                provider=json.loads(raw)['providers']['eval']
                require(provider['baseUrl']==url and provider['api']=='anthropic-messages' and
                        [m['id'] for m in provider['models']]==[model],'wrong original Kiana provider route or model')
            refs.append(ref)
            context['verified_actor_config']=ref
    elif product=='claude-code' and rec['status']=='submitted' and (home/'.claude/projects/-workspace').exists():
        context['verified_native_session_prefix']=swe_trace_binding.session_file(home,rec['turn'].get('session_id'))
    return refs,context


def read(row,plan,job,path,files,*,first=False):
    ref=row['artifacts']['receipt']
    require(ref['path']==str(path),'foreign original SWE-EVO receipt')
    rec,now=files.get(path)
    expected={'task':plan['instance'],'product':job['product'],'model':job['model'],'wiretap_tag':job['trial_id'],
              'image':plan['image'],'timeout':plan['timeout_seconds'],'requested_effort':plan['effort'],
              'prompt_sha256':plan['prompt_sha256'],'profile_sha256':plan['files']['gateway_models.json']}
    require(all(rec.get(k)==v for k,v in expected.items()),'original SWE-EVO actor differs from frozen job')
    if plan['effort'] in ('low','high'):
        require(rec.get('effective_effort')==plan['effort'],'original SWE-EVO effective effort differs')
    extra=[]
    transition=None
    if ref['sha256']!=now['sha256']:
        # The pinned producer atomically replaces one JSON file. Only status, turn and
        # agent_seconds are assigned after initialization. A terminal receipt is never rewritten
        # by the independent grader. Prove the actual predecessor, including all original bytes.
        require(plan['files']['run_candidate.py']==WRITER_SHA and row['status'] in ('running','overdue'),
                'SWE-EVO receipt changed outside the original actor transition')
        require(not ({'patch','unscored_patch','scored','official_grade'} & row['artifacts'].keys()),
                'running SWE-EVO ledger already declares a patch or score')
        require(hashlib.sha256((json.dumps(rec,indent=2,allow_nan=False)+'\n').encode()).hexdigest()==now['sha256'],
                'current SWE-EVO actor receipt serialization differs from frozen writer')
        status=rec['status']
        require(status in FINAL|{'running'} and rec.get('reward') is None,'invalid successor actor status')
        added={'agent_seconds'} if status in FINAL else set()
        if status=='submitted':
            added.add('turn')
            require(isinstance(rec.get('turn'),dict) and rec['turn'].get('product')==job['product'],
                    'submitted SWE-EVO receipt lacks the original product turn')
        require({k for k in ('turn','agent_seconds') if k in rec}==added,'invalid successor receipt fields')
        if status in FINAL:
            elapsed=rec['agent_seconds']
            require(type(elapsed) in (int,float) and math.isfinite(elapsed) and elapsed>=0,
                    'invalid SWE-EVO actor duration')
        prior={k:v for k,v in rec.items() if k not in added}
        predecessors=[]
        for old_status in (('preparing',) if status=='running' else ('preparing','running')):
            prior['status']=old_status
            raw=(json.dumps(prior,indent=2,allow_nan=False)+'\n').encode()
            if hashlib.sha256(raw).hexdigest()==ref['sha256']:
                predecessors.append(old_status)
        require(len(predecessors)==1,'current SWE-EVO receipt cannot reproduce the exact ledger predecessor')
        transition={'ledger_status':row['status'],'previous_actor_status':predecessors[0],
                    'current_actor_status':status,'previous_receipt':dict(ref),'current_receipt':now,
                    'frozen_writer_sha256':WRITER_SHA}
    if transition or first:
        refs,context=actor_context(row,plan,rec,path.parent,files)
        extra.extend(refs)
        if transition:
            transition.update(context)
    extra.extend(original_artifacts(row,job,rec,path.parent,files,transition=transition is not None))
    return rec,now,transition,extra
