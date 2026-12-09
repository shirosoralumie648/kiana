"""Archive host Docker start/oom/die events linked to frozen formal SWE-Pro candidate seats."""
import argparse
import fcntl
import json
import os
from pathlib import Path
import re
import subprocess
import sys

from eval_manifest import index_plan, trial_id
from swe_grader_clock import ID, REGISTRY, RUN, SELECTION, digest, json_snapshot, publish, read


ARCHIVE = 'swe-original-candidate-events-v1'
SELECTION_SHA = 'aff353ada998bc16e531a06db798c7db4acecb9642704120fee420b3635b24bb'
SUITE_SHA = '70b71e8abaa02ac714ae22e15017639f11df1b8d28e971a3ca229f5cf5532fa7'
NATIVE_NAME = re.compile(r'kiana-native-[a-f0-9]{32}')
IMAGE = re.compile(r'sha256:[a-f0-9]{64}')
PROGRAM = {'kiana': 'kiana', 'codex': 'codex', 'claude-code': 'claude'}
MODELS = ('workbuddy/deepseek-v4.1-flash', 'workbuddy/glm-5.3-flash')
EVENT = '{{.Action}} {{.TimeNano}} {{.Actor.ID}} {{index .Actor.Attributes "name"}} {{index .Actor.Attributes "image"}} {{index .Actor.Attributes "exitCode"}}'

# Evaluate fixed comparisons inside Docker. Never print a raw argument, environment or prompt.
def model_template():
    checks = [('kiana',17,4,'--model',6,'--thinking','high'),
              ('codex',9,4,'-m',6,'-c','model_reasoning_effort="high"'),
              ('claude',12,3,'--model',5,'--effort','high')]
    pieces = []
    for program, length, i, flag, j, effort_flag, effort in checks:
        for model in MODELS:
            predicates = [f'(eq .Path "{program}")', f'(eq (len .Args) {length})']
            for position, value in [(i, flag), (i+1, model), (j, effort_flag), (j+1, effort)]:
                predicates.append(f'(eq (index .Args {position}) {json.dumps(value)})')
            pieces.append(('{{if and ' if not pieces else '{{else if and ')+' '.join(predicates)+'}}'+json.dumps(model))
    return ''.join(pieces)+'{{else}}null{{end}}'


FIELDS = {'id':'Id','name':'Name','image':'Image','requested_image':'Config.Image','program':'Path',
          'mounts':'Mounts','network':'HostConfig.NetworkMode','memory':'HostConfig.Memory',
          'nano_cpus':'HostConfig.NanoCpus','pids_limit':'HostConfig.PidsLimit','working_dir':'Config.WorkingDir',
          'auto_remove':'HostConfig.AutoRemove','read_only':'HostConfig.ReadonlyRootfs','user':'Config.User',
          'host_init_pid':'State.Pid'}
INSPECT = '\n'.join('{{json .'+field+'}}' for field in FIELDS.values())+'\n'+model_template()


def catalog(data):
    root = data/'runs'/RUN
    protocol, sha, _ = json_snapshot(root/'protocol.json')
    selection, selection_sha, _ = json_snapshot(SELECTION)
    if (sha, selection_sha) != (SUITE_SHA, SELECTION_SHA):
        raise ValueError('frozen suite or selection checksum mismatch')
    seats = index_plan(protocol['plan']).values()
    result = {}
    for task in selection['tasks']:
        if task['split'] != 'formal':
            continue
        key = task['id']
        suffix = digest(key.encode())[:16]
        matrix = root/'tasks'/suffix/(RUN+'-'+suffix)
        rows = {trial_id(matrix.name,r):r for r in seats if r['task']==key and r['suite']=='swe-pro-v2-formal'}
        if len(rows)!=6 or key in protocol['external_matrices']:
            raise ValueError('unexpected original matrix')
        result[matrix] = dict(task=key, tree=task['task_tree'], official=REGISTRY+'@'+protocol['images'][key],
                              seats=rows, network=protocol['network'])
    if len(result)!=60:
        raise ValueError('incomplete frozen formal task set')
    return result


def bind(catalogue, info, cid, name, image):
    if (info['id']!=cid or info['name']!='/'+name or info['image']!=image or info['requested_image']!=image
            or info['model'] not in MODELS or info['host_init_pid']<=0 or info['working_dir']!='/workspace'
            or (info['memory'],info['nano_cpus'],info['pids_limit'])!=(2**31,2_000_000_000,256)
            or info['read_only'] is not True or info['auto_remove'] is not True
            or info['user']!=f'{os.getuid()}:{os.getgid()}'):
        return None
    mounts = info['mounts']
    paths = {m['Destination']:Path(m['Source']) for m in mounts if m['Type']=='bind' and m['RW'] is True}
    if len(mounts)!=2 or set(paths)!={'/workspace','/eval-home'}:
        return None
    work = paths['/workspace']
    seat = work.parent.parent
    matrix = seat.parent
    definition = catalogue.get(matrix)
    if not definition or work!=seat/'actor/workspace' or paths['/eval-home']!=seat/'actor/home':
        return None
    if any(p!=p.resolve() or not p.is_dir() for p in paths.values()):
        return None
    original = definition['seats'].get(seat.name)
    if not original or info['program']!=PROGRAM[original['product']] or info['model']!=original['condition']:
        return None
    protocol_path = matrix/'protocol.json'
    protocol, sha, _ = json_snapshot(protocol_path)
    plan = protocol['plan']
    local = index_plan(plan)
    if (plan['run_id']!=matrix.name or set(local)!=set(definition['seats'])
            or protocol['actors_image']!=image or protocol['official_image']!=definition['official']
            or protocol['effort']!='high' or protocol['task_tree']!=definition['tree']
            or protocol['network']!=info['network'] or info['network']!=definition['network']):
        return None
    return dict(task=original['task'],product=original['product'],model=info['model'],cli_effort='high',
                trial_id=seat.name,suite_trial_id=original['trial_id'],matrix=str(matrix),protocol_sha256=sha,
                suite_protocol_sha256=SUITE_SHA,selection_sha256=SELECTION_SHA,workspace=str(work),
                home=str(paths['/eval-home']),program=info['program'],network=info['network'],memory_bytes=info['memory'],
                nano_cpus=info['nano_cpus'],pids_limit=info['pids_limit'],host_init_pid=info['host_init_pid'])


