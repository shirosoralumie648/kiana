"""Bind usage of an interrupted original SWE actor to its frozen trial without changing outcomes."""
import hashlib
import json
from pathlib import Path
import re
from urllib.parse import urlsplit

from eval_manifest import index_plan, trial_id
from wiretap_cost import TURN


EPOCH='swe-initial-actor-wire-1'
REGISTRY='ghcr.io/scaleapi/swe-bench_pro-v2'
PRODUCTS={'kiana','codex','claude-code'}
UUID=re.compile(r'^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$')


def check(value,why):
    if not value:
        raise ValueError(why)


def source(path,expected=None):
    check(path.resolve()==path and path.is_file(),'missing or redirected original '+path.name)
    raw=path.read_bytes()
    ref={'path':str(path),'sha256':hashlib.sha256(raw).hexdigest()}
    check(expected is None or ref==expected,'frozen source reference mismatch for '+path.name)
    return raw,ref


def codex_config(raw,url):
    section=''
    providers=[]
    routes=[]
    modes=[]
    for line in raw.decode().splitlines():
        line=line.strip()
        if line.startswith('['):
            section=line
        elif '=' in line:
            key,_,v=line.partition('=')
            if section=='' and key.strip()=='model_provider':
                providers.append(json.loads(v.strip()))
            if section=='[model_providers.eval]' and key.strip() in {'wire_api','base_url'}:
                (modes if key.strip()=='wire_api' else routes).append(json.loads(v.strip()))
    check((providers,routes,modes)==(['eval'],[url+'/v1'],['responses']),'actor Codex provider route mismatch')


def session_file(home,sid):
    check(isinstance(sid,str) and UUID.fullmatch(sid),'Claude wire request omitted a usable native session')
    transcript=home/'.claude/projects/-workspace'/(sid+'.jsonl')
    check(transcript.resolve()==transcript and transcript.is_file(),'no actor-owned native session matching Claude request')
    acc=hashlib.sha256()
    size=0
    with transcript.open('rb') as lines:
        for line in lines:
            size+=len(line)
            acc.update(line)
            event=json.loads(line)
            if event.get('sessionId')==sid and event.get('cwd')=='/workspace' and event.get('type') in {'user','assistant'}:
                return {'path':str(transcript),'prefix_bytes':size,'prefix_sha256':acc.hexdigest()}
    raise ValueError('matching native session lacks an actual workspace message')


def recheck_actor_sources(proof):
    """Revalidate frozen ownership, allowing a transcript to grow after its proved prefix."""
    for ref in proof['sources']:
        source(Path(ref['path']),ref)
    for ref in proof['native_session_prefixes']:
        path=Path(ref['path'])
        check(path.resolve()==path and path.is_file(),'original native session missing or redirected')
        with path.open('rb') as stream:
            prefix=stream.read(ref['prefix_bytes'])
        check(len(prefix)==ref['prefix_bytes'] and hashlib.sha256(prefix).hexdigest()==ref['prefix_sha256'],
              'original native session prefix changed')


