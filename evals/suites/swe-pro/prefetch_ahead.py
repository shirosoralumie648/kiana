"""Keep the next two original SWE-Pro formal images ready in the bounded compressed cache."""
import argparse
from contextlib import contextmanager
import fcntl
import hashlib
from http.client import HTTPException
import json
import os
from pathlib import Path
import shutil
import sys
import time
from types import SimpleNamespace

import prefetch
from prepare import IMAGE_LOCK, SELECTION, read_lock


def read(path):
    return json.loads(path.read_bytes())


def frozen_tasks(run):
    selection = read(SELECTION)
    lock = read_lock(selection, IMAGE_LOCK)
    protocol = read(run/'protocol.json')
    formal = [r['id'] for r in selection['tasks'] if r['split']=='formal']
    if (len(set(formal))!=len(formal) or len(formal)!=60 or protocol['source']!=selection['revision']
            or any(protocol['images'].get(t)!=lock[t]['image_digest'] for t in formal)):
        raise ValueError('formal selection, suite protocol or image lock mismatch')
    return {t:lock[t] for t in formal if t not in protocol['external_matrices']}


def workdir(run, task):
    return run/'tasks'/hashlib.sha256(task.encode()).hexdigest()[:16]


def foreground_pull(run, now):
    # A killed foreground coordinator can leave an open receipt. Its recorded deadline bounds priority.
    for directory in (run/'tasks').glob('*/image-pull'):
        attempts = sorted(directory.glob('attempt-*.json'))
        if attempts:
            record = read(attempts[-1])
            if (record['stage']=='image_pull' and record['status']=='running'
                    and now<=record['started_at_unix']+record['timeout_seconds']+30):
                return True
    return False


def still_needs_ready_image(work, task, image, state):
    # work is created before the coordinator takes its dispatch lock. Releasing on mkdir would
    # invalidate the same image the coordinator is about to import.
    if state not in (None,'running_controls_or_matrix','awaiting_disk'):
        return False
    imports = sorted((work/'cache-import').glob('attempt-*.json'))
    if imports:
        attempt = read(imports[-1])
        if ((attempt.get('task'),attempt.get('image'))==(task,image)
                and attempt.get('status') not in ('checking','loading')):
            return False
    return not (any((work/'image-pull').glob('attempt-*.json')) or any((work/'controls').glob('attempt-*'))
                or (work/'cleanup.json').is_file())


def window_state(args, tasks):
    queue_file = args.run/'queue.json'
    queue = read(queue_file) if queue_file.is_file() else {}
    ledger = args.cache/'window.json'
    ready = {}
    if ledger.is_file():
        window = read(ledger)
        if (ledger.is_symlink() or window.get('schema')!=1 or window.get('repository')!=prefetch.REGISTRY
                or any(tasks.get(t)!=v for t,v in window['images'].items()) or len(window['images'])>2):
            raise ValueError('unexpected compressed cache window')
        ready = window['images']
    waiting, pinned, disk_deferred, oversized = [], [], [], []
    total = 0
    window_full = False
    furthest_acquisition = -1
    for position,(task, meta) in enumerate(tasks.items()):
        work = workdir(args.run,task)
        if task in queue or work.exists():
            if (any((work/'cache-import').glob('attempt-*.json')) or any((work/'image-pull').glob('attempt-*.json'))
                    or any((work/'controls').glob('attempt-*')) or queue.get(task,{}).get('status')=='receipted'):
                furthest_acquisition = position
            state = queue.get(task,{}).get('status')
            if task in ready and still_needs_ready_image(work,task,prefetch.REGISTRY+'@'+meta['image_digest'],
                                                         state):
                if state=='awaiting_disk':
                    disk_deferred.append((position,task))
                else:
                    pinned.append(task)
            continue
        # Include an upper bound for the manifest and config before allowing a two-image window.
        size = meta['compressed_layer_bytes']+2*prefetch.META_LIMIT
        if size>args.cap_gib*prefetch.GIB:
            oversized.append(task)
        elif not window_full and len(waiting)<2:
            if total+size>args.cap_gib*prefetch.GIB:
                window_full = True
            else:
                waiting.append(task)
                total += size
    # Retain a warm, disk-deferred task until it is consumed or the primary reader actually
    # acquires a later image. A later mkdir or another low-disk decision is insufficient evidence.
    pinned.extend(t for position,t in disk_deferred if position>=furthest_acquisition)
    if pinned:
        status = 'awaiting_cache_consumer'
    elif not waiting:
        status = 'no_fitting_image' if oversized else 'complete'
    elif all(t in ready for t in waiting):
        status = 'prepared'
    elif foreground_pull(args.run,time.time()):
        status = 'foreground_pull'
    elif shutil.disk_usage(args.cache if args.cache.is_dir() else args.cache.parent).free<=args.reserve_gib*prefetch.GIB:
        status = 'data_reserve'
    else:
        status = 'fetch'
    return dict(status=status,next_tasks=waiting,verified=list(ready),retained_for_dispatch=pinned,
                over_window_cap=oversized)


