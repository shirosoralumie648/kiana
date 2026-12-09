"""Cache up to two future frozen Linux/amd64 SWE images off the Docker filesystem.

fetch writes a capped, resumable compressed cache. emit streams a verified, digest-only
OCI archive to stdout. Neither command contacts the Docker daemon or edits a suite.
"""
import argparse
from contextlib import contextmanager
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import sys
import tarfile
import time
from http.client import HTTPException

from prepare import IMAGE_LOCK, SELECTION, atomic_json, read_lock
from probe_prefetch import BASE, MANIFESTS, PIN, PublicRegistry, REPO

GIB=1024**3
BLOCK=1024**2
NAME='kiana-swe-public-prefetch-v1'
REGISTRY='ghcr.io/'+REPO
META_LIMIT=1024**2
MANIFEST_TYPES=MANIFESTS.split(', ')
OBJECT=re.compile(r'[a-f0-9]{64}(?:\.partial)?')


def sha(data):
    return 'sha256:'+hashlib.sha256(data).hexdigest()


def valid_desc(entry):
    if (not isinstance(entry,dict) or not PIN.fullmatch(str(entry.get('digest','')))
            or type(entry.get('size')) is not int or entry['size']<=0
            or 'urls' in entry or 'data' in entry):
        raise ValueError('expected sized registry-local SHA-256 descriptor')
    return entry['digest'],entry['size']


def manifest_data(raw,meta):
    if sha(raw)!=meta['image_digest']:
        raise ValueError('manifest differs from frozen digest')
    m=json.loads(raw)
    if m.get('schemaVersion')!=2 or m.get('mediaType') not in MANIFEST_TYPES or not m.get('layers'):
        raise ValueError('unsupported manifest type')
    config=valid_desc(m['config'])
    layers=[valid_desc(d) for d in m['layers']]
    if config[1]>META_LIMIT or sum(size for _,size in layers)!=meta['compressed_layer_bytes']:
        raise ValueError('configuration or layer sizes disagree with frozen image')
    blobs={config[0]:config[1]}
    for digest,size in layers:
        if blobs.setdefault(digest,size)!=size:
            raise ValueError('same blob digest with different declared lengths')
    return m,blobs


def validate_platform(path, manifest):
    config=json.loads(path.read_bytes())
    if (config.get('os')!='linux' or config.get('architecture')!='amd64'
            or (config.get('rootfs') or {}).get('type')!='layers'
            or len(config['rootfs'].get('diff_ids',[]))!=len(manifest['layers'])
            or any(not PIN.fullmatch(d) for d in config['rootfs']['diff_ids'])):
        raise ValueError('image config does not establish linux/amd64 layers')


def verify(path, digest, size):
    if path.is_symlink() or not path.is_file() or path.stat().st_size!=size:
        raise ValueError('missing or wrongly sized cache object '+digest)
    h=hashlib.sha256()
    with path.open('rb') as f:
        for chunk in iter(lambda:f.read(BLOCK),b''):
            h.update(chunk)
    if 'sha256:'+h.hexdigest()!=digest:
        raise ValueError('cached SHA-256 mismatch '+digest)


@contextmanager
def locked_root(root, create):
    if root.is_symlink():
        raise ValueError('cache root cannot be a symlink')
    if create:
        root.mkdir(parents=True,exist_ok=True,mode=0o700)
    if not root.is_dir():
        raise ValueError('cache is missing')
    marker=root/'cache-format'
    if create and not marker.exists():
        if any(root.iterdir()):
            raise ValueError('refusing to adopt nonempty directory')
        with marker.open('x') as f:
            f.write(NAME+'\n')
    if marker.is_symlink() or marker.read_text().strip()!=NAME:
        raise ValueError('cache identity mismatch')
    lock=root/('fetch.lock' if create else 'window.lock')
    if lock.is_symlink():
        raise ValueError('unexpected lock symlink')
    with lock.open('a') as f:
        fcntl.flock(f,(fcntl.LOCK_EX if create else fcntl.LOCK_SH)|fcntl.LOCK_NB)
        objects=root/'blobs'
        if create:
            objects.mkdir(exist_ok=True,mode=0o700)
        if not objects.is_dir() or objects.is_symlink():
            raise ValueError('invalid object store')
        yield objects


@contextmanager
def rotation(root):
    # Streaming imports may read an older completed window while the producer downloads.
    lock=root/'window.lock'
    if lock.is_symlink():
        raise ValueError('unexpected rotation lock symlink')
    with lock.open('a') as f:
        fcntl.flock(f,fcntl.LOCK_EX|fcntl.LOCK_NB)
        yield


def disk_guard(path,reserve,extra):
    if shutil.disk_usage(path).free<reserve+extra:
        raise ValueError('cache filesystem reserve would be crossed')


def stop_if_dispatched(run, tasks):
    queue=run/'queue.json'
    states=json.loads(queue.read_bytes()) if queue.is_file() else {}
    for task in tasks:
        short=hashlib.sha256(task.encode()).hexdigest()[:16]
        if task in states or (run/'tasks'/short).exists():
            raise RuntimeError('suite reached a selected prefetch task; yield to the scheduler')


