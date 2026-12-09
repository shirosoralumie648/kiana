"""Build the first-release 900-cell formal report from frozen runs and original receipts."""
import argparse
from collections import Counter, defaultdict
from datetime import datetime, timezone
import hashlib
from itertools import combinations, product
import json
import math
import os
from pathlib import Path
import sys
import tempfile
import time
from swe_native_outcome import attribute as swe_attribute, saved_wire_confirms
from swe_preparation import REGISTRY, SUITE as SWE_SUITE, preparation_events, preparation_markdown, preparation_summary

sys.path.insert(0, str(SWE_SUITE))
try:
    from public_verifier import PUBLIC_VERIFIER, RAW as PUBLIC_RAW, required_names, validated_pair
    from controls import verifier_command
finally:
    sys.path.remove(str(SWE_SUITE))

PRODUCTS = ('kiana', 'codex', 'claude-code')
MODELS = ('workbuddy/deepseek-v4.1-flash', 'workbuddy/glm-5.3-flash')
TRACKS = ('swe', 'switch', 'engineering')
LABELS = {'swe':'仓库编程', 'switch':'任务切换', 'engineering':'大型工程'}
DECIDED = {'passed', 'failed', 'timeout', 'product_error', 'budget_exhausted'}
CLOSED = DECIDED | {'stale', 'unverified', 'infra_error'}
DVC = 'iterative__dvc_3.12.0_3.13.0'
DASK = 'dask__dask_2023.6.0_2023.6.1'


def require(value, message):
    if not value:
        raise ValueError(message)


class Snapshot:
    def __init__(self):
        self.files = {}

    def read(self, path):
        if path not in self.files:
            try:
                content = path.read_bytes()
            except FileNotFoundError:
                self.files[path] = (None, None)
            else:
                self.files[path] = (json.loads(content), hashlib.sha256(content).hexdigest())
        return self.files[path][0]

    def sha(self, path):
        self.read(path)
        return self.files[path][1]


def digest_file(path):
    h = hashlib.sha256()
    with path.open('rb') as f:
        for block in iter(lambda: f.read(1024 * 1024), b''):
            h.update(block)
    return h.hexdigest()


def cell(track, task, model, repeat, condition, product_name, run, manifest, trial_id):
    return dict(track=track, task=task, model=model, repeat=repeat, condition=condition,
                product=product_name, run=str(run) if run else None,
                manifest=str(manifest) if manifest else None, trial_id=trial_id,
                status='missing', actual_cost_usd=None, artifacts={})


def classify(status, reward):
    if status in ('agent_timeout','timeout'):
        return 'timeout'
    if status in ('product_error','client_error'):
        return 'product_error'
    if status in ('budget_exhausted','infra_error'):
        return status
    if status in ('completed','submitted','checkpoint_failed') and type(reward) in (int, float) and reward in (0, 1):
        return 'passed' if reward == 1 else 'failed'
    return 'unverified'


def link(row, kind, path, snapshot, *, json_file=True):
    if json_file:
        value = snapshot.read(path)
        if value is not None:
            row['artifacts'][kind] = {'path':str(path),'sha256':snapshot.sha(path)}
        return value
    if path.is_file():
        row['artifacts'][kind] = {'path':str(path),'sha256':digest_file(path)}
        return row['artifacts'][kind]['sha256']


def receipt_status(row, record, reward=None):
    row['raw_status'] = record.get('status')
    row['status'] = classify(record.get('status'), record.get('reward') if reward is None else reward)
    # Raw prices, subscriptions or token estimates do not establish cash payment.
    amount = record.get('actual_cost_usd')
    if amount is None and record.get('cost_source') == 'billed':
        amount = record.get('cost_usd')
    if type(amount) in (int,float) and math.isfinite(amount) and amount >= 0:
        row['actual_cost_usd'] = amount


def in_progress(row, started, limit, now):
    overdue = type(started) in (int,float) and type(limit) in (int,float) and now > started + limit
    row['status'] = 'overdue' if overdue else 'running'
    row['started_at'] = started
    row['actor_timeout_seconds'] = limit


def guard(row, fn):
    try:
        fn()
    except (KeyError, ValueError, TypeError, OSError) as exc:
        row.update(status='stale', reason=str(exc))


