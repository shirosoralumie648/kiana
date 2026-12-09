"""Consume a completed, local compressed window after dispatch ownership and disk admission."""
import hashlib
import json
import math
from pathlib import Path
import re
import subprocess
import sys
import time

from prepare import REGISTRY, atomic_json
from probe_prefetch import PIN
import image_acquisition

STAGE='prefetch_cache_import'


def entry_matches(window, task, image, meta):
    return (type(window.get('schema')) is int and window['schema']==1 and window.get('repository')==REGISTRY
            and PIN.fullmatch(meta['image_digest'])
            and image==window['repository']+'@'+meta['image_digest']
            and window.get('images',{}).get(task)==meta)


def stream_load(cache,task,digest,seconds):
    command=[sys.executable,'-B',str(Path(__file__).with_name('prefetch.py')),
             '--cache',str(cache),'emit','--task',task,'--expect-digest',digest]
    end=time.monotonic()+seconds
    producer=subprocess.Popen(command,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL)
    loader=None
    try:
        loader=subprocess.Popen(['docker','image','load','--quiet'],stdin=producer.stdout,
                                stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        producer.stdout.close()
        rc=loader.wait(timeout=max(0,end-time.monotonic()))
        code=producer.wait(timeout=max(0,end-time.monotonic()))
        return code,rc
    finally:
        if producer.stdout and not producer.stdout.closed:
            producer.stdout.close()
        for process in (loader,producer):
            if process is not None and process.poll() is None:
                process.kill()
        for process in (loader,producer):
            if process is not None:
                process.wait()


def inspect_canonical(image):
    selector='{{json .RepoDigests}} {{.Os}} {{.Architecture}} {{.Id}}'
    p=subprocess.run(['docker','image','inspect','--format',selector,image],capture_output=True,
                     text=True,timeout=30)
    if p.returncode:
        return None
    refs,osname,arch,id_=p.stdout.strip().rsplit(' ',3)
    refs=json.loads(refs)
    if not isinstance(refs,list) or image not in refs or (osname,arch)!=('linux','amd64') or not PIN.fullmatch(id_):
        return None
    return dict(canonical_digest=image,platform='linux/amd64',image_id=id_)


def consume(cache,work,task,image,meta,timeout):
    """A false result leaves the caller on its normal upstream pull path."""
    if cache is None:
        return False
    cache=Path(cache)
    ledger=cache/'window.json'
    if not ledger.exists():
        return False
    start=time.time()
    record=dict(schema=1,stage=STAGE,task=task,image=image,started_at_unix=start,finished_at_unix=None,
                status='checking',cache=str(cache),producer_exit=None,loader_exit=None)
    folder=work/'cache-import'
    if folder.is_symlink():
        raise ValueError('invalid cache-import evidence location')
    folder.mkdir(exist_ok=True,mode=0o700)
    path=folder/f'attempt-{time.time_ns():020d}.json'
    try:
        if ledger.is_symlink() or ledger.stat().st_size>1024**2:
            raise ValueError('invalid cache window file')
        raw=ledger.read_bytes()
        window=json.loads(raw)
        record['window_sha256']=hashlib.sha256(raw).hexdigest()
        if task not in window.get('images',{}):
            record['status']='not_ready'
            return False
        if not entry_matches(window,task,image,meta):
            record['status']='identity_mismatch'
            return False
        history=image_acquisition.attempts(work,image)
        previously=work/'image-pull/legacy-timeout.json'
        if history:
            previously=work/'image-pull'/f"attempt-{history[-1]['attempt']:03d}.json"
        if previously.is_file() and not previously.is_symlink():
            record['prior_image_pull_sha256']=hashlib.sha256(previously.read_bytes()).hexdigest()
        record['status']='loading'
        atomic_json(path,record)
        record['producer_exit'],record['loader_exit']=stream_load(cache,task,meta['image_digest'],timeout)
        if record['producer_exit']!=0 or record['loader_exit']!=0:
            record['status']='stream_failed'
            return False
        inspection=inspect_canonical(image)
        if not inspection:
            record['status']='digest_or_platform_unconfirmed'
            return False
        record.update(status='succeeded',inspection=inspection)
        return True
    except (OSError,ValueError,KeyError,TypeError,AttributeError,subprocess.SubprocessError) as error:
        record.update(status='import_error',error_type=type(error).__name__)
        return False
    finally:
        record['finished_at_unix']=time.time()
        atomic_json(path,record)


def resolved_witness(work,task,image,witness,earliest):
    """Require an inspected import that explicitly witnessed this exact earlier registry receipt."""
    folder=work/'cache-import'
    if folder.is_symlink() or not folder.is_dir() or witness.is_symlink() or not witness.is_file():
        return False
    prior_hash=hashlib.sha256(witness.read_bytes()).hexdigest()
    for path in folder.glob('attempt-*.json'):
        if (not re.fullmatch(r'attempt-[0-9]{20}\.json',path.name) or path.is_symlink()
                or not path.is_file() or path.stat().st_size>16384):
            continue
        try:
            r=json.loads(path.read_bytes())
            inspected=r.get('inspection',{})
            times=[r['started_at_unix'],r['finished_at_unix']]
            codes=[r['producer_exit'],r['loader_exit']]
            if (type(r.get('schema')) is int and r['schema']==1 and r['stage']==STAGE and r['task']==task and r['image']==image
                    and r['status']=='succeeded' and all(type(c) is int and c==0 for c in codes)
                    and r.get('prior_image_pull_sha256')==prior_hash
                    and inspected['canonical_digest']==image and inspected['platform']=='linux/amd64'
                    and PIN.fullmatch(inspected['image_id']) and re.fullmatch('[0-9a-f]{64}',r['window_sha256'])
                    and all(type(t) in (int,float) and math.isfinite(t) for t in times) and 0<times[0]<=times[1]
                    and (earliest is None or earliest<=times[0])):
                return True
        except (OSError,ValueError,KeyError,AttributeError,TypeError):
            continue
    return False
