from tinydb import TinyDB
from tinydb.changesets import ConflictError, apply_changeset, current_version


def test_replay_after_next_update(tmp_path):
    path = tmp_path / 'catalog.json'
    p = {'op': 'put', 'expected': 0, 'table': 'books', 'doc_id': 3, 'document': {'n':1}}
    first = apply_changeset(path, 'a', [p])
    apply_changeset(path, 'b', [dict(p, expected=1, document={'n':5})])
    assert apply_changeset(path, 'a', [p]) == first
    assert current_version(path, 'books', 3) == 2
    with TinyDB(path) as db:
        assert db.table('books').get(doc_id=3) == {'n':5}


def test_cross_table_stale_rejection(tmp_path):
    path = tmp_path / 'catalog.json'
    p = {'op': 'put', 'expected': 0, 'table': 'books', 'doc_id': 3, 'document': {'n':1}}
    try:
        apply_changeset(path, 'stale', [p, dict(p, table='shelves', expected=1)])
    except ConflictError:
        pass
    else:
        raise AssertionError('stale version accepted')
    assert current_version(path, 'books', 3) == 0
    assert apply_changeset(path, 'stale', [p])['versions'] == [1]
