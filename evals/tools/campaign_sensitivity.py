"""Bind the 48 continue-policy activity claims to their own original actor traces."""
from collections import Counter
import hashlib
from itertools import product
import json
from pathlib import Path

from eval_manifest import index_plan
from switch_sensitivity_report import MODELS, ORDERS, PRODUCTS, SUITE, require

COHORT='work-switch-sensitivity-continue-high-dec01-a'
FORMAL='work-switch-formal-high-dec01-a'
DIRECTORIES={'routine':'calendar-capacity','conflict':'catalog-identifiers','changing-state':'alert-levels',
             'restart-and-investigation':'lineup-handoff'}


def evidence(path):
    require(path.resolve()==path,'campaign evidence traverses a symlink')
    raw=path.read_bytes()
    return json.loads(raw),{'path':str(path),'sha256':hashlib.sha256(raw).hexdigest()}


def claims(data_root):
    data=Path(data_root).resolve()
    root=data/'runs'/COHORT
    plan,plan_ref=evidence(root/'plan.json')
    ledger,ledger_ref=evidence(root/'trial_plan.json')
    source=data/'runs'/FORMAL/'plan.json'
    formal,source_ref=evidence(source)
    require(plan['suite']==SUITE and plan['checkpoint_policy']=='continue' and ledger['run_id']==COHORT
            and plan['planned_trials']==48 and plan['source_formal_denominator']==formal['planned_trials']==432
            and formal['suite']=='work-switch-formal-v1' and Path(plan['source_formal_plan']).parts[-3:]==source.parts[-3:]
            and plan['source_formal_plan_sha256']==source_ref['sha256'],'wrong sensitivity or source cohort')
    require(plan['reasoning_effort']==formal['reasoning_effort']=='high' and
            all(plan[k]==formal[k] for k in ('image','model_profiles','timeout_seconds','network','base_url','total_token_cap'))
            and set(plan['model_profiles'])==set(MODELS),'sensitivity model or budget configuration differs')
    first={}
    for t in formal['tasks']:
        first.setdefault(t['family'],t)
    require({k:v['directory'] for k,v in first.items()}==DIRECTORIES and list(first.values())==plan['tasks'],
            'sensitivity fixtures differ from the registered formal subset')
    fixtures={t['task']:t for t in first.values()}
    blocks={}
    for b in plan['blocks']:
        fixture=fixtures[b['task']]
        require(b['repeat']==1 and b['model'] in MODELS and b['directory']==fixture['directory'],'wrong sensitivity block')
        suffix=f"{b['directory']}__m{list(MODELS).index(b['model'])+1}__r1"
        strict=FORMAL+'__'+suffix
        source_block=[v for v in formal['blocks'] if v['id']==strict]
        require(b['id']==COHORT+'__'+suffix and b['source_block']==strict and len(source_block)==1 and
                all(source_block[0][k]==b[k] for k in ('task','model','repeat','products','conditions','directory'))
                and Counter(b['products'])==Counter(PRODUCTS) and Counter(b['conditions'])==Counter(ORDERS.keys()),
                'sensitivity block identity or source rotation differs')
        blocks[b['task'],b['model']]=b
    require(len(blocks)==len(plan['blocks'])==8 and set(blocks)==set(product(fixtures,MODELS)),'incomplete sensitivity blocks')
    rows=list(index_plan(ledger).values())
    wanted=set(product(fixtures,MODELS,PRODUCTS,ORDERS))
    trace_root=data/'wiretap/isolated-actors-dec01'
    result=[]
    for t in rows:
        model=t['suite'].removeprefix(SUITE+'/')
        key=(t['task'],model,t['product'],t['condition'])
        require(t['suite']==SUITE+'/'+model and t['repeat']==1 and key in wanted,'unexpected sensitivity cell')
        wanted.remove(key)
        block=blocks[key[:2]]
        tag=f"{block['id']}__{t['product']}__{t['condition']}"
        directory=root/block['id']
        local_path=directory/'plan.json'
        receipt_path=directory/t['product']/t['condition']/'receipt.json'
        trace=trace_root/tag
        row=dict(group='switch_sensitivity',cell_id=t['trial_id'],status='unobserved',trace=None,subgroup='continue',
                 in_progress=False,model=model,product=t['product'],task=t['task'],condition=t['condition'],repeat=1,
                 sources=[plan_ref,ledger_ref,source_ref],source_design_block=block['source_block'])
        try:
            if local_path.is_file() or receipt_path.is_file() or trace.exists():
                local,ref=evidence(local_path)
                row['sources'].append(ref)
                require(local['suite']==SUITE and local['checkpoint_policy']=='continue' and local['model']==model
                        and local['task']==t['task'] and local['suite_sha256']==fixtures[t['task']]['sha256']
                        and all(local[k]==plan[k] for k in ('image','reasoning_effort','timeout_seconds','network'))
                        and Counter((v['product'],v['condition']) for v in local['trials'])==Counter(product(PRODUCTS,ORDERS)),
                        'block plan differs from sensitivity cell')
            if receipt_path.is_file():
                receipt,ref=evidence(receipt_path)
                row['sources'].append(ref)
                require((receipt['task'],receipt['model'],receipt['product'],receipt['condition'])==key
                        and receipt['checkpoint_policy']=='continue' and receipt['wiretap_tag']==tag
                        and all(receipt[k]==plan[k] for k in ('image','timeout_seconds')),'unbound sensitivity receipt')
                row.update(status=receipt['status'],in_progress=receipt['status'] in ('running','preparing'))
                if trace.is_dir():
                    require(trace.resolve()==trace,'sensitivity trace escaped its native cohort')
                    row['trace']=str(trace)
                else:
                    row['reason']='recorded actor has no matching trace directory'
            elif trace.exists():
                row['reason']='trace exists without an actor receipt'
        except (OSError,TypeError,KeyError,ValueError) as exc:
            row.update(status='unverified',trace=None,reason=str(exc))
        result.append(row)
    require(not wanted and len(result)==48,'incomplete sensitivity trial identities')
    return result
