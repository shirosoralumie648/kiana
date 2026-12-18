"""Reconcile physical model requests across the registered evaluation campaign without calling a model."""
import argparse
from collections import Counter, defaultdict
from datetime import datetime, timezone
from decimal import Decimal
import fcntl
import hashlib
import json
import os
from pathlib import Path
import stat
import time

import formal_report as formal
import formal_usage as usage
import swe_trace_binding
from eval_manifest import trial_id
from wiretap_cost import DEFAULT_TARIFF, TURN, decimal_text


GROUPS={'formal':'正式三轨','high':'High 校准','queue_effort':'持久队列档位','pydantic_effort':'Pydantic 档位',
        'switch_sensitivity':'切换敏感性','pilots':'探针及早期试跑','ablation':'Work 消融'}
PRIMARY='swe-pro-six-high-suite-dec01'
PYDANTIC={'high':'evo-pydantic-high-cal-b','low':'evo-pydantic-low-cal-d','ultra':'evo-pydantic-ultra-cal-c'}
REG=Path(__file__).resolve().parents[1]/'suites/engineering/heldout/ablation/registration.json'
REG_HASH='85d89b170fe37901d6fde0352b41a3e7cd947d28ee7b64efffe9bd08bbda3384'
ACTIVE={'running','overdue','preparing','started_unconfirmed','awaiting_grade','dispatch_without_terminal','in_progress'}
WAIT={'missing','planned','not_dispatched','unbound','control_invalid','control_review'}


def require(ok,message):
    if not ok:
        raise ValueError(message)


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


class Inputs:
    def __init__(self):
        self.files={}

    def get(self,path,expected=None):
        path=Path(path)
        require(path.is_file() and path.resolve()==path,'missing or redirected original: '+str(path))
        if path not in self.files:
            raw=path.read_bytes()
            self.files[path]=(json.loads(raw),{'path':str(path),'sha256':sha(raw)})
        doc,ref=self.files[path]
        if expected is not None:
            require(ref['sha256']==expected,'source hash differs from ledger: '+str(path))
        return doc,ref


def one(rows,criteria):
    matches=[r for r in rows if all(r.get(k)==v for k,v in criteria.items())]
    require(len(matches)==1,'not a unique frozen plan cell')
    return matches[0]