@contextmanager
def producer_lock(cache):
    # Initialize the cache format before adding the supervisor lock, using the existing fetch lock.
    with prefetch.locked_root(cache,True):
        path = cache/'ahead.lock'
        if path.is_symlink():
            raise ValueError('unexpected supervisor lock symlink')
        lock = path.open('a')
    with lock:
        fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        yield


class ForegroundPull(RuntimeError):
    pass


def supervise(args, tasks):
    previous = None
    failures = 0
    while True:
        try:
            state = window_state(args,tasks)
            if state!=previous:
                print(json.dumps(state),flush=True)
                previous = state
            if state['status'] in ('complete','no_fitting_image'):
                return
            if state['status']=='fetch':
                def priority():
                    if foreground_pull(args.run,time.time()):
                        raise ForegroundPull()
                fetch_args = SimpleNamespace(run=args.run,cache=args.cache,cap_gib=args.cap_gib,
                                             reserve_gib=args.reserve_gib,task=state['next_tasks'])
                prefetch.fetch(fetch_args,priority_check=priority)
            failures = 0
        except (ForegroundPull,BlockingIOError):
            failures = 0
        except (OSError,RuntimeError,ValueError,KeyError,HTTPException) as exc:
            # Exception strings from a transport can include signed blob URLs.
            print(json.dumps(dict(status='retry',error_type=type(exc).__name__)),flush=True)
            if args.once:
                raise
            failures = min(failures+1,5)
        if args.once:
            return
        time.sleep(min(600,args.interval*2**failures))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--run',type=Path,default=Path('/data/kiana-evals/runs/swe-pro-six-high-suite-dec01'))
    parser.add_argument('--cache',type=Path,default=Path('/data/kiana-evals/oci-prefetch-v1'))
    parser.add_argument('--cap-gib',type=float,default=4,help='compressed cache ceiling, at most 4 GiB')
    parser.add_argument('--reserve-gib',type=float,default=20,help='keep at least 20 GiB available on cache volume')
    parser.add_argument('--interval',type=int,default=30)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--status',action='store_true',help='only inspect queue and cache; no locks, downloads or writes')
    mode.add_argument('--once',action='store_true',help='process one window and return')
    args = parser.parse_args()
    if not 0<args.cap_gib<=4 or not 20<=args.reserve_gib<=1000 or not 1<=args.interval<=600:
        parser.error('invalid cache limits or refresh interval')
    tasks = frozen_tasks(args.run)
    if args.status:
        print(json.dumps(window_state(args,tasks)))
        return
    os.umask(0o077)
    with producer_lock(args.cache):
        print(json.dumps(dict(status='supervising',pid=os.getpid(),cache=str(args.cache))),flush=True)
        supervise(args,tasks)


if __name__=='__main__':
    try:
        main()
    except (OSError,ValueError,KeyError,RuntimeError,HTTPException) as exc:
        print('preload supervisor stopped:',type(exc).__name__,file=sys.stderr)
        sys.exit(1)