def control_attempt(directory, task, image, snapshot):
    details, broken = {}, []
    for kind, expected in (('oracle', 1), ('nop', 0)):
        path = directory/kind/'result.json'
        ctrl = snapshot.read(path)
        if not ctrl or (ctrl.get('task'), ctrl.get('image'), ctrl.get('control')) != (task, image, kind):
            continue
        detail = {k:ctrl.get(k) for k in ('reward','exit_code','required','passed','verified','verifier_protocol')}
        detail.update(path=str(path), sha256=snapshot.sha(path))
        details[kind] = detail
        total, passed = detail['required'],detail['passed']
        if (type(total) is int and type(passed) is int and 0 <= passed <= total and total > 0
                and detail['verified'] is False and detail['reward'] == str(1-expected)
                and (passed == total) == bool(1-expected) and type(detail['exit_code']) is int
                and (detail['exit_code'] == 0) == bool(1-expected)):
            broken.append(kind)
    return dict(directory=str(directory), controls=details, broken=broken)


def ordinary_control_pair(details):
    if set(details) != {'oracle','nop'}:
        return False
    gold,nop = details['oracle'],details['nop']
    protocol = gold['verifier_protocol']
    if protocol != nop['verifier_protocol'] or protocol not in (
            None, {'version':1,'shell':['/bin/bash','-lc'],'network':'none'},
            {'version':2,'shell':['/bin/bash','-c'],'network':'none'}):
        return False
    return (all(type(row[k]) is int for row in (gold,nop) for k in ('required','passed','exit_code'))
            and gold['required']>0 and gold['required']==nop['required']
            and gold['verified'] is True and nop['verified'] is True
            and gold['reward']=='1' and gold['passed']==gold['required'] and gold['exit_code']==0
            and nop['reward']=='0' and 0<=nop['passed']<nop['required'] and nop['exit_code']!=0)


def registered_public_pair(work, task, image, snapshot):
    # The scheduler owns the raw-log, allowed upstream network and registration checks.
    directory, records, digest = validated_pair(work, task, image)
    registration = work/'verifier-registration.json'
    require(digest==snapshot.sha(registration), 'verifier registration changed during report read')
    controls = {}
    for name, record in zip(('oracle','nop'), records, strict=True):
        path = directory/name/'result.json'
        require(snapshot.read(path)==record, 'public control changed during report read')
        controls[name] = dict(path=str(path),sha256=snapshot.sha(path))
    return dict(registration=dict(path=str(registration),sha256=digest), controls=controls)


def check_public_grade(row, candidate, grade, registration_ref, task, image, snapshot):
    registration = snapshot.read(Path(registration_ref['path']))
    sha = registration_ref['sha256']
    directory = candidate/'grade'
    require(registration and registration['matrix']==str(candidate.parent)
            and candidate.name in registration['native_trial_ids'],
            'SWE public grade is outside the registered matrix or trial')
    task_dir = Path(registration['task_toml']).parent
    invocation = link(row,'official_invocation',directory/'invocation.json',snapshot)
    argv = verifier_command(task_dir,image,'patch',candidate/'candidate.patch',PUBLIC_VERIFIER)
    require(grade and grade.get('verifier_registration_sha256')==sha
            and grade.get('verifier_protocol')==PUBLIC_VERIFIER and invocation
            and invocation.get('verifier_registration_sha256')==sha
            and invocation.get('verifier_protocol')==PUBLIC_VERIFIER
            and (invocation.get('task'),invocation.get('image'),invocation.get('kind'),
                 invocation.get('argv'))==(task,image,'patch',argv)
            and grade.get('consistent') is True and set(grade.get('artifacts_sha256',{}))==set(PUBLIC_RAW),
            'SWE public grade is not bound to its registered verifier and patch')
    for name in PUBLIC_RAW:
        path = directory/name
        require(path.is_file() and not path.is_symlink()
                and link(row,'public_grade_'+name,path,snapshot,json_file=False)==grade['artifacts_sha256'][name],
                'SWE public grade raw file missing or changed: '+name)
    names = required_names(task_dir)
    tests = snapshot.read(directory/'output.json')['tests']
    require(isinstance(tests,list) and all(isinstance(t,dict) for t in tests),'invalid public verifier test output')
    passed = len(names & {t.get('name') for t in tests if t.get('status')=='PASSED'})
    reward = int(passed==len(names))
    require(type(grade.get('reward')) is int and grade['reward']==reward
            and (directory/'reward.txt').read_text().strip()==str(reward)
            and type(grade.get('required')) is int and grade['required']==len(names)
            and type(grade.get('passed')) is int and grade['passed']==passed
            and type(grade.get('exit_code')) is int and (grade['exit_code']==0)==bool(reward),
            'SWE public grade disagrees with raw official test labels, exit code or reward')