def inspect_container(cid):
    result = subprocess.run(['docker','container','inspect','--format',INSPECT,cid],
                            capture_output=True,text=True,timeout=10)
    if result.returncode:
        return None
    values = [json.loads(line) for line in result.stdout.splitlines()]
    return dict(zip([*FIELDS,'model'], values, strict=True))


def recover_start(archive, catalogue, cid, index):
    # The seat start is the authoritative write. An observer exit or I/O error can interrupt
    # creation of its reverse index after the original --rm container has disappeared.
    for path in (archive/'trials').glob('*/start.json'):
        row = read(path)
        if row['container_id']!=cid:
            continue
        trial = row['trial_id']
        definition = catalogue.get(Path(row['matrix']))
        seat = definition['seats'].get(trial) if definition else None
        if (row['schema']!=1 or trial!=path.parent.name or not seat or row['task']!=seat['task']
                or row['suite_trial_id']!=seat['trial_id'] or row['suite_protocol_sha256']!=SUITE_SHA):
            raise ValueError('recorded candidate start differs from frozen seat')
        publish(index,row)


def handle(line, archive, catalogue, inspect=inspect_container):
    fields = line.split()
    if len(fields) not in (5,6):
        return
    action, ns, cid, name, image = fields[:5]
    if (action not in ('start','oom','die') or len(fields)!=(6 if action=='die' else 5)
            or not ID.fullmatch(cid) or not NATIVE_NAME.fullmatch(name) or not IMAGE.fullmatch(image)
            or not re.fullmatch(r'[1-9][0-9]{0,18}',ns)):
        return
    ns = int(ns)
    start = archive/'starts'/(cid+'.json')
    common = dict(schema=1,container_id=cid,container_name=name,image=image)
    if not start.exists():
        recover_start(archive,catalogue,cid,start)
    if action=='start':
        if start.exists():
            saved = read(start)
            if saved['start_ns']!=ns or any(saved[k]!=v for k,v in common.items()):
                raise ValueError('conflicting container start')
            return
        info = inspect(cid)
        seat = bind(catalogue,info,cid,name,image) if info is not None else None
        if seat:
            record = dict(**common,**seat,start_ns=ns)
            # One native turn per frozen seat. A different container cannot replace a captured one.
            publish(archive/'trials'/seat['trial_id']/'start.json',record)
            publish(start,record)
        return
    if not start.exists():
        return
    saved, sha, _ = json_snapshot(start)
    if any(saved[k]!=v for k,v in common.items()) or ns<=saved['start_ns']:
        raise ValueError('event does not match captured start')
    trial = archive/'trials'/saved['trial_id']
    record = dict(**common,trial_id=saved['trial_id'],start_sha256=sha,event_ns=ns,action=action)
    die = trial/'die.json'
    if action=='oom':
        if die.exists() and ns>read(die)['event_ns']:
            raise ValueError('OOM timestamp after container exit')
        publish(trial/'oom'/(str(ns)+'.json'),record)
    elif re.fullmatch(r'[0-9]{1,3}',fields[5]) and int(fields[5])<=255:
        if any(int(p.stem)>ns for p in (trial/'oom').glob('*.json')):
            raise ValueError('container exit precedes an observed OOM')
        publish(die,dict(**record,exit_code=int(fields[5])))


def serve(data):
    catalogue = catalog(data)
    archive = data/'reports'/ARCHIVE
    archive.mkdir(mode=0o700, parents=True, exist_ok=True)
    cmd = ['docker','events','--since','2h','--filter','type=container','--filter','event=start',
           '--filter','event=oom','--filter','event=die','--format',EVENT]
    with (archive/'observer.lock').open('a') as lock:
        fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        with subprocess.Popen(cmd, stdout=subprocess.PIPE,text=True) as proc:
            try:
                for line in proc.stdout:
                    try:
                        handle(line,archive,catalogue)
                    except (KeyError,ValueError,TypeError,OSError,subprocess.TimeoutExpired) as error:
                        print('Unbound candidate event:',type(error).__name__,file=sys.stderr,flush=True)
            finally:
                proc.terminate()
    raise RuntimeError('Docker event stream ended')


if __name__=='__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--data',type=Path,default=Path('/data/kiana-evals'))
    os.umask(0o077)
    serve(parser.parse_args().data.resolve())
