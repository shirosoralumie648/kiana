"""Pull one frozen SWE-Pro image and retain only its acquisition outcome."""
import fcntl
import json
import math
import re
import subprocess
import time
from pathlib import Path

from prepare import REGISTRY, atomic_json

DEFAULT_PULL_TIMEOUT = 7200
_IMAGE = re.compile(re.escape(REGISTRY) + r"@sha256:[a-f0-9]{64}")
_HTTP_STATUS = re.compile(
    r"\b(?:http(?:/\d+(?:\.\d+)?)?(?: error| status)?|(?:response )?status)(?: code)?"
    r"\s*[:=]?\s*(\d{3})\b|\bunexpected status from [^\n]*?:\s+(\d{3})(?:\s|$)", re.I)
_PERMANENT = re.compile(
    r"\b(?:unauthorized|forbidden|denied|not ?found|manifest unknown|name unknown|"
    r"blob unknown|no matching manifest|no such host|"
    r"authentication required|invalid (?:credentials|username|password)|insufficient.scope|"
    r"no space left|disk quota exceeded|read.only file system|digest mismatch|"
    r"certificate signed by unknown authority)\b", re.I)
_TRANSIENT = re.compile(
    r"\b(?:toomanyrequests|too many requests|internal server error|bad gateway|service unavailable|"
    r"gateway time.?out|connection reset by peer|connection timed out|i/o timeout|"
    r"tls handshake timeout|network is unreachable|temporary failure in name resolution|"
    r"server misbehaving|context deadline exceeded|client\.timeout exceeded while awaiting headers|"
    r"timeout awaiting response headers)\b|\bdial tcp[^\n]*?: connect: connection refused\b|"
    r'\b(?:GET|HEAD)\s+"https?://[^"\n]+":\s*(?:unexpected )?EOF\s*$', re.I)
_FIELDS = {'attempt', 'image', 'stage', 'timeout_seconds', 'started_at_unix',
           'finished_at_unix', 'status', 'returncode'}
_FAILED = {'transient_error', 'permanent_error'}


def _failure_status(stderr):
    diagnostic = stderr.decode('utf-8', errors='replace')
    codes = {int(a or b) for a, b in _HTTP_STATUS.findall(diagnostic)}
    if _PERMANENT.search(diagnostic) or any(400 <= code < 500 and code != 429 for code in codes):
        return 'permanent_error'
    if any(code == 429 or 500 <= code < 600 for code in codes) or _TRANSIENT.search(diagnostic):
        return 'transient_error'
    return 'permanent_error'


def _epoch(value):
    return (type(value) is int or type(value) is float and math.isfinite(value)) and value >= 0


def _validate(record, image, index):
    if (not isinstance(record, dict) or set(record) != _FIELDS or record['image'] != image
            or record['stage'] != 'image_pull' or type(record['attempt']) is not int
            or record['attempt'] != index or type(record['timeout_seconds']) is not int
            or record['timeout_seconds'] < 1 or not _epoch(record['started_at_unix'])
            or not isinstance(record['status'], str)):
        raise ValueError(f'invalid image-pull receipt identity or start at attempt {index}')
    status, end, code = record['status'], record['finished_at_unix'], record['returncode']
    if status == 'running':
        valid = end is None and code is None
    else:
        valid = _epoch(end) and end >= record['started_at_unix'] and (
            (status == 'succeeded' and type(code) is int and code == 0)
            or (status == 'timeout' and code is None)
            or (status in _FAILED and type(code) is int and code != 0)
            or (status == 'permanent_error' and code is None))
    if not valid:
        raise ValueError(f'inconsistent image-pull outcome at attempt {index}')


def attempts(work: Path, image: str) -> list[dict]:
    """Read a contiguous history for precisely this image. An interrupted pull stays running."""
    if not isinstance(image, str) or not _IMAGE.fullmatch(image):
        raise ValueError('expected pinned official SWE-Pro image digest')
    folder = work / 'image-pull'
    if folder.is_symlink() or (folder.exists() and not folder.is_dir()):
        raise ValueError('invalid image-pull directory')
    count = sum(1 for _ in folder.glob('attempt-*'))
    history = []
    for index in range(1, count + 1):
        path = folder / f'attempt-{index:03d}.json'
        if path.is_symlink() or not path.is_file():
            raise ValueError(f'invalid image-pull sequence at attempt {index}')
        record = json.loads(path.read_bytes())
        _validate(record, image, index)
        if record['status'] == 'running' and index < count:
            raise ValueError(f'unfinished image pull precedes attempt {index + 1}')
        history.append(record)
    return history


def pull(work: Path, image: str, timeout: int = DEFAULT_PULL_TIMEOUT) -> dict:
    if type(timeout) is not int or timeout < 1:
        raise ValueError('image pull timeout must be a positive integer')
    if not isinstance(image, str) or not _IMAGE.fullmatch(image):
        raise ValueError('expected pinned official SWE-Pro image digest')
    folder = work / 'image-pull'
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    if folder.is_symlink():
        raise ValueError('invalid image-pull directory')
    with (folder / '.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        history = attempts(work, image)
        if history and history[-1]['status'] == 'running':
            raise ValueError('previous image pull lacks a terminal receipt')
        index = len(history) + 1
        path = folder / f'attempt-{index:03d}.json'
        record = dict(attempt=index, image=image, stage='image_pull', timeout_seconds=timeout,
                      started_at_unix=time.time(), finished_at_unix=None, status='running', returncode=None)
        atomic_json(path, record)
        try:
            result = subprocess.run(['docker', 'pull', '--platform', 'linux/amd64', image],
                                    stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, timeout=timeout)
        except subprocess.TimeoutExpired:
            record['status'] = 'timeout'
        except OSError:
            record['status'] = 'permanent_error'
        else:
            record['returncode'] = result.returncode
            record['status'] = 'succeeded' if result.returncode == 0 else _failure_status(result.stderr)
        record['finished_at_unix'] = time.time()
        atomic_json(path, record)
        return record
