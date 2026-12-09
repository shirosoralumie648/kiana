"""Observe original SWE-Pro patch verifier containers without changing candidate or grader commands."""
import argparse
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
import stat
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import threading
import time


SUITE = Path(__file__).resolve().parents[1] / 'suites/swe-pro'
sys.path.insert(0, str(SUITE))
try:
    from controls import frozen_verifier, verifier_command
    from prepare import IMAGE_LOCK, REGISTRY, SELECTION, SOURCE, read_lock
finally:
    sys.path.remove(str(SUITE))

RUN = 'swe-pro-six-high-suite-dec01'
ARCHIVE = 'swe-original-grader-clocks-v1'
EVENT_FORMAT = '{{.Action}} {{.TimeNano}} {{.Actor.ID}} {{index .Actor.Attributes "image"}} {{index .Actor.Attributes "exitCode"}}'
INSPECT_FORMAT = '{{json .Config.Image}}\n{{json .Path}}\n{{json .Args}}\n{{json .Mounts}}\n{{json .HostConfig.NetworkMode}}'
ID = re.compile(r'[a-f0-9]{64}')


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def original_file(path):
    if not path.is_file() or path != path.resolve():
        raise ValueError('missing or redirected evidence file')
    return path.open('rb')


def identity(info):
    return dict(dev=info.st_dev, ino=info.st_ino)


def streamed_sha(path, expected_identity=None):
    with original_file(path) as stream:
        before = os.fstat(stream.fileno())
        if not stat.S_ISREG(before.st_mode) or (expected_identity is not None and identity(before) != expected_identity):
            raise ValueError('unexpected original artifact identity')
        sha = hashlib.sha256()
        for chunk in iter(lambda: stream.read(1024*1024), b''):
            sha.update(chunk)
        after = path.stat()
        if (identity(after), after.st_size, after.st_mtime_ns) != (identity(before), before.st_size, before.st_mtime_ns):
            raise ValueError('original artifact changed during digest')
        return sha.hexdigest(), before.st_size


def json_snapshot(path):
    with original_file(path) as stream:
        info = os.fstat(stream.fileno())
        raw = stream.read()
    after = path.stat()
    if info.st_size != len(raw) or (identity(info), info.st_size, info.st_mtime_ns) != (
            identity(after), after.st_size, after.st_mtime_ns):
        raise ValueError('evidence changed while reading')
    return json.loads(raw), digest(raw), identity(info)


def read(path):
    return json_snapshot(path)[0]


def publish(path, value):
    path.parent.mkdir(mode=0o700, exist_ok=True, parents=True)
    content = (json.dumps(value, sort_keys=True, indent=2) + '\n').encode()
    with tempfile.NamedTemporaryFile(dir=path.parent) as tmp:
        tmp.write(content)
        tmp.flush()
        try:
            os.link(tmp.name, path)
        except FileExistsError:
            if path != path.resolve() or path.read_bytes() != content:
                raise ValueError('inconsistent existing measurement')


def load_catalog(data):
    root = data/'runs'/RUN
    protocol = read(root/'protocol.json')
    selection = read(SELECTION)
    images = read_lock(selection, IMAGE_LOCK)
    if protocol['source'] != selection['revision']:
        raise ValueError('suite revision differs from the selection')
    catalog = {}
    for task in selection['tasks']:
        if task['split'] != 'formal':
            continue
        key = task['id']
        if images[key]['image_digest'] != protocol['images'][key]:
            raise ValueError('unexpected official image')
        short = digest(key.encode())[:16]
        matrix = Path(protocol['external_matrices'].get(key, root/'tasks'/short/(root.name+'-'+short)))
        catalog.setdefault(REGISTRY+'@'+protocol['images'][key], {})[matrix] = key
    return catalog