def read_claim(group,row,plans,data,files):
    run=Path(row['run'])
    model,product,task=row['model'],row['product'],row['task']
    c=row['condition'];tid=row.get('trial_id');status=row['status']
    identifier=tid or '/'.join((run.name,product,c,str(row['repeat'])))
    item=dict(group=group,cell_id=identifier,subgroup=row.get('requested_effort') or row['track'],
              model=model,product=product,status=status,in_progress=status in ACTIVE,trace=None,sources=[])
    try:
        require(run.parent==data/'runs' and run.resolve()==run,'foreign run')
        path=Path(row['manifest'])
        require(path.parent==run and path.name in {'protocol.json','plan.json','manifest.json'},'foreign plan')
        plan,ref=files.get(path,plans[str(path)])
        item['sources'].append(ref)
        wire=data/'wiretap/isolated-actors-dec01'
        artifact=row['artifacts'].get('receipt')
        public_job=None
        if row['track']=='swe':
            master=one(plan['plan']['trials'],{'trial_id':tid,'task':task,'product':product,'condition':model,'repeat':row['repeat']})
            require(master['suite']=='swe-pro-v2-'+('formal' if group=='formal' else 'calibration')
                    and tid==trial_id(run.name,master),'wrong SWE set')
            short=sha(task.encode())[:16]
            matrix=Path(plan['external_matrices'].get(task,run/'tasks'/short/(run.name+'-'+short)))
            require(matrix.is_relative_to(data/'runs') and (matrix.parent==data/'runs' or matrix.parent==run/'tasks'/short),
                    'wrong native SWE matrix root')
            native=trial_id(matrix.name,master);tag=product+'__'+native
            if not artifact and row['artifacts'].get('submission'):
                artifact=row['artifacts']['submission']
                expected=matrix/native/'submitted.json'
            else:
                expected=matrix/native/'receipt.json'
            if artifact:
                p=matrix/'protocol.json';local,lref=files.get(p,row['artifacts']['local_protocol']['sha256'])
                require(lref['path']==row['artifacts']['local_protocol']['path'] and local['plan']['run_id']==matrix.name
                        and local['official_image'].endswith('@'+plan['images'][task]) and {**master,'trial_id':native} in local['plan']['trials'],
                        'wrong native SWE plan')
                item['sources'].append(lref)
        elif row['track']=='switch':
            if group=='formal':
                block=one(plan['blocks'],{'model':model,'task':task,'repeat':row['repeat']})
                ledger_path=run/'trial_plan.json'
                ledger,lref=files.get(ledger_path,plans[str(ledger_path)])
                master=one(ledger['trials'],{'trial_id':tid,'task':task,'product':product,'repeat':row['repeat'],'condition':c})
                require(master['suite']==plan['suite']+'/'+model and trial_id(run.name,master)==tid
                        and product in block['products'] and c in block['conditions'],'wrong switch identity')
                item['sources'].append(lref)
                blockdir=run/block['id']
            else:
                require(plan['model']==model and plan['task']==task and plan['reasoning_effort']=='high','wrong switch calibration')
                one(plan['trials'],{'product':product,'condition':c})
                blockdir=run
            expected=blockdir/product/c/'receipt.json'
            tag=blockdir.name+'__'+product+'__'+c
        elif path.name=='manifest.json':
            master=one(plan['plan']['trials'],{'trial_id':tid,'task':task,'product':product,'condition':c,'repeat':row['repeat']})
            require(plan['plan']['run_id']==run.name and tid==trial_id(run.name,master) and plan['model']==model
                    and plan['reasoning_effort']==row['requested_effort'],'wrong queue identity')
            expected=run/(tid+'.json');tag=product+'__'+tid
        elif 'ledger' in plan:
            master=one(plan['ledger']['trials'],{'trial_id':tid,'task':task,'product':product,'condition':model,'repeat':row['repeat']})
            require(tid==trial_id(run.name,master) and plan['wiretap_root']==str(wire),'wrong engineering identity')
            expected=run/'trials'/tid/'receipt.json';tag=product+'__'+tid
            if not artifact and row['artifacts'].get('dispatch'):
                artifact=row['artifacts']['dispatch'];expected=expected.with_name('dispatch.json')
        else:
            public_job=one(plan['jobs'],{'trial_id':tid,'product':product,'model':model,'repeat':row['repeat']})
            require(plan['instance']==task and tid==f"{run.name}__{model.split('/')[-1]}__{product}__r{row['repeat']}",'wrong public engineering job')
            expected=run/tid/'receipt.json';tag=tid
        item['expected_trace']=str(wire/tag)
        rec=None
        evidence_row=row
        if public_job and not artifact and row['status']=='missing' and expected.is_file() and (wire/tag).is_dir():
            from campaign_evo_receipt import newly_observed
            evidence_row=newly_observed(row,plan,ref['sha256'],group)
            artifact=evidence_row['artifacts']['receipt']
            item['new_evo_receipt_after_ledger']={'ledger_status':row['status'],'current_status':evidence_row['status'],
                                                  'receipt':artifact,'controls':plan['controls']}
        if artifact:
            require(artifact['path']==str(expected),'wrong original receipt location')
            if public_job:
                from campaign_evo_receipt import read
                rec,rref,transition,extra=read(evidence_row,plan,public_job,expected,files,first=evidence_row is not row)
                item['sources'].extend(extra)
                if transition:
                    item['original_receipt_transition']=transition
            else:
                rec,rref=files.get(expected,artifact['sha256'])
            if path.name=='manifest.json':
                require(rec['trial_id']==tid and rec['attempt']==1 and
                        (not row.get('wiretap_trace') or row['wiretap_trace']==str(wire/tag)),'wrong queue receipt')
            elif row['track']=='swe' and expected.name=='submitted.json':
                require((rec['model'],rec['product'],rec['tag'])==(model,product,tag),'wrong SWE submission')
            elif row['track']=='swe' and 'wiretap_tag' not in rec:
                require(rec.get('trial_id')==native and rec.get('attempt')==1,'wrong interrupted SWE receipt')
            else:
                require(rec['wiretap_tag']==tag and rec.get('product',product)==product and rec.get('model',model)==model
                        and rec.get('task',task)==task and (row['track']!='swe' or rec.get('trial_id')==native),
                        'wrong original wire tag')
            item.update(trace=str(wire/tag),receipt_sha256=rref['sha256'])
            item['sources'].append(rref)
        if row['track']=='swe' and (wire/tag).is_dir() and (rec is None or
                expected.name=='receipt.json' and 'wiretap_tag' not in rec):
            proof=swe_trace_binding.original(row,wire,plans[str(path)],usage.fingerprint,rec,view_factory=CaptureView.read)
            item.update(trace=proof['trace'],original_swe_usage_binding=proof)
            item['sources'].extend(ref for ref in proof['sources'] if ref not in item['sources'])
        elif artifact and row['track']=='swe' and expected.name=='receipt.json' and 'wiretap_tag' not in rec:
            item.update(trace=None,reason='original interrupted trial has no physical capture')
        elif not artifact:
            item['reason']='no original receipt or dispatch proof'
    except (OSError,KeyError,ValueError,TypeError) as error:
        item.update(trace=None,reason='identity unverified: '+str(error))
    return item