def registry_data(registry,path,size):
    with registry.open(BASE+path,accept=MANIFESTS if '/manifests/' in path else None) as (response,_):
        if response.status==401:
            raise PermissionError('anonymous registry token expired')
        if response.status!=200:
            raise ValueError('public metadata HTTP '+str(response.status))
        data=response.read(size+1)
        if len(data)>size:
            raise ValueError('oversized metadata')
        return data


def fetch_blob(directory, registry, digest, size, reserve, check_dispatch):
    path=directory/digest[7:]
    if path.exists():
        verify(path,digest,size)
        return 'cached'
    partial=path.with_name(path.name+'.partial')
    if partial.is_symlink() or (partial.exists() and not partial.is_file()):
        raise ValueError('invalid partial object')
    offset=partial.stat().st_size if partial.exists() else 0
    if offset>size:
        raise ValueError('partial exceeds descriptor')
    if offset<size:
        disk_guard(directory,reserve,size-offset)
        check_dispatch()
        with registry.open(BASE+'/blobs/'+digest,byte_range=(offset,size-1) if offset else None) as (resp,_):
            if resp.status==401:
                raise PermissionError('anonymous registry token expired')
            if offset:
                if resp.status!=206 or resp.getheader('Content-Range')!=f'bytes {offset}-{size-1}/{size}':
                    raise ValueError('server did not confirm the exact resume range')
            elif resp.status!=200:
                raise ValueError('blob HTTP '+str(resp.status))
            n=resp.getheader('Content-Length')
            if n is not None and (not n.isdecimal() or int(n)!=size-offset):
                raise ValueError('incorrect transfer length')
            with partial.open('ab') as out:
                left=size-offset
                while left:
                    check_dispatch()
                    disk_guard(directory,reserve,min(BLOCK,left))
                    chunk=resp.read(min(BLOCK,left))
                    if not chunk:
                        raise ValueError('short blob; partial retained for resume')
                    out.write(chunk)
                    left-=len(chunk)
                if resp.read(1):
                    raise ValueError('unexpected trailing blob data')
    try:
        verify(partial,digest,size)
    except ValueError:
        partial.unlink(missing_ok=True)
        raise
    partial.replace(path)
    return 'resumed' if offset else 'downloaded'


def retry_anonymous(registry, fn):
    try:
        return fn()
    except PermissionError as error:
        if str(error)!='anonymous registry token expired':
            raise
        registry.anonymous_login()
        return fn()


def choices(task_ids):
    selection=json.loads(SELECTION.read_bytes())
    lock=read_lock(selection,IMAGE_LOCK)
    allowed={r['id'] for r in selection['tasks'] if r['split']=='formal'}
    if not 1<=len(task_ids)<=2 or len(set(task_ids))!=len(task_ids) or set(task_ids)-allowed:
        raise ValueError('select one or two distinct original formal tasks')
    return {task:lock[task] for task in task_ids}


def fetch(args, registry=None, *, priority_check=None):
    selection=choices(args.task)
    protocol=json.loads((args.run/'protocol.json').read_bytes())
    if any(protocol['images'].get(k)!=v['image_digest'] for k,v in selection.items()):
        raise ValueError('live suite digest does not match freeze')
    stop_if_dispatched(args.run,selection)
    if priority_check:
        priority_check()
    registry=registry or PublicRegistry()
    registry.anonymous_login()
    with locked_root(args.cache,True) as objects:
        last_check=0
        waiting=set(selection)
        def check():
            nonlocal last_check
            now=time.monotonic()
            if now-last_check>=2:
                stop_if_dispatched(args.run,waiting)
                if priority_check:
                    priority_check()
                last_check=now
        raw_manifests={}
        manifests={}
        wanted={}
        for task,meta in selection.items():
            digest=meta['image_digest']
            current=objects/digest[7:]
            if current.exists():
                if current.is_symlink() or current.stat().st_size>META_LIMIT:
                    raise ValueError('invalid cached manifest')
                raw=current.read_bytes()
            else:
                raw=retry_anonymous(registry,lambda:registry_data(registry,'/manifests/'+digest,META_LIMIT))
            manifest,blobs=manifest_data(raw,meta)
            raw_manifests[digest]=raw
            manifests[task]=manifest
            for d,n in {**blobs,digest:len(raw)}.items():
                if wanted.setdefault(d,n)!=n:
                    raise ValueError('conflicting window descriptors')
        cap=int(args.cap_gib*GIB)
        reserve=int(args.reserve_gib*GIB)
        if sum(wanted.values())>cap:
            raise ValueError('compressed window exceeds cache cap')
        # Only rotation can remove blobs; an active stream holds its shared lock throughout.
        ledger=args.cache/'window.json'
        with rotation(args.cache):
            check()
            old=list(objects.iterdir())
            if any(p.is_symlink() or not p.is_file() or not OBJECT.fullmatch(p.name) for p in old):
                raise ValueError('unrecognized file in private object store')
            previous=json.loads(ledger.read_bytes()) if ledger.exists() else {}
            ready={k:v for k,v in previous.get('images',{}).items() if selection.get(k)==v}
            atomic_json(ledger,dict(schema=1,repository=REGISTRY,images=ready))
            for p in old:
                if 'sha256:'+p.name.split('.')[0] not in wanted:
                    p.unlink()
                elif p.name.endswith('.partial'):
                    if p.stat().st_size>wanted['sha256:'+p.name[:-8]] or (objects/p.name[:-8]).exists():
                        raise ValueError('conflicting or oversized partial cache object')
        for digest,raw in raw_manifests.items():
            dest=objects/digest[7:]
            if not dest.exists():
                tmp=dest.with_name(dest.name+'.partial')
                disk_guard(objects,reserve,len(raw))
                tmp.write_bytes(raw)
                tmp.replace(dest)
        results={}
        for task,manifest in manifests.items():
            for entry in [manifest['config'],*manifest['layers']]:
                d,n=valid_desc(entry)
                if d not in results:
                    results[d]=retry_anonymous(registry,lambda:fetch_blob(objects,registry,d,n,reserve,check))
                if entry is manifest['config']:
                    validate_platform(objects/d[7:],manifest)
            ready[task]=selection[task]
            waiting.remove(task)
            window=dict(schema=1,repository=REGISTRY,images=ready,window_compressed_unique_bytes=sum(wanted.values()),
                        transfer_counts={s:list(results.values()).count(s) for s in set(results.values())})
            # Expose the first verified image immediately even if the second is still downloading.
            atomic_json(ledger,window)
        return window


