"""Supervise the local, read-only evaluation reports. Each report runs in a fresh interpreter."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from datetime import datetime, timezone
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time


ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / 'evals/tools'
LOGS = ROOT / 'target/kiana-eval-reports'
TABLES = ROOT / 'reports/evaluations'
DATA = Path('/data/kiana-evals')
REPORTS = DATA / 'reports'
STATE = REPORTS / 'observers'
FORMAL = REPORTS / 'formal-900-live.json'
CAL = REPORTS / 'calibration-96-live.json'
HEALTH = REPORTS / 'formal-health-dec01.jsonl'
NATIVE_PROOF = LOGS / 'evidence/three-way-native-binaries.json'
TAG = 'kiana-eval-native:20261201'
DASK = 'evo-dask-high-formal-dec01-a'


@dataclass(frozen=True)
class Job:
    role: str
    argv: tuple
    outputs: tuple


def job(role, script, args, *outputs):
    return Job(role, tuple(map(str, (sys.executable, '-u', '-B', script, *args))), outputs)


def catalog():
    def tool(role, src, args, *outputs):
        return job(role, TOOLS / (src + '.py'), args, *outputs)
    def report(role, src, stem, md, extra=()):
        a, b = REPORTS / (stem + '.json'), LOGS / (md + '.md')
        return tool(role, src, (*extra, '--json', a, '--markdown', b), a, b)
    def profile(prefix, path, md, extra=()):
        return report('inference-' + prefix, 'review_inference', prefix + '-inference-review', md,
                      ('--report', path, '--cache', REPORTS / (prefix + '-inference-cache.json'), *extra))
    artifacts = TABLES / 'formal-engineering-deliverables-2026-12-01'
    return {j.role:j for j in (
        report('formal','formal_report','formal-900-live','three-way-formal-live',
               ('--second-public', DASK, '--wiretap-root', DATA/'wiretap/isolated-actors-dec01')),
        tool('health','report_watch',('observe', 'health'), HEALTH),
        tool('usage','refresh_formal_analysis',('--once',), REPORTS/'formal-900-usage.refresh.json',
             REPORTS/'formal-900-usage.json',LOGS/'three-way-formal-usage.md',
             TABLES/'formal-900-paired-2026-12-01.json', TABLES/'formal-900-paired-2026-12-01.md'),
        tool('summary','three_way_summary',('--wait-seconds','3'),LOGS/'three-way-summary.md'),
        report('calibration','calibration_report','calibration-96-live','three-way-calibration-live'),
        report('stages','switch_formal_stages','work-switch-formal-stages','three-way-work-stages'),
        profile('formal',FORMAL,'three-way-inference-review'),
        profile('calibration',CAL,'three-way-calibration-inference-review'),
        profile('effort',CAL,'three-way-effort-inference-review',('--calibration-effort-appendix',)),
        tool('swe','swe_results',(),REPORTS/'formal-swe-360-artifacts.json',LOGS/'three-way-swe-results.md'),
        tool('engineering','engineering_results',('--json',artifacts.with_suffix('.json'),'--markdown',artifacts.with_suffix('.md')),
             artifacts.with_suffix('.json'),artifacts.with_suffix('.md')),
        tool('delegation','engineering_delegation',(),REPORTS/'engineering-delegation-108.json',
             LOGS/'three-way-engineering-delegation.md'),
        tool('audit','report_watch',('observe','audit'),REPORTS/'heldout-current-audit.json'),
        tool('drift','report_watch',('observe','drift'),REPORTS/'native-cli-image-observation.json'),
        tool('pydantic','pydantic_effort',(),LOGS/'three-way-pydantic-effort.md'),
        tool('campaign','campaign_usage',(),REPORTS/'campaign-usage.json',LOGS/'three-way-campaign-usage.md'))}


# One task per lane at a time. The summary consumes the exact usage publication from its own lane.
LANES = ((60,('formal','health','usage','summary')), (60,('calibration',)),
         (300,('engineering','swe','delegation')), (300,('inference-formal','inference-calibration','inference-effort')),
         (900,('stages','audit','pydantic','drift')), (300,('campaign',)))


def utc():
    return datetime.now(timezone.utc).isoformat()


def load(path):
    return json.loads(path.read_bytes())


def save(path, doc):
    path.parent.mkdir(parents=True,exist_ok=True)
    with tempfile.NamedTemporaryFile('w',encoding='utf-8',dir=path.parent,delete=False) as stream:
        tmp = Path(stream.name)
        try:
            json.dump(doc,stream,ensure_ascii=False,allow_nan=False,indent=2)
            stream.write('\n')
            stream.flush()
            os.fsync(stream.fileno())
            os.replace(tmp,path)
        finally:
            tmp.unlink(missing_ok=True)


def details(paths):
    records = []
    for path in paths:
        try:
            st = path.stat()
            records.append({'path':str(path),'bytes':st.st_size,'mtime':st.st_mtime})
        except FileNotFoundError:
            records.append({'path':str(path),'missing':True})
    return records


def process_id(pid, proc=Path('/proc')):
    """Linux boot + process start ticks distinguish pid reuse; zombies cannot own reports."""
    try:
        fields = (proc / str(pid) / 'stat').read_text().rsplit(')',1)[1].split()
        if fields[0] == 'Z':
            return None
        return f"{(proc/'sys/kernel/random/boot_id').read_text().strip()}:{pid}:{fields[19]}"
    except (FileNotFoundError,ProcessLookupError,PermissionError,IndexError,ValueError):
        return None


def direct_writers(jobs, proc=Path('/proc')):
    """Return named reporter processes writing canonical outputs; stdin sleepers require explicit identity."""
    result = {name:[] for name in jobs}
    for d in proc.iterdir():
        if not d.name.isdigit():
            continue
        try:
            args = (d/'cmdline').read_bytes().decode(errors='replace').rstrip('\0').split('\0')
            if not args or not Path(args[0]).name.startswith('python'):
                continue
            i = 1
            while i < len(args) and args[i] in {'-u','-B','-I','-E','-s','-S','-O'}:
                i += 1
            if i == len(args) or not args[i].endswith('.py'):
                continue
            cwd = (d/'cwd').resolve(strict=True)
            script = (cwd/args[i]).resolve()
            tail = args[i+1:]
            for name,j in jobs.items():
                if script != Path(j.argv[3]):
                    continue
                if script == Path(__file__).resolve() and tail[:2] != ['observe',name]:
                    continue
                # Read-only diagnostics often call the same reporter with a /tmp output.
                flags = {'--json','--md','--markdown','--usage-json','--usage-markdown','--state','--paired-json',
                         '--paired-markdown'}
                overrides = [(v.split('=',1)[0],v.split('=',1)[1] if '=' in v else tail[n+1])
                             for n,v in enumerate(tail) if v.split('=',1)[0] in flags and ('=' in v or n+1<len(tail))]
                if overrides and not any((cwd / v).resolve() in j.outputs for _,v in overrides):
                    continue
                if not overrides and script.name in {'review_inference.py','formal_report.py','calibration_report.py',
                                                      'switch_formal_stages.py','engineering_results.py'}:
                    continue
                owner=process_id(d.name,proc)
                if owner:
                    result[name].append(owner)
        except (FileNotFoundError,ProcessLookupError,PermissionError,OSError):
            continue
    return result


def owner_alive(key, proc=Path('/proc')):
    fields = key.split(':')
    return len(fields)==3 and fields[1].isdigit() and process_id(fields[1],proc)==key


def external_map(entries,jobs,previous=None):
    external = {}
    for entry in entries:
        name,sep,owner = entry.partition('=')
        registered=(previous or {}).get(name)==owner
        if not sep or name not in jobs or name in external or not (registered or owner_alive(owner)):
            raise ValueError('invalid or expired --external ROLE=BOOT:PID:START: '+name)
        external[name]=owner
    return external


def health():
    snapshot = load(FORMAL)
    total = snapshot['total']
    if total['planned']!=900:
        raise ValueError('expected 900 registered identities')
    row = {k:total[k] for k in ('planned','terminal','passed','timeout','stale','overdue','missing','unbound')}
    row.update(observed_at=utc(),root_free_bytes=shutil.disk_usage('/').free,data_free_bytes=shutil.disk_usage(DATA).free,
               load_1m=os.getloadavg()[0],report_exit=0,source_read_finished_utc=snapshot['read_finished_utc'])
    with HEALTH.open('a') as log:
        fcntl.flock(log,fcntl.LOCK_EX)
        log.write(json.dumps(row,separators=(',',':'))+'\n')


def cli_image():
    proof_raw = NATIVE_PROOF.read_bytes()
    proof = json.loads(proof_raw)
    plans = [DATA/'runs/work-switch-formal-high-dec01-a/plan.json', DATA/'runs/heldout-engineering-high-a/plan.json']
    seen = []
    for path in plans:
        raw = path.read_bytes()
        seen.append({'path':str(path),'sha256':hashlib.sha256(raw).hexdigest(),'native_image':json.loads(raw)['image']})
    if seen[0]['sha256']!=proof['formal_switch_manifest_sha256']:
        raise ValueError('switch plan differs from frozen binary attestation')
    # Local metadata lookup only. Docker inspect neither pulls nor starts an image.
    try:
        inspect = subprocess.run(['docker','image','inspect','--format','{{.Id}}',TAG],capture_output=True,text=True,timeout=20)
        actual = inspect.stdout.strip() if inspect.returncode==0 else None
    except (OSError,subprocess.TimeoutExpired):
        actual = None
    image = proof['native_image']
    return {'tag':TAG,'observed_image':actual,'expected_image':image,
            'expected_binaries':proof['binary_sha256'],'binary_attestation':str(NATIVE_PROOF),
            'attestation_sha256':hashlib.sha256(proof_raw).hexdigest(),'frozen_plans':seen,
            'all_plans_match':all(r['native_image']==image for r in seen),
            'current_image_matches':actual==image if actual is not None else None,
            'binary_hashes_reexecuted':False}


def drift():
    snap={'observed_at':utc()}
    try:
        snap.update(cli_image())
    except Exception as error:
        snap.update(cli_check_error=type(error).__name__,current_image_matches=None,all_plans_match=None)
    try:
        from sample_gateway_metadata import sample
        sample(DATA)
        snap['gateway_sampler_completed']=True
    except Exception as error:
        # Never log network exception text, request headers, or the gateway URL.
        snap.update(gateway_sampler_completed=False,gateway_sample_error=type(error).__name__)
    archived=gateway_observation()
    snap['latest_archived_gateway_observation']=archived
    save(REPORTS/'native-cli-image-observation.json',snap)
    with (REPORTS/'native-cli-image-observations.jsonl').open('a') as history:
        fcntl.flock(history,fcntl.LOCK_EX)
        history.write(json.dumps(snap,separators=(',',':'))+'\n')
    ok=(snap['all_plans_match'] and snap['current_image_matches'] is True and snap['gateway_sampler_completed']
        and archived.get('matches_baseline') is True and archived.get('within_35_minutes') is True)
    return 0 if ok else 1


def gateway_observation():
    archive=REPORTS/'gateway-metadata-observations.jsonl'
    baseline=DATA/'runs/model-effort-probe-dec01-a/gateway-models.json'
    result={'path':str(archive),'source':'archived upstream GET /v1/models'}
    try:
        latest=json.loads(archive.read_bytes().splitlines()[-1])
        norm=lambda obj: hashlib.sha256(json.dumps(obj,sort_keys=True,separators=(',',':')).encode()).hexdigest()
        frozen={m['id']:m for m in load(baseline)['models']}
        measured=norm(latest['models'])
        ref=norm(frozen)
        valid=(latest['baseline']==str(baseline) and latest['sha256']==measured and latest['reference_sha256']==ref
               and latest['match'] is (measured==ref))
        age=(datetime.now(timezone.utc)-datetime.fromisoformat(latest['at_utc'])).total_seconds()
        result.update(at_utc=latest['at_utc'],age_seconds=age,checksums_valid=valid,
                      matches_baseline=(measured==ref) if valid else None,
                      within_35_minutes=0<=age<=2100)
    except (OSError,ValueError,IndexError,TypeError,KeyError) as error:
        result.update(checksums_valid=None,error=type(error).__name__)
    return result


def observe(role):
    if role=='health':
        health()
        return 0
    if role=='drift':
        return drift()
    sys.path.insert(0,str(ROOT/'evals/suites/engineering/heldout'))
    from audit_run import audit
    out=audit(DATA/'runs/heldout-engineering-high-a',DATA/'runs/heldout-controls-dec01')
    save(REPORTS/'heldout-current-audit.json',out)
    return 0 if out['identity_checks_passed'] else 1


def execute(j,state,external):
    marker=state/(j.role+'.json')
    old=load(marker) if marker.exists() else {}
    item={k:old[k] for k in ('last_success_utc','last_success_unix') if k in old}
    item.update(role=j.role,checked_utc=utc(),outputs=details(j.outputs))
    owners=list(direct_writers({j.role:j})[j.role])
    if j.role in external and owner_alive(external[j.role]):
        owners.append(external[j.role])
    if owners:
        item.update(status='external_writer',owners=sorted(set(owners)))
        save(marker,item)
        return True
    try:
        with (state/(j.role+'.log')).open('a') as log:
            print(utc(), 'start', j.role,file=log,flush=True)
            p=subprocess.Popen(j.argv,cwd=ROOT,stdin=subprocess.DEVNULL,stdout=log,stderr=log)
            item.update(status='running',child=process_id(p.pid),pid=p.pid,started_utc=utc())
            save(marker,item)
            code=p.wait()
            print(utc(),'exit',code,file=log,flush=True)
        item.update(exit_code=code,status='succeeded' if code==0 else 'failed',finished_utc=utc(),outputs=details(j.outputs))
        if code==0 and any(x.get('missing') for x in item['outputs']):
            item.update(status='failed',error='one or more expected outputs missing')
    except Exception as error:
        item.update(status='failed',error=type(error).__name__+': '+str(error))
    if item['status']=='succeeded':
        item.update(last_success_utc=utc(),last_success_unix=time.time())
    save(marker,item)
    return item['status']=='succeeded'


def run_lane(names,jobs,state,external):
    for name in names:
        ok=execute(jobs[name],state,external)
        # These reports belong to an ordered publication; preserve the last good snapshot on a source failure.
        if not ok and name in {'formal','usage'}:
            return


def serve(state,external):
    state.mkdir(mode=0o700,parents=True,exist_ok=True)
    with (state/'writer.lock').open('a') as lock:
        try:
            fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        except BlockingIOError:
            print('Another observer owns the publication lock',flush=True)
            return 0
        save(state/'owner.json',{'pid':os.getpid(),'owner':process_id(os.getpid()),'started_utc':utc(),
                                 'external':external})
        jobs=catalog()
        with ThreadPoolExecutor(max_workers=len(LANES)) as pool:
            pending={}
            due={names:0. for interval,names in LANES}
            while True:
                now=time.monotonic()
                for interval,names in LANES:
                    f=pending.get(names)
                    if f is not None:
                        if not f.done():
                            continue
                        try:
                            f.result()
                        except Exception as error:
                            print(utc(),names,'lane error',type(error).__name__,str(error),flush=True)
                        del pending[names]
                    if now>=due[names]:
                        pending[names]=pool.submit(run_lane,names,jobs,state,external)
                        due[names]=now+interval
                time.sleep(1)


def status(state):
    jobs=catalog()
    writers=direct_writers(jobs)
    owner=load(state/'owner.json') if (state/'owner.json').is_file() else {}
    rows={}
    for key,j in jobs.items():
        marker=state/(key+'.json')
        row=load(marker) if marker.exists() else {}
        rows[key]={'status':row.get('status'),'last_success_utc':row.get('last_success_utc'),
                   'last_error':row.get('error'),'child_alive':owner_alive(row.get('child') or ''),
                   'live_direct_writers':writers[key],'outputs':details(j.outputs)}
        registered=owner.get('external',{}).get(key)
        if registered:
            rows[key]['external_alive']=owner_alive(registered)
    return {'owner':owner,'service_alive':owner_alive(owner.get('owner') or ''),'reports':rows}


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command',choices=('serve','status','plan','observe'))
    parser.add_argument('role',choices=('audit','drift','health'),nargs='?')
    parser.add_argument('--state-dir',type=Path,default=STATE)
    parser.add_argument('--external',action='append',default=[],metavar='ROLE=BOOT:PID:START')
    args=parser.parse_args()
    if args.command=='observe':
        if not args.role:
            parser.error('observe requires an observation name')
        return observe(args.role)
    if args.command=='status':
        print(json.dumps(status(args.state_dir),indent=2))
    elif args.command=='plan':
        print(json.dumps([{'interval_seconds':s,'jobs':[{'role':n,'argv':catalog()[n].argv} for n in names]}
                          for s,names in LANES],indent=2))
    else:
        owner_file=args.state_dir/'owner.json'
        previous=load(owner_file).get('external',{}) if owner_file.is_file() else {}
        return serve(args.state_dir,external_map(args.external,catalog(),previous))


if __name__=='__main__':
    raise SystemExit(main())