def pydantic(data,files):
    base=data/'runs';master,master_ref=files.get(base/'evo-pydantic-effort-comparison-dec01/plan.json')
    require(master['total']==18 and master['per_level']==6 and master['levels']=={k:str(base/v) for k,v in PYDANTIC.items()},
            'Pydantic effort registration mismatch')
    result=[]
    for level,name in PYDANTIC.items():
        run=base/name;p,ref=files.get(run/'plan.json')
        require(p['instance']==master['task'] and p['effort']==level and len(p['jobs'])==6
                and all(p[k]==master[k] for k in ('prompt_sha256','source_sha256','image','timeout_seconds'))
                and {(j['product'],j['model']) for j in p['jobs']}=={(c,m) for c in formal.PRODUCTS for m in formal.MODELS},
                'wrong Pydantic effort cohort')
        for job in p['jobs']:
            tid=job['trial_id'];require(tid==f"{name}__{job['model'].split('/')[-1]}__{job['product']}__r1" and job['repeat']==1,'wrong Pydantic trial')
            receipt=run/tid/'receipt.json';status='planned'
            if receipt.is_file():
                raw,rref=files.get(receipt);status=raw['status']
                require((raw['wiretap_tag'],raw['requested_effort'],raw['model'],raw['product'],raw['task'],raw['prompt_sha256'],
                         raw['timeout'],raw['image'])==(tid,level,job['model'],job['product'],p['instance'],p['prompt_sha256'],p['timeout_seconds'],p['image']),
                        'wrong Pydantic receipt')
            item=dict(group='pydantic_effort',subgroup=level,cell_id=tid,status=status,model=job['model'],product=job['product'],
                in_progress=status in ACTIVE,trace=str(data/'wiretap/isolated-actors-dec01'/tid) if receipt.is_file() else None,
                sources=[master_ref,ref]+([rref] if receipt.is_file() else []))
            if receipt.is_file():item['receipt_sha256']=rref['sha256']
            if level=='high':item['reuse_of']='high'
            result.append(item)
    return result


def ablation(data,files):
    reg,regref=files.get(REG,REG_HASH)
    root=data/reg['result_root'];source=reg['ledger']['trials']
    require(len(source)==len({c['trial_id'] for c in source})==360,'invalid ablation identities')
    proto=None
    if (root/'execution-protocol.json').is_file():
        proto,pref=files.get(root/'execution-protocol.json')
        require(proto['registration_sha256']==REG_HASH and proto['wiretap_root']==str(data/'wiretap/isolated-actors-dec01'),
                'wrong ablation execution protocol')
    for cell in source:
        tid=cell['trial_id'];tag='kiana__'+tid
        item=dict(group='ablation',subgroup=cell['track'],cell_id=tid,status='not_dispatched',model=cell['model'],product='kiana',
                   in_progress=False,trace=None,sources=[regref])
        folder=root/cell['result_dir'];marker=folder/'dispatch.json'
        if marker.exists():
            require(proto is not None,'ablation dispatch without frozen protocol')
            req,ref=files.get(marker)
            require(all(req[k]==v for k,v in cell.items()) and req['execution_protocol_sha256']==pref['sha256']
                    and req['registration_sha256']==REG_HASH and req['wiretap_tag']==tag,'wrong ablation dispatch')
            item.update(status='dispatch_without_terminal',in_progress=True,trace=str(data/'wiretap/isolated-actors-dec01'/tag))
            item['sources'] += [pref,ref]
            if (folder/'receipt.json').is_file():
                rec,rr=files.get(folder/'receipt.json')
                require(all(rec[k]==v for k,v in cell.items()) and rec['dispatch_sha256']==ref['sha256'] and rec['wiretap_tag']==tag
                        and rec['execution_protocol_sha256']==pref['sha256'] and rec['attempt']==1,'wrong ablation receipt')
                item.update(status=rec['status'],in_progress=False,receipt_sha256=rr['sha256'])
                item['sources'].append(rr)
        yield item