def bind_grader(candidates, metadata, image, source=SOURCE):
    observed_image, program, arguments, mounts, network = metadata
    binds = {m['Destination']:m for m in mounts if m['Type'] == 'bind'}
    if observed_image != image or set(binds) != {'/tests', '/tmp/submission.patch'} or any(m['RW'] for m in binds.values()):
        return None
    patch = Path(binds['/tmp/submission.patch']['Source'])
    matrix = patch.parent.parent
    local_id = patch.parent.name
    if matrix not in candidates or not ID.fullmatch(local_id) or patch.name != 'candidate.patch' or patch != patch.resolve():
        return None
    task = candidates[matrix]
    task_dir = source/'v2/tasks'/task
    if binds['/tests']['Source'] != str(task_dir/'tests'):
        return None
    invocation = patch.parent/'grade/invocation.json'
    info, invocation_sha, invocation_id = json_snapshot(invocation)
    protocol = frozen_verifier(info)
    expected = verifier_command(task_dir,image,'patch',patch,protocol)
    entrypoint = expected.index('--entrypoint')
    native_argv = [expected[entrypoint+1], *expected[entrypoint+3:]]
    plan = read(matrix/'protocol.json')
    matching = [r for r in plan['plan']['trials'] if r['trial_id'] == local_id and r['task'] == task]
    if (len(matching) != 1 or plan['official_image'] != image or info['kind'] != 'patch' or info['task'] != task
            or info['image'] != image or info['argv'] != expected or network != protocol['network']
            or [program,*arguments] != native_argv):
        return None
    submission, submission_sha, _ = json_snapshot(patch.parent/'submitted.json')
    sha, _ = streamed_sha(patch)
    if (sha != submission['patch_sha256'] or submission['product'] != matching[0]['product']
            or submission['model'] != matching[0]['condition'] or submission['tag'] != submission['product']+'__'+local_id):
        return None
    return dict(task=task, matrix=str(matrix), trial_id=local_id, image=image, patch_sha256=sha,
                invocation_sha256=invocation_sha, invocation_identity=invocation_id, submission_sha256=submission_sha)


def process_state(pid_dir):
    content = (pid_dir/'stat').read_text()
    # After the process name's closing parenthesis, column 3 is state and column 22 is starttime.
    fields = content[content.rindex(')') + 1:].split()
    return fields[0], int(fields[19])


def bound_logger(proc_root, cid, log):
    with original_file(log) as opened:
        file_id = identity(os.fstat(opened.fileno()))
    for pid in proc_root.iterdir():
        if not pid.name.isdecimal():
            continue
        try:
            if (pid/'comm').read_text().strip() != 'docker':
                continue
            if any(identity((pid/'fd'/str(fd)).stat()) != file_id for fd in (1, 2)):
                continue
            ticks = process_state(pid)[1]
            argv = (pid/'cmdline').read_bytes().split(b'\0')
            if (len(argv) == 5 and argv[0].rsplit(b'/',1)[-1] == b'docker'
                    and argv[1:] == [b'start', b'-a', cid.encode('ascii'), b'']
                    and process_state(pid)[1] == ticks):
                return dict(logger_pid=int(pid.name), logger_start_ticks=ticks, verifier_log_identity=file_id)
        except (OSError, ValueError, IndexError):
            # The process can exit or belong to a different user.
            continue
    return None


def logger_open(row, proc_root):
    try:
        state, ticks = process_state(proc_root/str(row['logger_pid']))
    except (FileNotFoundError, ProcessLookupError):
        return False
    except PermissionError:
        # /proc access can tighten while the Docker client exits. Permission denial alone proves nothing.
        return True
    return ticks == row['logger_start_ticks'] and state not in ('Z', 'X')


def finished_log(row, proc_root):
    deadline = time.monotonic() + 2
    while logger_open(row, proc_root):
        if time.monotonic() >= deadline:
            return None
        time.sleep(0.025)
    trial = Path(row['matrix'])/row['trial_id']
    _, invocation_sha, invocation_id = json_snapshot(trial/'grade/invocation.json')
    if invocation_id != row['invocation_identity'] or invocation_sha != row['invocation_sha256']:
        raise ValueError('original invocation changed before exit')
    path = trial/'grade/verifier.log'
    sha, size = streamed_sha(path, row['verifier_log_identity'])
    return dict(verifier_log_bytes=size, verifier_log_sha256=sha)