def add_bytes(archive, name, raw):
    i=tarfile.TarInfo(name)
    i.size=len(raw)
    archive.addfile(i,io.BytesIO(raw))


def emit(cache,task,output,expected_digest=None):
    meta=choices([task])[task]
    digest=meta['image_digest']
    if expected_digest is not None and digest!=expected_digest:
        raise ValueError('dispatcher digest differs from registered task')
    with locked_root(cache,False) as objects:
        window=json.loads((cache/'window.json').read_bytes())
        if window.get('repository')!=REGISTRY or window.get('images',{}).get(task)!=meta:
            raise ValueError('window does not contain a completed and registered image')
        path=objects/digest[7:]
        if path.is_symlink() or path.stat().st_size>META_LIMIT:
            raise ValueError('invalid cached manifest')
        raw=path.read_bytes()
        manifest,blobs=manifest_data(raw,meta)
        for d,n in blobs.items():
            verify(objects/d[7:],d,n)
        validate_platform(objects/manifest['config']['digest'][7:],manifest)
        canonical=REGISTRY+'@'+digest
        descriptor=dict(mediaType=manifest['mediaType'],size=len(raw),digest=digest,platform={'os':'linux','architecture':'amd64'},
                        annotations={'org.opencontainers.image.ref.name':canonical,'io.containerd.image.name':canonical})
        index=dict(schemaVersion=2,mediaType='application/vnd.oci.image.index.v1+json',manifests=[descriptor])
        with tarfile.open(fileobj=output,mode='w|') as archive:
            add_bytes(archive,'oci-layout',b'{"imageLayoutVersion":"1.0.0"}')
            add_bytes(archive,'index.json',json.dumps(index,separators=(',',':')).encode())
            add_bytes(archive,'blobs/sha256/'+digest[7:],raw)
            for d,n in blobs.items():
                i=tarfile.TarInfo('blobs/sha256/'+d[7:])
                i.size=n
                with (objects/d[7:]).open('rb') as f:
                    archive.addfile(i,f)


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--cache',type=Path,default=Path('/data/kiana-evals/oci-prefetch-v1'))
    sub=p.add_subparsers(dest='command',required=True)
    download=sub.add_parser('fetch')
    download.add_argument('--task',action='append',required=True)
    download.add_argument('--run',type=Path,default=Path('/data/kiana-evals/runs/swe-pro-six-high-suite-dec01'))
    download.add_argument('--cap-gib',type=float,default=4)
    download.add_argument('--reserve-gib',type=float,default=20)
    archive=sub.add_parser('emit')
    archive.add_argument('--task',required=True)
    archive.add_argument('--expect-digest',help='require this dispatch-owned manifest digest before streaming')
    a=p.parse_args()
    os.umask(0o077)
    if a.command=='fetch':
        if not 0<a.cap_gib<=8 or not 0<a.reserve_gib<=1_000:
            p.error('invalid cache size or free-space reserve')
        print(json.dumps(fetch(a)))
    else:
        emit(a.cache,a.task,sys.stdout.buffer,a.expect_digest)


if __name__=='__main__':
    try:
        main()
    except (OSError,ValueError,KeyError,TypeError,RuntimeError,HTTPException) as error:
        # Network exceptions can contain a signed redirect target. Keep anonymous transport state private.
        print('prefetch stopped:',str(error) if type(error) in (ValueError,RuntimeError) else type(error).__name__,file=sys.stderr)
        raise SystemExit(1)