def load_claims(data):
    from campaign_sensitivity import claims as sensitivity
    from campaign_pilots import claims as pilots
    files=Inputs()
    ledger,lref=files.get(data/'reports/formal-900-live.json')
    cal,cref=files.get(data/'reports/calibration-96-live.json')
    require(ledger['total']['planned']==len(ledger['trials'])==900 and len(cal['high']['cells'])==96
            and len(cal['durable_queue_efforts']['cells'])==18,'wrong source denominators')
    require(cal['source_runs_root']==str(data/'runs') and cal['trace_root']==str(data/'wiretap/isolated-actors-dec01'),
            'calibration source root mismatch')
    claims=[read_claim('formal',row,ledger['plans'],data,files) for row in ledger['trials']]
    for row in cal['high']['cells']:
        claims.append(read_claim('high',row,cal['sources'],data,files))
    for row in cal['durable_queue_efforts']['cells']:
        item=read_claim('queue_effort',row,cal['sources'],data,files)
        if row['requested_effort']=='high':
            item['reuse_of']='high'
        claims.append(item)
    claims.extend(pydantic(data,files))
    claims.extend(sensitivity(data))
    claims.extend(pilots(data))
    claims.extend(ablation(data,files))
    return claims,{'formal_ledger':{**lref,'as_of':ledger['read_finished_utc']},
                   'calibration_ledger':{**cref,'as_of':cal['generated_at']}}


def capture_roots(data):
    return [data/'wiretap'/n for n in ('isolated-actors-dec01','native-cal-dec01')]+[
        data/'runs'/n/'wiretap' for n in ('connectivity-v11-dec01-a','frozen-harbor-probe-dec01-a')]


class AbsentFile:
    """Keep a file that arrived after the snapshot invisible to both analysis passes."""
    def __init__(self,name):
        self.name=name

    def exists(self):
        return False

    def read_bytes(self):
        raise FileNotFoundError(self.name)


class CaptureView:
    """Fixed directory membership with the original paths and trial identity."""
    def __init__(self,directory,files,identity):
        self.directory=directory
        self.name=directory.name
        self.files=files
        self.identity=identity
        turns={}
        for filename in files:
            name=filename.partition('.')[0]
            number=int(name[5:])
            require(number>=1 and turns.setdefault(number,name)==name,'ambiguous physical request sequence')
        self.turns=[turns[n] for n in sorted(turns)]

    @classmethod
    def read(cls,directory):
        d=directory.lstat()
        require(stat.S_ISDIR(d.st_mode) and directory.resolve()==directory,'redirected physical capture')
        files={}
        with os.scandir(directory) as entries:
            for entry in entries:
                if TURN.fullmatch(entry.name):
                    s=entry.stat(follow_symlinks=False)
                    require(stat.S_ISREG(s.st_mode),'non-regular physical capture file')
                    files[entry.name]=(s.st_ino,s.st_size,s.st_mtime_ns,s.st_ctime_ns)
        return cls(directory,files,(d.st_dev,d.st_ino))

    def fingerprint(self,epoch):
        # Byte-compatible with the frozen formal_usage.fingerprint cache and SWE ownership proof.
        rows=sorted((k,*v) for k,v in self.files.items())
        return sha(epoch.encode()+json.dumps(rows,separators=(',',':')).encode())

    def iterdir(self):
        return (self.directory/name for name in self.files)

    def is_dir(self):
        return self.directory.is_dir()

    def resolve(self):
        return self.directory

    def __str__(self):
        return str(self.directory)

    def __truediv__(self,name):
        return self.directory/name if name in self.files else AbsentFile(name)


def bound_swe_view(current,binding):
    snapshot=binding['verified_snapshot']
    require(binding['trace']==str(current.directory) and list(current.identity)==snapshot['directory_identity'],
            'original SWE capture directory replaced since attribution')
    names=snapshot['files']
    require(set(names)<=current.files.keys(),'original SWE capture files missing since attribution')
    original=CaptureView(current.directory,{n:current.files[n] for n in names},current.identity)
    require(original.fingerprint(swe_trace_binding.EPOCH)==binding['trace_fingerprint'],
            'original SWE capture files changed since attribution')
    turns=set(snapshot['endpoint_verified_turns'])
    require(turns and all(t+'.req.json' in original.files and t+'.meta.json' in original.files for t in turns),
            'original SWE attribution lacks request or endpoint evidence')
    return CaptureView(current.directory,{n:s for n,s in original.files.items() if n.partition('.')[0] in turns},
                       current.identity)