def original(row,wire,master_sha,fingerprint,receipt=None,*,view_factory=None):
    """Read exact original paths. Return evidence or fail closed without resuming an actor."""
    run=Path(row['run'])
    check(run.parent==wire.parent.parent/'runs' and wire.parent.name=='wiretap' and
          wire.name=='isolated-actors-dec01' and run.resolve()==run and wire.resolve()==wire,'foreign SWE or recording root')
    master_file=run/'protocol.json'
    check(master_sha and row['manifest']==str(master_file) and row['track']=='swe','missing frozen SWE plan')
    raw,master_ref=source(master_file,{'path':str(master_file),'sha256':master_sha})
    master=json.loads(raw)
    check(master['plan']['run_id']==run.name,'wrong original suite plan')
    trial=index_plan(master['plan'])[row['trial_id']]
    task,prod,model=row['task'],row['product'],row['model']
    check(trial['suite'] in {'swe-pro-v2-calibration','swe-pro-v2-formal'} and prod in PRODUCTS
          and (task,prod,model,row['repeat'])==(trial['task'],trial['product'],trial['condition'],trial['repeat']),
          'wrong frozen SWE trial dimensions')
    short=hashlib.sha256(task.encode()).hexdigest()[:16]
    matrix=Path(master['external_matrices'].get(task,run/'tasks'/short/(run.name+'-'+short)))
    check(matrix.resolve()==matrix and matrix.parent in (run.parent,run/'tasks'/short),'foreign native matrix')
    local_file=matrix/'protocol.json'
    local_ref=row['artifacts'].get('local_protocol')
    raw,lref=source(local_file,local_ref)
    local=json.loads(raw)
    check(local['effort']==master['effort']=='high' and local['official_image']==REGISTRY+'@'+master['images'][task]
          and local['gateway']==master['gateway'] and local['network']==master['network'],'wrong native SWE image, effort or gateway')
    native=trial_id(matrix.name,trial)
    child=index_plan(local['plan'])
    group=[r for r in master['plan']['trials'] if r['task']==task]
    check(local['plan']['run_id']==matrix.name and len(group)==len(child)==6 and
          set(child)=={trial_id(matrix.name,r) for r in group} and
          child[native]=={**trial,'trial_id':native} and row.get('local_trial_id',native)==native,
          'ambiguous or wrong local trial identity')
    tag=prod+'__'+native
    folder=matrix/native
    home=folder/'actor/home'
    capture=wire/tag
    check(home.is_dir() and home.resolve()==home,'original isolated actor home missing or redirected')
    check(capture.is_dir() and capture.resolve()==capture,'original tagged capture missing or redirected')
    refs=[master_ref,lref]
    if receipt is not None:
        raw,rref=source(folder/'receipt.json',row['artifacts']['receipt'])
        check(receipt==json.loads(raw) and receipt.get('trial_id')==native and receipt.get('attempt')==1
              and receipt.get('status')=='unclassified_error' and receipt.get('reason')=='interrupted_before_submission'
              and receipt.get('evidence')==str(folder) and receipt.get('reward') is None and
              'wiretap_tag' not in receipt,'receipt lacks an auditable original-interruption identity')
        refs.append(rref)
    else:
        check(not row['artifacts'].get('receipt') and row['status'] in {'missing','started_unconfirmed','running','overdue'},
              'no original live trial to link')
    url=local['gateway'].rstrip('/')+'/trial/'+tag
    if prod in {'kiana','codex'}:
        cfg=home/('.kiana/agent/models.json' if prod=='kiana' else '.codex/config.toml')
        raw,ref=source(cfg)
        if prod=='kiana':
            provider=json.loads(raw)['providers']['eval']
            check(provider['baseUrl']==url and provider['api']=='anthropic-messages'
                  and [m['id'] for m in provider['models']]==[model],'actor Kiana provider route or model mismatch')
        else:
            codex_config(raw,url)
        refs.append(ref)

    snapshot=view_factory(capture) if view_factory else None
    stamp=snapshot.fingerprint(EPOCH) if snapshot else fingerprint(capture,EPOCH)
    turns={}
    for f in (snapshot or capture).iterdir():
        m=TURN.fullmatch(f.name)
        if not m:
            continue
        check(f.is_file() and f.resolve()==f,'redirected original captured request')
        number=int(m[1][5:])
        check(number>0 and turns.setdefault(number,m[1])==m[1],'ambiguous original wire request number')
    check(turns,'no recorded requests')
    sessions={}
    evidence=[]
    missing_meta=[]
    missing_req=[]
    attributed=[]
    for number,turn in sorted(turns.items()):
        if snapshot and turn+'.req.json' not in snapshot.files:
            missing_req.append(turn)
            continue
        raw,ref=source(capture/(turn+'.req.json'))
        request=json.loads(raw)
        check(isinstance(request,dict) and request.get('model')==model,'captured request model differs from frozen trial')
        evidence.append((Path(ref['path']).name,ref['sha256']))
        if prod=='claude-code':
            metadata=request.get('metadata')
            field=metadata.get('user_id') if isinstance(metadata,dict) else None
            check(isinstance(field,str),'missing Claude native session in request')
            parsed=json.loads(field)
            check(isinstance(parsed,dict) and isinstance(parsed.get('session_id'),str),'invalid Claude native session structure')
            sid=parsed['session_id']
            if sid not in sessions:
                sessions[sid]=session_file(home,sid)
        meta=capture/(turn+'.meta.json')
        if (snapshot and meta.name not in snapshot.files) or (not snapshot and not meta.exists()):
            missing_meta.append(turn)
            continue
        raw,ref=source(meta)
        record=json.loads(raw)
        check(isinstance(record,dict),'invalid original recorder metadata')
        route=urlsplit(record.get('path') or '')
        allowed={'/v1/responses'} if prod=='codex' else {'/v1/messages','/v1/messages/count_tokens'}
        check(record['trial_id']==tag and type(record['turn']) is int and record['turn']==number and
              record.get('method')=='POST' and not (route.netloc or route.scheme or route.fragment)
              and route.path in allowed,'original recorder trial, turn or endpoint mismatch')
        summary=record.get('response_summary') or {}
        check(isinstance(summary,dict) and summary.get('model') in (None,'',model),
              'upstream response reported a model different from the registered request')
        evidence.append((meta.name,ref['sha256']))
        standalone=turn+'.resp.summary.json'
        if snapshot and not summary and standalone in snapshot.files:
            raw,ref=source(capture/standalone)
            fallback=json.loads(raw)
            check(isinstance(fallback,dict) and fallback.get('model') in (None,'',model),
                  'standalone upstream summary model differs from frozen trial')
            evidence.append((standalone,ref['sha256']))
        attributed.append(turn)
    check(attributed,'no independent original recorder tag')
    if snapshot:
        current=view_factory(capture)
        check(current.identity==snapshot.identity and all(current.files.get(n)==s for n,s in snapshot.files.items()),
              'original capture files changed during attribution')
    else:
        check(stamp==fingerprint(capture,EPOCH),'capture changed during attribution; awaiting stable read')
    proof={'kind':'interrupted_before_submission' if receipt else 'original_actor_without_submission',
            'candidate_attempts_added_by_reconciliation':0,'original_attempt':1,'score_inferred':False,
            'trace':str(capture),'trace_fingerprint':stamp,'sources':refs,'native_session_prefixes':list(sessions.values()),
            'actor_route_evidence':'native session in original requests and actor transcript' if prod=='claude-code'
                                   else 'actor-owned provider configuration with original tagged URL',
            'turns_checked':len(turns)-len(missing_req),'turns_without_final_recorder_meta':missing_meta,
            'request_and_meta_sha256':hashlib.sha256(json.dumps(evidence,separators=(',',':')).encode()).hexdigest()}
    if snapshot:
        proof['verified_snapshot']={'directory_identity':list(snapshot.identity),'files':sorted(snapshot.files),
                                    'endpoint_verified_turns':attributed,'turns_without_request_json':missing_req}
    return proof