def swe_control_blocks(root, frozen, snapshot, *, cleared=None):
    queue = snapshot.read(root/'queue.json') or {}
    blocks = {}
    for task, digest in frozen['images'].items():
        short = hashlib.sha256(task.encode()).hexdigest()[:16]
        work = root/'tasks'/short
        image = REGISTRY+'@'+digest
        state = queue.get(task, {})
        source = root/'queue.json'
        target = snapshot.read(work/'targeted_run.json')
        if (target and (target.get('task'), target.get('image')) == (task,image)
                and state.get('status') != 'receipted' and
                (target.get('updated_at_unix',0)>state.get('updated_at_unix',float('inf'))
                 or ('updated_at_unix' not in state and state.get('status') in (None,'matrix_incomplete')))):
            state, source = target, work/'targeted_run.json'
        public = any((work/name).is_file() for name in ('upstream-verifier-registration.json','verifier-registration.json'))
        held = state.get('status') in ('control_mismatch','control_review')
        if not public and not held and state.get('status') not in ('awaiting_disk','awaiting_actor_disk'):
            continue
        attempts = [control_attempt(p,task,image,snapshot) for p in sorted((work/'controls').glob('attempt-*'))
                    if p.is_dir() and not p.is_symlink()]
        history = [a for a in attempts if a['broken']]
        error = None
        if public and (work/'verifier-registration.json').is_file():
            try:
                pair = registered_public_pair(work,task,image,snapshot)
                if cleared is not None:
                    cleared[task] = dict(**pair, earlier_failures=history)
                continue
            except (KeyError, ValueError, OSError, TypeError) as exc:
                error = str(exc)
        if not public and attempts and ordinary_control_pair(attempts[-1]['controls']):
            continue
        if not history and not held and not public:
            continue
        current = history[-1] if history else (attempts[-1] if attempts else {'controls':{},'broken':[]})
        broken = current['broken']
        reason = ', '.join(broken)+' 与预期相反' if broken else '对照证据待复核'
        blocks[task] = dict(status='control_invalid' if broken else 'control_review',
                            queue_status=state.get('status','unknown'), reason=reason, source=str(source),
                            source_sha256=snapshot.sha(source), controls=current['controls'])
        if public:
            blocks[task].update(registered_public_recheck=True, earlier_failures=history,
                                recheck_issue=error or '等待新登记的 v3 金控与空控')
    return blocks