def measure_capture(directory,owner,profiles,pricing,cache,formal_cache):
    view=CaptureView.read(directory)
    binding=owner.get('original_swe_usage_binding')
    if binding:
        swe_trace_binding.recheck_actor_sources(binding)
        view=bound_swe_view(view,binding)
    stamp=view.fingerprint(pricing)
    owner_key=[owner.get(k) for k in ('group','cell_id','model','product')]
    hit=cache.get(str(directory)) or {}
    if hit.get('key')!=stamp:
        hit=formal_cache.get(str(directory)) or {}
    value=hit.get('value') or {}
    if (hit.get('key')!=stamp or hit.get('owner',owner_key)!=owner_key or
            value.get('token_breakdown',{}).get('schema')!=usage.BREAKDOWN_SCHEMA):
        value=usage.analyze_trace(view,profiles)
    final=CaptureView.read(directory)
    require(final.identity==view.identity,'physical capture directory replaced during read')
    if binding:
        bound_swe_view(final,binding)
        swe_trace_binding.recheck_actor_sources(binding)
    changed=[n for n,s in view.files.items() if final.files.get(n)!=s]
    if changed:
        # Never carry an old aggregate over a rewrite, rotation or truncation. Reprice just the
        # earlier unchanged requests from the source and verify those again after the read.
        require(not binding,'original SWE ownership evidence changed during measurement')
        boundary=min(int(n.partition('.')[0][5:]) for n in changed)
        files={n:s for n,s in view.files.items() if int(n.partition('.')[0][5:])<boundary}
        require(files,'first physical request changed during read')
        view=CaptureView(directory,files,view.identity)
        stamp=view.fingerprint(pricing)
        value=usage.analyze_trace(view,profiles)
        final=CaptureView.read(directory)
        require(final.identity==view.identity and all(final.files.get(n)==s for n,s in files.items()),
                'physical capture prefix changed during recheck')
    require(len(view.turns)==value['requests'],'physical request count differs')
    deferred={n.partition('.')[0] for n in final.files.keys()-view.files.keys()}
    deferred.update(n.partition('.')[0] for n in changed)
    cache[str(directory)]={'key':stamp,'owner':owner_key,'value':value,'turns':view.turns}
    # Complete values only describe a snapshot with no known unmeasured tail. The price and
    # token lower bounds remain grounded in exactly the listed, freshly verified files.
    out={'turns':view.turns,'fingerprint':stamp,'measurement':value,
         'capture_state':'verified_prefix' if deferred else 'snapshot'}
    if deferred:
        out['deferred_turns']=sorted(deferred,key=lambda t:int(t[5:]))
        out['measurement']={**value,'logical_tokens_complete':None,'complete_tariff_usd':None}
    return out


def amount(rows,key):
    values=[Decimal(str(r[key])) for r in rows if r.get(key) is not None]
    return decimal_text(sum(values)) if values else None


def summarize(records,claims):
    measured=[r for r in records if r.get('measurement') is not None]
    values=[r['measurement'] for r in measured]
    count=len(records)
    complete_logic=sum(v['logical_tokens_complete'] is not None for v in values)
    complete_price=sum(v['complete_tariff_usd'] is not None for v in values)
    return {'registered_claims':len(claims),'statuses':dict(Counter(x['status'] for x in claims)),
            'in_progress_claims':sum(bool(x.get('in_progress')) for x in claims),
            'without_bound_physical_trace':sum(not x.get('physical_trace') for x in claims),
            'reused_physical_traces':sum(bool(x.get('physically_reused')) for x in claims),
            'explicit_high_reuse_claims':sum(x.get('reuse_of')=='high' for x in claims),
            'verified_evo_receipt_transitions':sum(bool(x.get('original_receipt_transition')) for x in claims),
            'verified_new_evo_receipts_after_ledger':sum(bool(x.get('new_evo_receipt_after_ledger') and x.get('physical_trace')) for x in claims),
            'unique_attributed_traces':count,'measured_traces':sum(v['requests']>0 for v in values),
            'traces_with_deferred_turns':sum(r.get('capture_state')=='verified_prefix' for r in measured),
            'known_request_identities':sum(len(r.get('turns',[])) for r in records),
            'requests':sum(v['requests'] for v in values),
            'requests_with_usage':sum(v['usage_requests_observed'] for v in values),
            'requests_with_complete_usage':sum(v['usage_requests_complete'] for v in values),
            'fully_priced_requests':sum(v['requests_fully_priced'] for v in values),
            'missing_request_sequence_numbers':sum(v['missing_request_sequence_numbers'] for v in values),
            'traces_with_complete_usage':complete_logic,'traces_with_complete_tariff':complete_price,
            'observed_logical_tokens_lower_bound':usage.count_sum(values,'logical_tokens_lower_bound'),
            'complete_logical_tokens_in_bound_captures':usage.count_sum(values,'logical_tokens_complete') if count and count==complete_logic else None,
            'observed_tariff_lower_bound_usd':amount(values,'tariff_lower_bound_usd'),
            'complete_tariff_usd_in_bound_captures':amount(values,'complete_tariff_usd') if count and count==complete_price else None,
            'actual_billed_usd':None}


