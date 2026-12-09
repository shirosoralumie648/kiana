"""Supervise the registered SWE public-verifier rechecks. Default and --check are read-only."""
import argparse
from collections import Counter
from contextlib import contextmanager
import fcntl
import hashlib
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import review_public_controls as review


POLICY_SHA256='acb986b8cc87c78ae28ab81830faaf7fceb402267ce0931b114a626105dadedf'
CACHE=Path('/data/kiana-evals/oci-prefetch-v1')
RUNNER=Path(__file__).with_name('run_suite.py').resolve()


def require(value,reason):
    if not value:
        raise ValueError(reason)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def safe(path):
    require(path.is_absolute() and path==path.resolve(),'unexpected redirection: '+str(path))
    return path


def read(path):
    return json.loads(safe(path).read_bytes())


def config(root):
    folder=safe(root/'upstream-network-rechecks')
    raw=safe(folder/'policy.json').read_bytes()
    require(sha(raw)==POLICY_SHA256,'public-recheck policy digest differs from registration')
    policy=json.loads(raw)
    require(policy['workers']==3 and policy['registry_pull_timeout']==7200 and policy['profile']=='upstream-public'
            and policy['actor_network']=='kiana-eval-actors','public-recheck execution settings differ')
    selection=safe(review.SELECTION).read_bytes()
    suite=safe(root/'protocol.json').read_bytes()
    require(sha(selection)==policy['selection_sha256'] and sha(suite)==policy['suite_sha256'],
            'frozen selection or suite digest differs from policy')
    rows=json.loads(selection)['tasks']
    ordered=[r['id'] for split in ('calibration','formal') for r in rows if r['split']==split]
    manifest=json.loads(suite)
    require(len(ordered)==len(set(ordered))==len(rows)==66 and set(ordered)==set(manifest['images'])
            and manifest['network']==policy['actor_network'],'inconsistent original 66-task matrix')
    return folder,policy,manifest,ordered


def command(item,root,policy,manifest):
    proof=item['proof']
    digest=review.proof_sha(proof)
    task=item['task']
    require(item['proof_sha256']==digest and proof['task']==task and proof['suite_protocol_sha256']==policy['suite_sha256']
            and proof['stage']=='v2_gold_and_noop_both_zero_before_first_actor' and proof['native_candidate_evidence'] is False
            and proof['wire_requests_observed'] is False and proof['image']==review.REGISTRY+'@'+manifest['images'][task],
            'wrong identity or admission for public-verifier proof')
    expected=[sys.executable,'-B',str(RUNNER),'--output',str(root),'--checkout',str(review.SOURCE.resolve()),
              '--image-lock',str(review.IMAGE_LOCK.resolve()),'--wiretap-root',str(review.TRACE.resolve()),
              '--tools-image',manifest['tools_image'],'--network',policy['actor_network'],'--base-url',manifest['gateway'],
              '--timeout',str(manifest['timeout']),'--only-task',task,'--retry-controls','--verifier-profile',policy['profile'],
              '--public-review-sha256',digest]
    require(item['argv']==expected,'unexpected command from public-control scanner')
    return [*item['argv'],'--workers',str(policy['workers']),'--image-pull-timeout',str(policy['registry_pull_timeout']),
            '--prefetch-cache',str(CACHE)]


def attempt_dir(folder,task):
    return safe(folder/'dispatches'/sha(task.encode()))


def inspect(root):
    folder,policy,manifest,order=config(root)
    # scan() rereads/validates the actual checkout, controls, no candidates, and every relevant live wire tag.
    result=review.scan(root)
    all_rows=result['eligible']+result['excluded']
    require(result['mode']=='review_only' and result['planned_tasks']==len(all_rows)==66
            and {r['task'] for r in all_rows}==set(order),'scanner did not reconcile the original 66 tasks')
    by_id={r['task']:r for r in result['eligible']}
    ready=[]; previous=[]
    for task in order:
        if task not in by_id:
            continue
        item=by_id[task]
        argv=command(item,root,policy,manifest)
        reservation=attempt_dir(folder,task)
        if reservation.exists():
            previous.append(task)
        else:
            ready.append({'task':task,'proof_sha256':item['proof_sha256'],'argv':argv,'source':item})
    return result,ready,previous


def encoded(value):
    return (json.dumps(value,ensure_ascii=False,indent=2,allow_nan=False)+'\n').encode()