def swe_rows(root, snapshot, plans, *, suite='swe-pro-v2-formal', wiretap_root=None, control_state=None):
    path = root / 'protocol.json'
    frozen = snapshot.read(path)
    plans[str(path)] = snapshot.sha(path)
    require(frozen and frozen['effort']=='high','missing high-effort SWE protocol')
    if control_state is None:
        cleared = {}
        blocks = swe_control_blocks(root, frozen, snapshot, cleared=cleared)
    else:
        blocks, cleared = control_state
    preparation=preparation_events(root,frozen,snapshot,suite,wiretap_root)
    for trial in frozen['plan']['trials']:
        if trial['suite'] != suite:
            continue
        task = trial['task']
        model = trial['condition']
        row = cell('swe',task,model,trial['repeat'],'single',trial['product'],root,path,trial['trial_id'])
        short = hashlib.sha256(task.encode()).hexdigest()[:16]
        matrix = Path(frozen['external_matrices'].get(task,root/'tasks'/short/f'{root.name}-{short}'))
        def load():
            proto = link(row,'local_protocol',matrix/'protocol.json',snapshot)
            if not proto:
                return
            expected = frozen['images'][task]
            if task in cleared or proto.get('verifier_registration_sha256'):
                require(task in cleared and proto.get('verifier_registration_sha256')==cleared[task]['registration']['sha256']
                        and proto['official_image']==REGISTRY+'@'+expected and proto.get('controls')==[
                            snapshot.read(Path(cleared[task]['controls'][kind]['path'])) for kind in ('oracle','nop')],
                        'SWE public verifier identity mismatch')
            require(proto['effort']=='high' and proto['official_image'].endswith('@'+expected),'SWE image/effort mismatch')
            matching = [x for x in proto['plan']['trials'] if
                        (x['task'], x['product'], x['condition'], x['repeat']) ==
                        (task,row['product'],model,row['repeat'])]
            require(len(matching)==1,'local trial mapping mismatch')
            candidate = matrix/matching[0]['trial_id']
            row['local_trial_id'] = matching[0]['trial_id']
            receipt = link(row,'receipt',candidate/'receipt.json',snapshot)
            if not receipt:
                if link(row,'submission',candidate/'submitted.json',snapshot):
                    row['status']='awaiting_grade'
                elif candidate.is_dir():
                    row['status']='started_unconfirmed'
                return
            require(receipt['trial_id']==matching[0]['trial_id'],'SWE receipt identity mismatch')
            receipt_status(row,receipt)
            if receipt.get('attribution_sha256') or row['status']=='product_error':
                proof=link(row,'attribution',candidate/'attribution.json',snapshot)
                if not receipt.get('attribution_sha256'):
                    row.update(status='unverified',reason='legacy native error lacks attribution evidence')
                else:
                    require(proof and snapshot.sha(candidate/'attribution.json')==receipt['attribution_sha256']
                            and proof.get('trial_id')==receipt['trial_id'] and proof.get('model')==model
                            and proof.get('product')==row['product'],'SWE native attribution identity/hash mismatch')
                    submitted=link(row,'submission',candidate/'submitted.json',snapshot)
                    require(submitted and submitted.get('native_error')==proof.get('native')
                            and submitted.get('patch_sha256')==receipt.get('patch_sha256'),
                            'SWE native diagnostic disagrees with submitted candidate')
                    for kind in ('request_profile','wiretap_summary'):
                        evidence=candidate/(kind+'.json')
                        link(row,kind,evidence,snapshot)
                        require(snapshot.sha(evidence) and snapshot.sha(evidence)==proof.get(kind+'_sha256'),
                                'SWE native error lacks its original '+kind)
                    require(swe_attribute(proof.get('native'),proof.get('transport'))==proof.get('status')==receipt['status'],
                            'SWE native error attribution conflicts with transport or client evidence')
                    require(saved_wire_confirms(receipt['status'],model,proof['transport'],
                            snapshot.read(candidate/'request_profile.json'),snapshot.read(candidate/'wiretap_summary.json')),
                            'SWE native attribution disagrees with its original wire evidence')
            if row['status'] in ('passed','failed'):
                grade=link(row,'grade',candidate/'grade'/'result.json',snapshot)
                patch=link(row,'patch',candidate/'candidate.patch',snapshot,json_file=False)
                if task in cleared or (grade or {}).get('verifier_protocol')==PUBLIC_VERIFIER:
                    require(task in cleared,'SWE public grade lacks a verified registered control pair')
                    check_public_grade(row,candidate,grade,cleared[task]['registration'],task,proto['official_image'],snapshot)
                require(grade and grade['reward']==receipt['reward'] and patch==receipt['patch_sha256']
                        and receipt.get('profile_observed') is True,'SWE grade, patch, or model profile mismatch')
        guard(row,load)
        if task in cleared:
            row['control_recheck'] = cleared[task]
        if task in blocks and (row['status']=='missing' or blocks[task].get('registered_public_recheck')):
            block=blocks[task]
            row.update(status=block['status'],reason=block['reason'],queue_status=block['queue_status'])
            row['artifacts']['dispatch_queue']={'path':block['source'],'sha256':block['source_sha256']}
            for kind, detail in block['controls'].items():
                row['artifacts'][kind]={k:detail[k] for k in ('path','sha256')}
        if task in preparation:
            info=preparation[task]
            row['preparation']={**info,'current_block':info['current_block'] and row['status']=='missing'}
        yield row


def switch_rows(root, snapshot, plans, now):
    path = root/'plan.json'
    plan = snapshot.read(path)
    ledger = snapshot.read(root/'trial_plan.json')
    plans[str(path)] = snapshot.sha(path)
    plans[str(root/'trial_plan.json')] = snapshot.sha(root/'trial_plan.json')
    require(plan and ledger and plan['reasoning_effort']=='high','missing high-effort switch ledger')
    blocks = {(b['task'],b['model'],b['repeat']): b for b in plan['blocks']}
    tasks = {t['task']:t['sha256'] for t in plan['tasks']}
    for trial in ledger['trials']:
        model = trial['suite'].removeprefix(plan['suite']+'/')
        task = trial['task']
        row=cell('switch',task,model,trial['repeat'],trial['condition'],trial['product'],root,path,trial['trial_id'])
        folder=root/blocks[task,model,trial['repeat']]['id']
        def load():
            record=link(row,'receipt',folder/row['product']/row['condition']/'receipt.json',snapshot)
            if not record:
                return
            local=link(row,'block_plan',folder/'plan.json',snapshot)
            require(local and local['suite_sha256']==tasks[task] and local['reasoning_effort']=='high'
                    and local['model']==model and record['image']==plan['image']
                    and all(record[k]==row[k] for k in ('model','task','product','condition')),
                    'switch receipt or block belongs to different configuration')
            if record['status']=='running':
                in_progress(row,record.get('started_at'),plan['timeout_seconds'],now)
                return
            receipt_status(row,record)
            if row['status'] in ('passed','failed'):
                final=record.get('final') or {}
                if record['status']=='checkpoint_failed':
                    require(record['reward']==0 and any((t.get('checkpoint') or {}).get('passed') is False
                            for t in record.get('turns',[])), 'checkpoint failure lacks independent verdict')
                else:
                    require(type(final.get('passed')) is bool and int(final['passed'])==record['reward']
                            and final.get('checks'), 'switch terminal reward lacks matching grader verdict')
        guard(row,load)
        yield row


