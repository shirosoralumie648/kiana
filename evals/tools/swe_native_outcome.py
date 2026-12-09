"""Attribute SWE candidate protocol failures using bounded native and gateway evidence."""
from pathlib import Path
import json
import subprocess
import uuid

from native_work import NativeProtocolError, events

FINAL_STOPS = {'end_turn','completed','tool_use','stop','tool_calls','max_tokens','length'}
UNAVAILABLE = {502,503,504}

def failed_process(product, argv, process):
    diagnostic = {'schema':1,'exit_code':None,'kind':'native_terminal_unconfirmed'}
    if process is None:
        return diagnostic
    diagnostic['exit_code'] = process.returncode
    if process.returncode:
        return {**diagnostic,'kind':'native_nonzero_exit'}
    rows = events(process.stdout)
    if product == 'codex':
        terminal = [r for r in rows if r.get('type') in ('turn.completed','turn.failed')]
        starts = [r for r in rows if r.get('type')=='thread.started']
        if len(terminal)!=1 or terminal[0]['type']!='turn.completed' or len(starts)!=1:
            return diagnostic
        actual = starts[0].get('thread_id')
        expected = None
    else:
        terminal = [r for r in rows if r.get('type')=='result']
        if len(terminal)!=1 or terminal[0].get('subtype')!='success' or terminal[0].get('is_error'):
            return diagnostic
        actual = terminal[0].get('session_id')
        # SWE dispatches a fresh native session for each trial.
        if '--session-id' not in argv:
            return diagnostic
        expected = argv[argv.index('--session-id')+1]
    try:
        uuid.UUID(actual)
    except (TypeError,AttributeError,ValueError):
        return {**diagnostic,'kind':'successful_terminal_invalid_session'}
    if expected is not None and expected!=actual:
        return {**diagnostic,'kind':'successful_terminal_changed_session'}
    return diagnostic


def attempt(client, prompt):
    original = client.invoke
    captured = None
    def invoke(argv, stdin):
        nonlocal captured
        process = original(argv, stdin)
        captured = (argv,process)
        return process
    client.invoke = invoke
    try:
        return 'completed',client.turn(prompt),None
    except NativeProtocolError:
        native = failed_process(client.product,*(captured or ([],None)))
        return 'unclassified_error',None,native
    except subprocess.TimeoutExpired:
        return 'agent_timeout',None,None
    finally:
        client.invoke = original


def transport_evidence(directory, tag, model, requests):
    """Keep only counts. No prompt, headers, stderr, or session IDs survive."""
    directory = Path(directory)
    expected = [f'turn-{i:04d}' for i in range(1,len(requests)+1)]
    present = {p.name.split('.')[0] for p in directory.glob('turn-*')
               if p.name.endswith(('.meta.json','.req.json','.req.raw','.resp.summary.json'))}
    valid = bool(requests) and set(expected)==present
    ok = 0
    unavailable = 0
    for name,req in zip(expected,requests):
        if req.get('turn')!=name or req.get('model')!=model or req.get('effort')!='high':
            valid = False
            continue
        path=directory/(name+'.meta.json')
        try:
            meta=json.loads(path.read_bytes())
        except (OSError, ValueError):
            valid = False
            continue
        if meta.get('turn')!=int(name[5:]) or meta.get('trial_id')!=tag or req.get('http_status')!=meta.get('status_code'):
            valid=False
            continue
        http=meta.get('status_code')
        out=meta.get('response_summary') or {}
        if http in UNAVAILABLE:
            unavailable+=1
        if (type(http) is int and 200<=http<300 and not meta.get('error') and not out.get('error')
                and req.get('returned_model')==out.get('model')==model and out.get('usage_status')=='complete'
                and out.get('stop_reason') in FINAL_STOPS):
            ok+=1
    return dict(schema=1,valid_identity_and_profile=valid,requests=len(requests),
                successful_responses=ok,upstream_unavailable_responses=unavailable)


def attribute(native, transport):
    if (not isinstance(native,dict) or native.get('schema')!=1 or not isinstance(transport,dict)
            or transport.get('schema')!=1 or transport.get('valid_identity_and_profile') is not True):
        return 'unclassified_error'
    count = transport.get('requests')
    if type(count) is not int or count<=0:
        return 'unclassified_error'
    if (transport.get('successful_responses')==count and transport.get('upstream_unavailable_responses')==0
            and type(native.get('exit_code')) is int and native['exit_code']==0 and native.get('kind') in
            ('successful_terminal_invalid_session','successful_terminal_changed_session')):
        return 'product_error'
    if (transport.get('upstream_unavailable_responses')==count and transport.get('successful_responses')==0
            and native.get('kind') in ('native_terminal_unconfirmed','native_nonzero_exit')):
        return 'infra_error'
    return 'unclassified_error'


def saved_wire_confirms(status, model, transport, requests, summary):
    if status=='unclassified_error':
        return True
    turns = summary.get('turns',[]) if isinstance(summary,dict) else []
    if not isinstance(requests,list) or not requests or len(requests)!=len(turns) or len(requests)!=transport['requests']:
        return False
    for i,(req,turn) in enumerate(zip(requests,turns),1):
        http=req.get('http_status')
        if (req.get('turn')!=f'turn-{i:04d}' or turn.get('turn')!=i or turn.get('status_code')!=http
                or req.get('model')!=model or req.get('effort')!='high'):
            return False
        if status=='infra_error' and http not in UNAVAILABLE:
            return False
        if status=='product_error' and not (type(http) is int and 200<=http<300 and req.get('returned_model')==model
                and turn.get('usage_status')=='complete' and turn.get('stop_reason') in FINAL_STOPS):
            return False
    return True
