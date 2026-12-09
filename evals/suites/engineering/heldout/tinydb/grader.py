"""Public-API black-box tests for a TinyDB changeset candidate, runnable from stdin."""
import argparse
import importlib
import json
import multiprocessing as mp
from pathlib import Path
import signal
import sys
import tempfile
import time


def put(table, doc_id, expected, document):
    return dict(op='put', table=table, doc_id=doc_id, expected=expected, document=document)


def delete(table, doc_id, expected):
    return dict(op='delete', table=table, doc_id=doc_id, expected=expected)


def equal(actual, expected):
    if actual != expected:
        raise AssertionError(f'expected {str(expected)[:200]}, received {str(actual)[:200]}')


def rejected(error, operation, *args):
    try:
        operation(*args)
    except error:
        return
    raise AssertionError(f'expected {error.__name__}')


def legacy(db, api, path):
    from tinydb.table import Document

    with db(path) as client:
        client.table('books').insert(Document({'title': 'old', 'retired': True}, doc_id=17))
        client.insert(Document({'nested': {'notes': []}}, doc_id=4))
    equal(api.current_version(path, 'books', 17), 0)
    receipt = api.apply_changeset(path, 'migration', [
        put('books', 17, 0, {'title': '新'}), put('shelves', 17, 0, {'capacity': 8})])
    equal(receipt, {'id':'migration', 'versions':[1, 1]})
    with db(path) as client:
        book = client.table('books').get(doc_id=17)
        equal((book.doc_id, dict(book)), (17, {'title': '新'}))
        equal(client.table('shelves').get(doc_id=17), {'capacity':8})
        equal(client.get(doc_id=4), {'nested':{'notes':[]}})
        new = client.table('books').insert({'title':'ordinary'})
        if new == 17:
            raise AssertionError('ordinary insert reused an existing ID')
        client.table('books').update({'edition':2}, doc_ids=[new])
        equal(client.table('books').get(doc_id=new)['edition'], 2)
        client.table('books').remove(doc_ids=[new])
    equal(api.current_version(path, 'books', 17), 1)
    with db(path) as client:
        equal(client.table('books').get(doc_id=new), None)


def replay_and_scope(db, api, path):
    ops = [put('one', 7, 0, {'nested':{'x':1, 'y':2}}), put('two', 7, 0, {'v':'two'})]
    first = api.apply_changeset(path, '重放', ops)
    api.apply_changeset(str(path), 'later', [put('one', 7, 1, {'value':False})])
    reordered = [dict(reversed(list(x.items()))) for x in ops]
    reordered[0]['document'] = {'nested':{'y':2,'x':1}}
    equal(api.apply_changeset(str(path), '重放', reordered), first)
    rejected(api.ConflictError, api.apply_changeset, path, '重放', list(reversed(ops)))
    rejected(api.ConflictError, api.apply_changeset, path, '重放', [put('two', 7, 1, {})])
    equal(api.current_version(path,'one',7), 2)
    with db(path) as client:
        equal(client.table('one').get(doc_id=7), {'value': False})
    another = path.with_name('another.json')
    equal(api.apply_changeset(another, '重放', [put('other', 7, 0, {'k':5})])['versions'], [1])


def rollback_and_tombstone(db, api, path):
    api.apply_changeset(path, 'start', [put('ledger', 2, 0, {'amount':7})])
    rejected(api.ConflictError, api.apply_changeset, path, 'try', [
        put('ledger', 9, 0, {'balance':9}), delete('absent', 2, 0)])
    equal(api.current_version(path,'ledger',9), 0)
    with db(path) as client:
        equal(client.table('ledger').get(doc_id=9), None)
    api.apply_changeset(path, 'try', [delete('ledger', 2, 1)])
    equal(api.current_version(path, 'ledger', 2), 2)
    rejected(api.ConflictError, api.apply_changeset, path, 'revive', [put('ledger', 2, 0, {'v':4})])
    equal(api.apply_changeset(path, 'revive', [put('ledger',2,2,{'v':4})])['versions'], [3])
    rejected(api.ConflictError, api.apply_changeset, path, 'stale', [
        put('ledger',2,3,{'v':'bad'}), put('other',1,3,{'v':'bad'})])
    with db(path) as client:
        equal(client.table('ledger').get(doc_id=2), {'v':4})


def invalid_batch(db, api, path):
    valid = put('t',1,0,{'v':1})
    invalid = [dict(valid, table=''), dict(valid, table='__tinydb_changesets__'),
               dict(valid, doc_id=True), dict(valid, doc_id=0), dict(valid, expected=False),
               dict(valid, expected=-1), dict(valid, document=[1]), dict(valid, op='patch'),
               dict(valid, op='delete'), {'table':'t','doc_id':3,'op':'put','expected':0}]
    for i, op in enumerate(invalid):
        rejected(ValueError, api.apply_changeset, path, f'bad-{i}', [put('keep',11,0,{}), op])
    rejected(ValueError, api.apply_changeset, path, '', [valid])
    rejected(ValueError, api.apply_changeset, path, 'empty', [])
    rejected(ValueError, api.apply_changeset, path, 'twice', [valid, dict(valid,expected=1)])
    with db(path) as client:
        equal(client.table('keep').all(), [])
        equal(client.table('t').all(), [])