def heldout_rows(root, snapshot, plans, now):
    path = root/'plan.json'
    plan = snapshot.read(path)
    plans[str(path)] = snapshot.sha(path)
    require(plan and plan['reasoning_effort']=='high','missing high-effort heldout ledger')
    for trial in plan['ledger']['trials']:
        task=trial['task']
        row=cell('engineering',task,trial['condition'],trial['repeat'],'project',trial['product'],root,path,trial['trial_id'])
        out=root/'trials'/trial['trial_id']
        def load():
            rec=link(row,'receipt',out/'receipt.json',snapshot)
            if not rec:
                dispatch=link(row,'dispatch',out/'dispatch.json',snapshot)
                if dispatch:
                    in_progress(row,dispatch.get('started_at'),plan['actor_wall_seconds'],now)
                return
            require(all(rec[k]==trial[k] for k in ('trial_id','task','product','condition','repeat'))
                    and rec['requested_effort']=='high','heldout receipt mismatch')
            identity=link(row,'project_identity',root/'projects'/task/'identity.json',snapshot)
            require(identity and identity['source']==plan['sources'][task],'heldout source mismatch')
            receipt_status(row,rec)
            if row['status'] in ('passed','failed'):
                grade=link(row,'grade',out/'external_grade.json',snapshot)
                require(grade and type(grade.get('passed')) is bool and int(grade['passed'])==rec['reward']
                        and grade.get('checks'),'heldout external verdict mismatch')
                if rec.get('wire_requests_match') is not True:
                    row.update(status='unverified',reason='missing or mismatched wire model/effort')
        guard(row,load)
        yield row


def public_unscored(row, rec, job, plan, root, snapshot):
    """Separate a grader still running from a final matrix that records an infrastructure error."""
    raw = rec['status']
    row.update(raw_status=raw, status='awaiting_grade' if raw=='submitted' else classify(raw,None))
    final = snapshot.read(root/'report.json')
    has_review=plan.get('stage')=='formal' and (root/'grading-reviews'/job['trial_id']).is_dir()
    if final is None and not has_review:
        return
    if final is not None:
        jobs = {j['trial_id']:j for j in plan['jobs']}
        results = {r['trial_id']:r for r in final['rows']}
        require(len(plan['jobs'])==len(jobs)==len(results)==len(final['rows'])==final['planned'] and results.keys()==jobs.keys(),
                'incomplete public matrix terminal report')
        result = results[job['trial_id']]
        require(all(result[k]==job[k] for k in ('product','model','repeat')) and result['status']=='infra_review'
                and result['resolved'] is None and result['on_time_pass'] is None and result.get('error_type'),
                'missing scored.json conflicts with public matrix terminal report')
        link(row,'matrix_final',root/'report.json',snapshot)
        row.update(grade_disposition='official_score_unavailable', grader_error_type=result['error_type'])
        if raw=='submitted':
            row.update(status='infra_error', reason='original submitted patch has no official score after matrix closure')
    patch = root/job['trial_id']/'candidate.patch'
    if patch.is_file():
        link(row,'unscored_patch',patch,snapshot,json_file=False)
    if not has_review:
        return
    from evo_grade_review import TERMINAL_UNSCORED, read_review
    try:
        review=read_review(root,plan,job,rec)
    except (OSError,KeyError,IndexError,TypeError,ValueError) as error:
        # Retain the original time limit and matrix verdict even if the supplementary evidence is unusable.
        row.update(grading_review_state='unverified_evidence',grading_review_issue=str(error))
        return
    if not review:
        return
    row['artifacts'].update(review['refs'])
    row.update(grade_disposition=review['disposition'],original_grader_classification=review['original_failure'])
    scored=review['scored']
    if raw=='submitted' and review['disposition'] in (*TERMINAL_UNSCORED,'same_patch_review_inconclusive'):
        row.update(status='unverified',reason='original patch has no official score after independent verifier replay')
    if scored is not None:
        row['artifacts']['patch']=row['artifacts']['unscored_patch']
        row.pop('reason',None)
        receipt_status(row,rec,int(scored['resolved']))


