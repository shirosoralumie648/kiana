"""Replayable, per-document compare-and-set batches for local JSONStorage files."""

from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import stat
import tempfile

_METADATA = '__tinydb_changesets__'


class ConflictError(Exception):
    """The requested changeset conflicts with a prior committed write."""


def _target(table, doc_id):
    if not isinstance(table, str) or not table or table == _METADATA:
        raise ValueError('invalid table')
    if type(doc_id) is not int or doc_id < 1:
        raise ValueError('invalid document ID')


def _validate(change_id, ops):
    if not isinstance(change_id, str) or not change_id or not isinstance(ops, list) or not ops:
        raise ValueError('changeset must have an ID and at least one operation')
    seen = set()
    for op in ops:
        if not isinstance(op, dict) or not {'op', 'table', 'doc_id', 'expected'} <= op.keys():
            raise ValueError('incomplete operation')
        _target(op['table'], op['doc_id'])
        if type(op['expected']) is not int or op['expected'] < 0:
            raise ValueError('invalid expected version')
        if op['op'] == 'put':
            if not isinstance(op.get('document'), dict):
                raise ValueError('put requires a document')
        elif op['op'] != 'delete' or 'document' in op:
            raise ValueError('invalid operation')
        key = (op['table'], op['doc_id'])
        if key in seen:
            raise ValueError('duplicate target')
        seen.add(key)
    try:
        encoded = json.dumps(ops, ensure_ascii=True, sort_keys=True, allow_nan=False, separators=(',', ':'))
    except (TypeError, ValueError) as exc:
        raise ValueError('operations must be JSON serializable') from exc
    return hashlib.sha256(encoded.encode()).hexdigest()


@contextmanager
def _locked(path):
    with path.with_name(path.name + '.changeset-lock').open('a+b') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        try:
            data = path.read_bytes()
        except FileNotFoundError:
            data = b''
        yield json.loads(data) if data else {}


def _metadata(db):
    metadata = db.setdefault(_METADATA, {'1': {'schema': 1, 'ids': {}, 'versions': {}}})
    row = metadata.get('1', {})
    if row.get('schema') != 1 or 'ids' not in row or 'versions' not in row:
        raise ValueError('changeset metadata name already in use')
    return row


def _commit(path, state):
    # A stable sibling locks all writers while the data inode itself changes.
    with tempfile.NamedTemporaryFile(mode='w', encoding='utf-8', dir=path.parent, delete=False) as out:
        pending = Path(out.name)
        try:
            if path.exists():
                os.fchmod(out.fileno(), stat.S_IMODE(path.stat().st_mode))
            json.dump(state, out, separators=(',', ':'), allow_nan=False)
            out.flush()
            os.fsync(out.fileno())
            os.replace(pending, path)
            fd = os.open(str(path.parent), os.O_RDONLY | os.O_DIRECTORY)
            try:
                os.fsync(fd)
            finally:
                os.close(fd)
        finally:
            pending.unlink(missing_ok=True)


def current_version(path, table, doc_id):
    _target(table, doc_id)
    with _locked(Path(path)) as db:
        return _metadata(db)['versions'].get(table, {}).get(str(doc_id), 0)


def apply_changeset(path, change_id, operations):
    digest = _validate(change_id, operations)
    path = Path(path)
    with _locked(path) as db:
        meta = _metadata(db)
        previous = meta['ids'].get(change_id)
        if previous is not None:
            if previous['digest'] != digest:
                raise ConflictError('change ID already used')
            return previous['receipt']
        advanced = []
        for op in operations:
            key, table = str(op['doc_id']), op['table']
            versions = meta['versions'].setdefault(table, {})
            current = versions.get(key, 0)
            target = db.setdefault(table, {})
            if current != op['expected'] or (op['op'] == 'delete' and key not in target):
                raise ConflictError('stale version or missing document')
            if op['op'] == 'delete':
                del target[key]
            else:
                target[key] = op['document']
            versions[key] = current + 1
            advanced.append(current + 1)
        receipt = {'id': change_id, 'versions': advanced}
        meta['ids'][change_id] = {'digest': digest, 'receipt': receipt}
        _commit(path, db)
        return receipt