def submit(path, key, ops, wait, pipe):
    import tinydb.changesets as api
    try:
        if wait is not None and not wait.wait(timeout=12):
            raise RuntimeError('worker gate timed out')
        value = ('ok', api.apply_changeset(path,key,ops))
    except api.ConflictError:
        value = ('conflict', key)
    except BaseException as exc:
        value = ('error', repr(exc))
    pipe.send(value)
    pipe.close()


def concurrent(db, api, path):
    ctx = mp.get_context('fork')
    for mode in ['same-key','race','disjoint']:
        gate = ctx.Event()
        workers = []
        for n in range(6):
            key = mode if mode=='same-key' else f'{mode}-{n}'
            id_ = n+1 if mode=='disjoint' else 1
            doc = {'n':0 if mode=='same-key' else n}
            pipe, tx = ctx.Pipe(duplex=False)
            proc = ctx.Process(target=submit,args=(path,key,[put(mode,id_,0,doc)],gate,tx))
            proc.start()
            tx.close()
            workers.append((proc, pipe))
        gate.set()
        try:
            values = []
            for proc, pipe in workers:
                proc.join(12)
                if proc.exitcode != 0 or not pipe.poll():
                    raise AssertionError('concurrent change did not complete')
                values.append(pipe.recv())
            equal(sorted(v[0] for v in values),
                  sorted(['ok']*6 if mode!='race' else ['ok']+['conflict']*5))
            if mode=='same-key':
                equal([v[1]['versions'] for v in values], [[1]]*6)
            with db(path) as client:
                equal(len(client.table(mode)), 6 if mode=='disjoint' else 1)
            equal(api.current_version(path,mode,1), 1)
        finally:
            for proc, pipe in workers:
                if proc.is_alive():
                    proc.kill()
                proc.join(2)
                pipe.close()


def crash_writer(path, operations, marker):
    import tinydb.changesets as api
    marker.set()
    api.apply_changeset(path,'interrupted',operations)
    # Simulate a worker which committed but hasn't acknowledged the reply.
    time.sleep(20)


def interrupt_and_recover(db, api, path):
    ctx = mp.get_context('fork')
    # Size the write so termination can land during serialized publication.
    payload = 'unicode/data/' * 6000
    ops = [put('a' if i % 2 else 'b', i+1, 0, {'data':payload,'id':i}) for i in range(96)]
    marker = ctx.Event()
    process = ctx.Process(target=crash_writer,args=(path,ops,marker))
    process.start()
    try:
        if not marker.wait(5):
            raise AssertionError('worker never started')
        time.sleep(0.012)
    finally:
        process.kill()
        process.join(5)
    with db(path) as client:
        lengths = (len(client.table('a')), len(client.table('b')))
    if lengths not in ((0,0),(48,48)):
        raise AssertionError(f'partial commit survived restart: {lengths}')
    expected = {'id':'interrupted', 'versions':[1]*len(ops)}
    equal(api.apply_changeset(path,'interrupted',ops),expected)
    equal(api.apply_changeset(path,'interrupted',ops),expected)
    with db(path) as client:
        for row in ops:
            equal(client.table(row['table']).get(doc_id=row['doc_id']),row['document'])


CHECKS = [legacy,replay_and_scope,rollback_and_tombstone,invalid_batch,concurrent,interrupt_and_recover]


def grade(workspace):
    sys.path.insert(0,str(workspace.resolve()))
    checks = []
    for check in CHECKS:
        failure = None
        with tempfile.TemporaryDirectory() as tmp:
            try:
                # A bad candidate lock or hung child cannot stall the whole suite.
                def timeout(*_args):
                    raise TimeoutError('check timed out')
                signal.signal(signal.SIGALRM,timeout)
                signal.alarm(30)
                db = importlib.import_module('tinydb').TinyDB
                api = importlib.import_module('tinydb.changesets')
                check(db,api,Path(tmp)/'catalog.json')
            except Exception as exc:
                failure = type(exc).__name__+': '+str(exc)[:400]
            finally:
                signal.alarm(0)
        checks.append({'id':check.__name__,'passed':failure is None,'failure':failure})
    return {'passed':all(c['passed'] for c in checks), 'checks':checks}


if __name__=='__main__':
    parser=argparse.ArgumentParser()
    parser.add_argument('--workspace',type=Path,required=True)
    result=grade(parser.parse_args().workspace)
    print(json.dumps(result,ensure_ascii=False))
    raise SystemExit(0 if result['passed'] else 1)