def public_rows(root, snapshot, plans, now, *, reserved=False, stage='formal', expected_instance=None):
    """The second slot is only bound once the current run's gold/noop gate is proven."""
    path = root/'plan.json' if root else None
    plan = snapshot.read(path) if path else None
    if path and plan:
        plans[str(path)] = snapshot.sha(path)
    admitted = False
    reason = 'awaiting public engineering admission'
    if plan:
        try:
            require(plan['stage']==stage and plan['effort']=='high','wrong engineering stage/effort')
            expected = (plan['instance'] != DVC if reserved else plan['instance'] == DVC)
            require(plan['instance'] == expected_instance if expected_instance else expected,
                    'duplicate or unexpected instance')
            for control,expected in zip(plan['controls'],(True,False),strict=True):
                evidence=Path(control['report'])
                official=snapshot.read(evidence)
                require(control['resolved'] is expected and snapshot.sha(evidence)==control['sha256'] and
                        official and official[plan['instance']]['resolved'] is expected,
                        'gold/noop artifact mismatch')
            admitted=True
        except (KeyError, ValueError, TypeError, OSError) as exc:
            reason=str(exc)
    if not admitted:
        require(reserved,reason)
        for model,repeat,name in product(MODELS,range(1,4),PRODUCTS):
            row=cell('engineering','public-engineering-slot-2',model,repeat,'project',name,root,path,None)
            row.update(status='unbound',intended_task=DASK,reason=reason)
            yield row
        return
    for j in plan['jobs']:
        task=plan['instance']
        row=cell('engineering',task,j['model'],j['repeat'],'project',j['product'],root,path,j['trial_id'])
        out=root/j['trial_id']
        def load():
            rec=link(row,'receipt',out/'receipt.json',snapshot)
            if not rec:
                return
            require(rec['task']==task and rec['product']==j['product'] and rec['model']==j['model']
                    and rec['image']==plan['image'] and rec['requested_effort']=='high'
                    and rec['prompt_sha256']==plan['prompt_sha256'],'SWE-EVO receipt/configuration mismatch')
            from dask_orphan import exact, read as read_orphan
            if exact(root,j):
                fields,proof=read_orphan(root,plan,j,rec)
                row.update(fields)
                row['artifacts'].update(proof)
                return
            if rec['status'] in ('preparing','running'):
                in_progress(row,(out/'receipt.json').stat().st_mtime,plan['timeout_seconds'],now)
                return
            scored=link(row,'scored',out/'scored.json',snapshot)
            if not scored:
                public_unscored(row,rec,j,plan,root,snapshot)
                return
            grade=scored['grade']
            grade_file=Path(grade['report'])
            official=link(row,'official_grade',grade_file,snapshot)
            require(official and official[task]['resolved'] is grade['resolved']
                    and type(grade['resolved']) is bool and scored['trial_id']==j['trial_id']
                    and scored['resolved'] is grade['resolved'] and scored['status']==rec['status']
                    and snapshot.sha(grade_file)==grade['sha256'] and
                    link(row,'patch',out/'candidate.patch',snapshot,json_file=False)==scored['patch_sha256'],
                    'SWE-EVO independent verdict, patch or trial mismatch')
            receipt_status(row,rec,int(grade['resolved']))
        guard(row,load)
        yield row


def summarize(rows):
    counts=Counter(row['status'] for row in rows)
    amounts=[r['actual_cost_usd'] for r in rows if r.get('actual_cost_usd') is not None]
    return {'planned':len(rows),'terminal':sum(counts[s] for s in CLOSED),'passed':counts['passed'],
            'timeout':counts['timeout'],'stale':counts['stale'],'overdue':counts['overdue'],
            'missing':counts['missing'],'unbound':counts['unbound'],'by_status':dict(sorted(counts.items())),
            'actual_cost_usd':math.fsum(amounts) if len(amounts)==len(rows) else None,
            'known_cost_usd':math.fsum(amounts) if amounts else None,'known_cost_cells':len(amounts)}


def paired(rows):
    groups=defaultdict(dict)
    for row in rows:
        key=tuple(row[k] for k in ('track','task','model','condition','repeat'))
        require(row['product'] not in groups[key],'duplicate cell '+str(key))
        groups[key][row['product']]=row
    comparisons=[]
    for (track,task,model,condition,repeat),members in groups.items():
        require(set(members)==set(PRODUCTS),'incomplete frozen three-product plan')
        statuses={p:members[p]['status'] for p in PRODUCTS}
        complete=all(s in DECIDED for s in statuses.values())
        outcomes={}
        if complete:
            for a,b in combinations(PRODUCTS,2):
                left,right=statuses[a]=='passed',statuses[b]=='passed'
                outcomes[f'{a} / {b}']='win' if left>right else 'loss' if left<right else 'tie'
        comparisons.append(dict(track=track,task=task,model=model,repeat=repeat,condition=condition,
                                statuses=statuses,observed=complete,paired_outcomes=outcomes))
    return comparisons