def collect(data,claims,tariff,cache,formal_cache):
    allowed=set(capture_roots(data))
    raw=tariff.read_bytes()
    profiles=json.loads(raw,parse_int=Decimal,parse_float=Decimal)
    pricing=usage.hash_bytes(raw+usage.ANALYZER_SOURCE_DIGEST)
    groups=defaultdict(list);physical={};seen=set()
    for item in claims:
        for key in ('physical_trace','physically_reused'):
            item.pop(key,None)
        group=item['group'];key=(group,item['cell_id'])
        require(group in GROUPS and key not in seen,'duplicate campaign claim '+str(key))
        seen.add(key);groups[group].append(item)
        path=item.get('trace')
        if not path:
            continue
        d=Path(path)
        require(d.parent in allowed and d.resolve()==d and d.name not in ('','.','..'),'trace outside registered capture roots')
        if not d.is_dir():
            item['reason']='bound original identity has no trace directory'
            continue
        item['physical_trace']=str(d)
        physical.setdefault(d,[]).append(item)

    results=[];quarantined=[]
    for directory,bindings in sorted(physical.items()):
        owners=[b for b in bindings if not b.get('reuse_of')]
        # High is the only preregistered cross-view physical alias in these ledgers.
        valid_alias=(len(owners)==1 and (len(bindings)==1 or owners[0]['group']=='high' and
            all(b is owners[0] or (b.get('reuse_of')=='high' and b['group'] in ('queue_effort','pydantic_effort')
                and b.get('receipt_sha256') and b['receipt_sha256']==owners[0].get('receipt_sha256')
                and b['cell_id']==owners[0]['cell_id'] and b.get('model')==owners[0].get('model')
                and b.get('product')==owners[0].get('product')) for b in bindings)))
        ids=[{'group':b['group'],'cell_id':b['cell_id']} for b in bindings]
        if not valid_alias:
            quarantined.append({'trace':str(directory),'claims':ids,'reason':'unproven physical reuse or competing owners'})
            for b in bindings:
                b.pop('physical_trace',None);b['reason']='unresolved shared physical capture'
            continue
        owner=owners[0]
        for b in bindings:
            b['physically_reused']=b is not owner
        record={'directory':str(directory),'group':owner['group'],'subgroup':owner.get('subgroup') or 'unspecified',
                'cell_id':owner['cell_id'],'claims':ids,'measurement':None}
        try:
            record.update(measure_capture(directory,owner,profiles,pricing,cache,formal_cache))
            if owner.get('model') and set(record['measurement']['request_models'])-{owner['model']}:
                record['profile_issue']='observed request model differs from scheduled model'
        except (OSError,ValueError,KeyError,TypeError) as error:
            record['issue']=type(error).__name__+': '+str(error)[:250]
        results.append(record)
    # Only inspect immediate children of known evaluation wiretap roots. No unrelated request bodies are opened.
    inventory=[]
    for root in sorted(allowed):
        if not root.exists():
            continue
        require(root.is_dir() and root.resolve()==root,'redirected evaluation trace root')
        for p in sorted(root.iterdir()):
            if (p.is_dir() or p.is_symlink()) and p not in physical:
                inventory.append(str(p))
    pending=defaultdict(list)
    for item in claims:
        if item.get('expected_trace') and not item.get('physical_trace'):
            pending[item['expected_trace']].append({k:item.get(k) for k in ('group','cell_id','status','reason')})
    explanations=[{'path':path,'possible_plan_claims':pending[path],
                   'reason':'expected tag, missing or conflicting original ownership evidence' if pending[path]
                            else 'no reverse binding from a registered original'}
                  for path in inventory]
    return {'schema':1,'generated_utc':datetime.now(timezone.utc).isoformat(),'tariff':{'path':str(tariff),'sha256':sha(raw)},
            'capture_roots':list(map(str,sorted(allowed))),'total':summarize(results,claims),
            'groups':{k:summarize([r for r in results if r['group']==k],groups[k]) for k in GROUPS},
            'subgroups':{k:{s:summarize([r for r in results if r['group']==k and r['subgroup']==s],members)
                     for s,members in subgroup_rows(groups[k]).items()} for k in GROUPS},
            'quarantined':quarantined,'unbound_directories':inventory,'unbound_directory_evidence':explanations,
            'physical_traces':results,'claims':claims}