def sync_dir(path):
    fd=os.open(safe(path),os.O_RDONLY|os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def create(path,data):
    with safe(path).open('xb') as stream:
        stream.write(data)
        stream.flush()
        os.fsync(stream.fileno())


def replace(path,data):
    safe(path)
    with tempfile.NamedTemporaryFile(dir=path.parent,delete=False) as stream:
        temporary=Path(stream.name)
        try:
            stream.write(data)
            stream.flush()
            os.fsync(stream.fileno())
            os.replace(temporary,path)
        finally:
            temporary.unlink(missing_ok=True)


def save_scan(folder,result,previous):
    target=folder/'scan.json'
    old=safe(target).read_bytes() if target.exists() else None
    doc={**result,'reserved_by_supervisor':previous,'policy_sha256':POLICY_SHA256}
    if old:
        prior=json.loads(old)
        if {k:v for k,v in prior.items() if k!='scanned_unix'}!=doc:
            history=safe(folder/'scan-history')
            history.mkdir(mode=0o700,exist_ok=True)
            archive=safe(history/(sha(old)+'.json'))
            if archive.exists():
                require(archive.read_bytes()==old,'prior scan history changed')
            else:
                create(archive,old)
    replace(target,encoded({**doc,'scanned_unix':time.time()}))


@contextmanager
def owner(folder):
    path=safe(folder/'.lock')
    with path.open('rb') as handle:
        try:
            fcntl.flock(handle,fcntl.LOCK_EX|fcntl.LOCK_NB)
        except BlockingIOError:
            yield None
            return
        yield handle


def summary(result,ready,previous):
    return dict(planned_tasks=result['planned_tasks'],eligible=len(result['eligible']),ready=len(ready),
                previous_supervisor_reservations=previous,excluded_by_reason=dict(Counter(v['reason'] for v in result['excluded'])),
                policy_sha256=POLICY_SHA256,ready_argv=[r['argv'] for r in ready])


def step(root,folder,lock,run=subprocess.run):
    result,ready,previous=inspect(root)
    save_scan(folder,result,previous)
    info=summary(result,ready,previous)
    if not ready:
        return info
    item=ready[0]
    task=item['task']
    path=attempt_dir(folder,task)
    path.parent.mkdir(mode=0o700,exist_ok=True)
    # A lost process after this point leaves the original reservation for manual reconciliation.
    path.mkdir(mode=0o700,exist_ok=False)
    create(path/'registration.json',encoded(dict(task=task,policy_sha256=POLICY_SHA256,source=item['source'],
         argv=item['argv'],registered_unix=time.time(),scope='one original public-control recheck')))
    for directory in (path,path.parent,folder):
        sync_dir(directory)
    with (path/'runner.log').open('xb') as log:
        process=run(item['argv'],stdin=subprocess.DEVNULL,stdout=log,stderr=subprocess.STDOUT,pass_fds=(lock.fileno(),),check=False)
    create(path/'result.json',encoded(dict(task=task,proof_sha256=item['proof_sha256'],exit_code=process.returncode,
           finished_unix=time.time(),native_outcomes='read from original task matrix')))
    sync_dir(path)
    return {**info,'launched':task,'exit_code':process.returncode}


def main(argv=None):
    p=argparse.ArgumentParser(description=__doc__)
    action=p.add_mutually_exclusive_group()
    action.add_argument('--check',action='store_true',help='read and validate all 66 cases; write nothing (default)')
    action.add_argument('--once',action='store_true',help='scan and submit at most the first eligible original task')
    action.add_argument('--watch',action='store_true',help='hold the registered lock and scan indefinitely')
    p.add_argument('--interval',type=float,default=60,help='seconds between completed scans, 1 to 3600')
    args=p.parse_args(argv)
    if not math.isfinite(args.interval) or not 1<=args.interval<=3600:
        p.error('--interval must be between one second and one hour')
    root=review.ROOT
    folder,*_=config(root)
    if not (args.once or args.watch):
        result,ready,previous=inspect(root)
        print(json.dumps(summary(result,ready,previous),ensure_ascii=False),flush=True)
        return 0
    os.umask(0o077)
    while True:
        with owner(folder) as lock:
            if lock is not None:
                while True:
                    record=step(root,folder,lock)
                    print(json.dumps(record,ensure_ascii=False),flush=True)
                    if args.once:
                        return record.get('exit_code',0)
                    time.sleep(args.interval)
            print('Another public-recheck owner still holds the registered lock.',flush=True)
            if args.once:
                return 0
        # A prior child inherits the reservation lock even when its supervisor exits.
        # Stay available to take over after that child has completed.
        time.sleep(args.interval)


if __name__=='__main__':
    raise SystemExit(main())