def build(runs, swe, switch, heldout, dvc, second, *, wiretap_root=None):
    snapshot=Snapshot()
    plans={}
    start=time.time()
    swe_plan = snapshot.read(runs/swe/'protocol.json')
    require(swe_plan and swe_plan['effort']=='high','missing high-effort SWE protocol')
    cleared = {}
    blocks = swe_control_blocks(runs/swe,swe_plan,snapshot,cleared=cleared)
    rows = [*swe_rows(runs/swe,snapshot,plans,wiretap_root=wiretap_root,control_state=(blocks,cleared)),
            *switch_rows(runs/switch,snapshot,plans,start),
            *heldout_rows(runs/heldout,snapshot,plans,start), *public_rows(runs/dvc,snapshot,plans,start),
            *public_rows(runs/second if second else None,snapshot,plans,start,reserved=True)]
    require(len(rows)==900,'formal plan must contain 900 cells')
    for row in rows:
        require(row['model'] in MODELS and row['product'] in PRODUCTS,'unexpected profile')
        if row['track']=='swe':
            require(row['repeat']==1 and row['condition']=='single','unexpected SWE repetition')
        else:
            require(row['repeat'] in (1,2,3),'unexpected Work repetition')
        if row['track']=='switch':
            require(row['condition'] in ('serial','switch'),'unexpected switch condition')
    decisions=paired(rows)
    totals={t:summarize([r for r in rows if r['track']==t]) for t in TRACKS}
    require([totals[t]['planned'] for t in TRACKS]==[360,432,108],'wrong track denominators')
    by_group=[]
    for track,model,prod in product(TRACKS,MODELS,PRODUCTS):
        partial=[r for r in rows if (r['track'],r['model'],r['product'])==(track,model,prod)]
        require(len(partial)=={'swe':60,'switch':72,'engineering':18}[track],'unexpected group count')
        by_group.append(dict(track=track,model=model,product=prod,**summarize(partial)))
    splits = {r['task']:r['suite'] for r in swe_plan['plan']['trials']}
    blocked = [dict(task=task,suite=splits[task],**block) for task,block in blocks.items()]
    return {'schema_version':1,'read_started_utc':datetime.fromtimestamp(start,timezone.utc).isoformat(),
            'read_finished_utc':datetime.now(timezone.utc).isoformat(),'plans':plans,'total':summarize(rows),
            'tracks':totals,'groups':by_group,'comparisons':decisions,'trials':rows,'swe_control_blocks':blocked,
            'swe_control_rechecks':[dict(task=t,suite=splits[t],**v) for t,v in cleared.items()],
            'swe_preparation':preparation_summary(rows)}