def subgroup_rows(claims):
    result=defaultdict(list)
    for item in claims:
        result[item.get('subgroup') or 'unspecified'].append(item)
    return result


def markdown(report,json_path):
    total=report['total']
    def tok(x):return '—' if x is None else f'{x:,}'
    def usd(x):return '—' if x is None else str(Decimal(x).quantize(Decimal('0.0001'),rounding='ROUND_FLOOR'))
    lines=['# 整场评测的去重用量账','',f"截至 {report['generated_utc']}，按原计划和回执可归属 {total['unique_attributed_traces']} 个独立旁路，"
           f"其中 {total['measured_traces']} 个已有可计量请求。{total['requests']:,} 个已计量物理请求合计至少 "
           f"{tok(total['observed_logical_tokens_lower_bound'])} 个逻辑 token，按冻结网关价的费用下界为 "
           f"{usd(total['observed_tariff_lower_bound_usd'])} 美元。实付金额未知。",'',
           '| 实验 | 登记席位 | 运行或待评分 | 已复用旁路 | 独立旁路 | 完整用量请求 / 已计量请求 | 完整定价请求 / 已计量请求 | 逻辑 token 下界 | 网关美元下界 |',
           '|---|---:|---:|---:|---:|---:|---:|---:|---:|']
    def row(label,g):
        return f"| {label} | {g['registered_claims']} | {g['in_progress_claims']} | {g['reused_physical_traces']} | {g['unique_attributed_traces']} | {g['requests_with_complete_usage']}/{g['requests']} | {g['fully_priced_requests']}/{g['requests']} | {tok(g['observed_logical_tokens_lower_bound'])} | {usd(g['observed_tariff_lower_bound_usd'])} |"
    for key,label in GROUPS.items():
        lines.append(row(label,report['groups'][key]))
    lines+=['',f"归属旁路中，有 {total['traces_with_complete_usage']}/{total['unique_attributed_traces']} 个具备完整逻辑计数，"
            f"{total['traces_with_complete_tariff']}/{total['unique_attributed_traces']} 个具备完整估价。"
            f"已知存在 {total['missing_request_sequence_numbers']} 个缺失序号。完整录制范围的逻辑 token 为 "
            f"{tok(total['complete_logical_tokens_in_bound_captures'])}，完整网关估价为 "
            f"{usd(total['complete_tariff_usd_in_bound_captures'])} 美元。横线表示缺证。"
            f"本轮读取期间，{total['traces_with_deferred_turns']} 个旁路有请求记录发生变化，"
            "其已核实部分计入下界，待核请求序号见逐目录账。",'',
            '同一次真实请求以经过归属核验的旁路目录及 turn 序号去重。持久队列和 Pydantic 各 6 个 high 身份复用 High 校准，'
            '其物理消耗记在 High 校准。敏感性实验的严格检查点参照沿用正式成绩，独立消费来自 continue 分支。'
            '旁路中原始供应方 usage 如实取证，网关价与实付分列。正在运行的录制还会增长。只有全部已归属录制的逐请求数据完整时才给出覆盖范围内的完整值。','',
            f"已列出 {len(report['unbound_directories'])} 个无法从本次登记反向归属的目录，"
            f"{len(report['quarantined'])} 个旁路存在未获授权的跨试次重用或争议。它们的流量排除在上述金额和 token 外。"
            '原题原补丁的独立评分与重评分不产生新的模型请求。','',
            '## 档位与早期试跑','',
            '| 实验 | 登记席位 | 运行或待评分 | 已复用旁路 | 独立旁路 | 完整用量请求 / 已计量请求 | 完整定价请求 / 已计量请求 | 逻辑 token 下界 | 网关美元下界 |',
            '|---|---:|---:|---:|---:|---:|---:|---:|---:|']
    past=total['verified_evo_receipt_transitions']
    first=total['verified_new_evo_receipts_after_ledger']
    if past or first:
        before=lines.index('## 档位与早期试跑')
        lines[before:before]=[f"公开工程原生回执在正式账读取后推进。本轮有 {past} 席能从新回执精确复算正式账中的旧 SHA，"
                              f"另有 {first} 席的首份回执经原计划和双对照复核。用量按原试次累计，成绩沿用正式账。",'']
    bindings=[c for c in report['claims'] if c.get('original_swe_usage_binding') and c.get('physical_trace')]
    if bindings:
        n=sum(c['original_swe_usage_binding']['turns_checked'] for c in bindings)
        verified=sum(len(c['original_swe_usage_binding']['verified_snapshot']['endpoint_verified_turns']) for c in bindings)
        text=f"核对总清单与任务清单、原生客户端配置或会话后，{len(bindings)} 个 SWE 原试次共核查 {n} 份请求正文，"
        text+=f"其中 {verified} 个请求的原旁路标签、序号及端点通过核验。仅核实到端点且在计量时证据仍一致的请求进入用量账，交付状态沿用原账。"
        before=lines.index('## 档位与早期试跑')
        lines[before:before]=[text,'']
    for key in ('queue_effort','pydantic_effort','pilots','ablation'):
        for sub,g in sorted(report['subgroups'][key].items()):
            lines.append(row(GROUPS[key]+' / '+sub,g))
    lines+=['',f"[逐目录、请求序号、复用关系和原证据 SHA]({json_path}) · "
             f"[正式 900 席快照]({report['sources']['formal_ledger']['path']}) · [校准原账]({report['sources']['calibration_ledger']['path']})"]
    return '\n'.join(lines)+'\n'