def handle(line, archive, catalog, inspect, *, source=SOURCE, proc_root=Path('/proc')):
    fields = line.split()
    if len(fields) not in (4, 5):
        return
    action, nano, cid, image = fields[:4]
    if (action not in ('start','die') or image not in catalog or not ID.fullmatch(cid)
            or not nano.isascii() or not nano.isdecimal() or int(nano) <= 0):
        return
    start = archive/'starts'/(cid+'.json')
    if action == 'start' and len(fields) == 4:
        if start.exists():
            record = read(start)
            if (record['start_event_ns'],record['image'],record['container_id']) != (int(nano),image,cid):
                raise ValueError('conflicting start for the same container ID')
            return
        metadata = inspect(cid)
        if metadata is None:
            return
        trial = bind_grader(catalog[image],metadata,image,source)
        if trial:
            log = Path(trial['matrix'])/trial['trial_id']/'grade/verifier.log'
            logger = bound_logger(proc_root,cid,log)
            if not logger:
                time.sleep(0.025)
                logger = bound_logger(proc_root,cid,log)
            if logger:
                publish(start, dict(schema=2, container_id=cid, start_event_ns=int(nano), **trial, **logger))
    elif action == 'die' and start.exists() and len(fields) == 5 and fields[4].isascii() and fields[4].isdigit():
        row = read(start)
        exit_code = int(fields[4])
        if row['image'] != image or row['container_id'] != cid or int(nano) <= row['start_event_ns'] or exit_code > 255:
            raise ValueError('inconsistent exit event')
        dest = archive/'trials'/row['trial_id']/(cid+'.json')
        base = dict(**row, die_event_ns=int(nano), exit_code=exit_code,
                    start_record_sha256=digest(start.read_bytes()))
        if dest.exists():
            previous = read(dest)
            if any(previous.get(k) != v for k,v in base.items()):
                raise ValueError('conflicting duplicate exit event')
            return
        if row['schema'] == 2:
            pending = archive/'pending'/(cid+'.json')
            publish(pending, base)
            finish_pending(archive, pending, proc_root)


def finish_pending(archive, pending, proc_root):
    base = read(pending)
    cid = base['container_id']
    if not ID.fullmatch(cid) or pending.name != cid+'.json' or not ID.fullmatch(base['trial_id']):
        raise ValueError('invalid queued verifier exit')
    start = archive/'starts'/(cid+'.json')
    row, start_sha, _ = json_snapshot(start)
    if (base['schema'] != 2 or base['start_record_sha256'] != start_sha
            or any(base.get(k) != v for k,v in row.items()) or base['die_event_ns'] <= row['start_event_ns']):
        raise ValueError('queued Docker exit and original start do not agree')
    evidence = finished_log(row, proc_root)
    if evidence is not None:
        dest = archive/'trials'/row['trial_id']/(cid+'.json')
        publish(dest, dict(**base, **evidence))
        pending.unlink(missing_ok=True)


def retry_pending(archive, proc_root):
    for pending in sorted((archive/'pending').glob('*.json')):
        try:
            finish_pending(archive, pending, proc_root)
        except FileNotFoundError:
            # The event stream can finish and retire this exact entry concurrently.
            if pending.exists():
                print('Pending verifier source is unavailable:',pending.stem,file=sys.stderr,flush=True)
        except (ValueError, KeyError, OSError, TypeError) as error:
            print('Could not reconcile verifier exit:',type(error).__name__,pending.stem,file=sys.stderr,flush=True)


@contextmanager
def pending_worker(archive):
    stopped = threading.Event()

    def work():
        while not stopped.is_set():
            retry_pending(archive, Path('/proc'))
            stopped.wait(5)

    thread = threading.Thread(target=work, daemon=True)
    thread.start()
    try:
        yield
    finally:
        stopped.set()
        thread.join()


def inspect_container(cid):
    proc = subprocess.run(['docker','inspect','--format',INSPECT_FORMAT,cid],
                          text=True,capture_output=True,timeout=10)
    if proc.returncode:  # A completed and removed verifier can no longer be attributed.
        return None
    return [json.loads(line) for line in proc.stdout.splitlines()]


@contextmanager
def event_reader():
    with subprocess.Popen(['docker','events','--since','2h','--filter','type=container','--filter','event=start',
                           '--filter','event=die','--format',EVENT_FORMAT], stdout=subprocess.PIPE,text=True) as proc:
        try:
            yield proc.stdout
        finally:
            proc.terminate()


def serve(data):
    archive = data/'reports'/ARCHIVE
    archive.mkdir(mode=0o700, exist_ok=True, parents=True)
    catalog = load_catalog(data)
    with (archive/'observer.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX|fcntl.LOCK_NB)
        with pending_worker(archive), event_reader() as events:
            for line in events:
                try:
                    handle(line,archive,catalog,inspect_container)
                except (ValueError,KeyError,OSError,TypeError,subprocess.TimeoutExpired) as error:
                    print('Could not bind verifier event:',type(error).__name__,str(error)[:140],file=sys.stderr,flush=True)
    raise RuntimeError('Docker event stream ended')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--data',type=Path,default=Path('/data/kiana-evals'))
    args = parser.parse_args()
    os.umask(0o077)
    serve(args.data.resolve())