def markdown(result, json_path):
    t=result['total']
    completed=[r for r in result['comparisons'] if r['observed']]
    lines=['# Kiana、Codex CLI、Claude Code 正式评测快照','',
           f"采样时间 {result['read_finished_utc']}。正式计划 {t['planned']} 格，已收终态 {t['terminal']} 格，"
           f"其中按时自主通过 {t['passed']} 格。逐题逐次配对中，{len(completed)} / {len(result['comparisons'])} 组三家结果齐备。",
           '',f"校准集不进入分母。第二个公开工程待绑定的格数为 {t['unbound']}。"
           f"具有实付金额证据的格数为 {t['known_cost_cells']} / {t['planned']}。",'',
           '| 任务轨 | 模型 | 产品 | 计划 | 已收终态 | 通过 | 超时 | 证据过期或不符 | 运行逾期 | 未见回执 | 待绑定 |',
           '|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|']
    for g in result['groups']:
        lines.append(f"| {LABELS[g['track']]} | {g['model'].split('/')[-1]} | {g['product']} | {g['planned']} | "
                     f"{g['terminal']} | {g['passed']} | {g['timeout']} | {g['stale']} | {g['overdue']} | "
                     f"{g['missing']} | {g['unbound']} |")
    lines+=['','运行逾期表示最后一次已知启动记录超过该运行的墙钟上限，最终的超时以明确的 actor 回执为准。'
            '未见回执、等待评分、正在运行及未绑定均保留计划席位。已收终态包含可复核的完成与错误状态。','',
            '## 完整三方配对','','同一任务、模型、条件和重复次数下，三家都有可判定的交付结果才进入胜平负。'
            '已确认的产品超时、预算耗尽和产品运行错误计为未交付。基础设施或版本归属不明的项目单独对账。','',
            '| 轨道 | 模型 | 完整组 | 总组 | Kiana 对 Codex | Kiana 对 Claude Code | Codex 对 Claude Code |',
            '|---|---|---:|---:|---|---|---|']
    for track,model in product(TRACKS,MODELS):
        cells=[r for r in result['comparisons'] if r['track']==track and r['model']==model]
        eligible=[r for r in cells if r['observed']]
        values=[]
        for a,b in combinations(PRODUCTS,2):
            c=Counter(r['paired_outcomes'][f'{a} / {b}'] for r in eligible)
            values.append(f"{c['win']} 胜 / {c['tie']} 平 / {c['loss']} 负" if eligible else '待齐')
        lines.append(f"| {LABELS[track]} | {model.split('/')[-1]} | {len(eligible)} | {len(cells)} | "+' | '.join(values)+' |')
    if result.get('swe_control_blocks'):
        lines+=['','## SWE 派发前的对照阻塞','','正式题仍占计划席位。对照阻塞不计产品失败或未派发。校准题单列。','',
                '| 集合 | 任务 | 原始队列状态 | 对照结论 |','|---|---|---|---|']
        for b in result['swe_control_blocks']:
            group='校准' if b['suite'].endswith('calibration') else '正式'
            lines.append(f"| {group} | `{b['task']}` | [`{b['queue_status']}`]({b['source']}) | {b['reason']} |")
    if result.get('swe_control_rechecks'):
        lines += ['', '## 已重新核验的 SWE 对照', '']
        for item in result['swe_control_rechecks']:
            history = [f"[原 {k}]({v['path']})" for old in item['earlier_failures']
                       for k,v in old['controls'].items() if k in old['broken']]
            pair = [f"[v3 {k}]({v['path']})" for k,v in item['controls'].items()]
            lines += [f"任务 `{item['task']}` 已通过新登记的一对独立对照，保留原尝试。 "
                      + ' · '.join(history + pair + [f"[登记]({item['registration']['path']})"]), '']
    lines.extend(preparation_markdown(result.get('swe_preparation',[])))
    lines+=['','## 复核入口','',f'900 条逐格记录和 300 组三方配对保存在[机器可读快照]({json_path})。'
            '每条记录关联输入 manifest 与可取得的原始回执、最终工件或独立验收证据。','']
    for path,sha in result['plans'].items():
        lines.append(f"- [{Path(path).parent.name} / {Path(path).name}]({path}) · SHA-256 `{sha}`")
    return '\n'.join(lines)+'\n'


def write(path, content):
    path.parent.mkdir(parents=True,exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent,mode='w',encoding='utf-8',delete=False) as f:
        f.write(content)
    os.replace(f.name,path)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--runs',type=Path,default=Path('/data/kiana-evals/runs'))
    parser.add_argument('--wiretap-root',type=Path,help='locate candidate requests when reviewing SWE image preparation')
    parser.add_argument('--swe',default='swe-pro-six-high-suite-dec01')
    parser.add_argument('--switch',default='work-switch-formal-high-dec01-a')
    parser.add_argument('--heldout',default='heldout-engineering-high-a')
    parser.add_argument('--dvc',default='evo-dvc-high-formal-dec01-a')
    parser.add_argument('--second-public',help='admitted second formal SWE-EVO run (Dask or registered substitute)')
    parser.add_argument('--json',required=True,type=Path)
    parser.add_argument('--markdown',required=True,type=Path)
    args=parser.parse_args()
    runs=args.runs.resolve()
    paths=(args.json.resolve(),args.markdown.resolve())
    require(len(set(paths))==2,'output files must be distinct')
    for name in (args.swe,args.switch,args.heldout,args.dvc,args.second_public):
        if name:
            require(Path(name).name==name and name not in ('.','..'),'invalid source run directory')
            require(all(not p.is_relative_to((runs/name).resolve()) for p in paths),'output overlaps a source run')
    result=build(runs,args.swe,args.switch,args.heldout,args.dvc,args.second_public,wiretap_root=args.wiretap_root)
    write(paths[0],json.dumps(result,ensure_ascii=False,indent=2)+'\n')
    write(paths[1],markdown(result,paths[0]))
    print(json.dumps(result['total'],ensure_ascii=False))


if __name__=='__main__':
    main()