def publish(args):
    data=args.data_root.resolve()
    report_paths=[p.resolve() for p in (args.json,args.markdown,args.cache)]
    require(len(set(report_paths))==3 and not any(p.is_relative_to(data/d) for p in report_paths for d in ('wiretap','runs','datasets','counterfactuals')),
            'output overlaps evaluation evidence')
    for p in report_paths:
        require(p not in (data/'reports/formal-usage-cache.json',data/'reports/formal-900-live.json',
                           data/'reports/calibration-96-live.json',args.tariff.resolve()),'output overlaps campaign input')
    protected=(data/'reports/formal-900-usage.json',Path(__file__).resolve().parents[2]/'target/kiana-eval-reports/three-way-formal-usage.md')
    require(not any(p in protected for p in report_paths),'output overlaps formal usage report')
    lock=args.cache.with_name(args.cache.name+'.lock')
    require(lock.resolve() not in report_paths,'output overlaps campaign lock')
    lock.parent.mkdir(parents=True,exist_ok=True)
    with lock.open('a') as stream:
        fcntl.flock(stream,fcntl.LOCK_EX|fcntl.LOCK_NB)
        claims,sources=load_claims(data)
        old=json.loads(args.cache.read_bytes()) if args.cache.is_file() else {}
        cached=old.get('traces',{}) if old.get('schema')==1 else {}
        formal_path=data/'reports/formal-usage-cache.json'
        fc=json.loads(formal_path.read_bytes()) if formal_path.exists() else {}
        result=collect(data,claims,args.tariff.resolve(),cached,fc)
        result['sources']=sources
        formal.write(args.cache,json.dumps({'schema':1,'traces':cached},separators=(',',':'),allow_nan=False)+'\n')
        formal.write(args.json,json.dumps(result,ensure_ascii=False,indent=2,allow_nan=False)+'\n')
        formal.write(args.markdown,markdown(result,args.json.resolve()))
        return result['total']


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--data-root',type=Path,default=Path('/data/kiana-evals'))
    p.add_argument('--tariff',type=Path,default=DEFAULT_TARIFF)
    p.add_argument('--json',type=Path,default=Path('/data/kiana-evals/reports/campaign-usage.json'))
    p.add_argument('--cache',type=Path,default=Path('/data/kiana-evals/reports/campaign-usage-cache.json'))
    p.add_argument('--markdown',type=Path,default=Path(__file__).resolve().parents[2]/'target/kiana-eval-reports/three-way-campaign-usage.md')
    p.add_argument('--watch-seconds',type=int,default=0,help='refresh until stopped; default produces one snapshot')
    args=p.parse_args()
    if args.watch_seconds<0:p.error('negative refresh interval')
    os.umask(0o077)
    while True:
        try:
            report=publish(args)
            print(json.dumps({k:report[k] for k in ('registered_claims','unique_attributed_traces','requests','observed_tariff_lower_bound_usd')}),flush=True)
        except (ValueError,OSError,TypeError,KeyError,IndexError,RuntimeError) as exc:
            if not args.watch_seconds:
                p.exit(2,str(exc)+'\n')
            print('Campaign refresh deferred: '+type(exc).__name__,flush=True)
        if not args.watch_seconds:
            return
        time.sleep(args.watch_seconds)


if __name__=='__main__':
    main()
