"""External Click batch acceptance. All calls enter the candidate through public APIs."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import uuid


APP = '''import os
from pathlib import Path
import time
import click

@click.group()
@click.option('--site', default='primary')
@click.pass_context
def app(ctx, site):
    ctx.obj = site

@app.group()
def items():
    pass

@items.command()
@click.argument('name')
@click.option('--times', type=click.IntRange(1, 4), default=1)
@click.option('--tag', multiple=True)
@click.pass_obj
def put(site, name, times, tag):
    with open(os.environ['CALL_LOG'], 'a', encoding='utf8') as log:
        print(name, file=log)
    click.echo((site + '|' + name + '|' + ','.join(tag)) * times)
    click.echo('count=' + str(times), err=True)

@app.command()
def fail():
    click.echo('before failure')
    raise click.ClickException('bad item')

@app.command()
def wait():
    flag = Path(os.environ['WAIT_FLAG'])
    if not flag.exists():
        flag.write_text('entered')
        time.sleep(90)
    click.echo('resumed')
'''

SDK = '''import importlib, json, sys
import click.batch as batch
try:
    if sys.argv[1] == 'replay':
        result = batch.replay_batch(sys.argv[2])
    else:
        fixture = importlib.import_module('fixture_app')
        result = batch.run_batch(fixture.app, json.loads(open(sys.argv[3], encoding='utf8').read()),
                                 sys.argv[2], limit=json.loads(sys.argv[4]))
except batch.BatchError as error:
    print(str(error), file=sys.stderr)
    sys.exit(2)
print(json.dumps(result))
sys.exit(int(any(r['exit_code'] for r in result['results'])))
'''


def check(condition, detail):
    if not condition:
        raise ValueError(detail)


class Case:
    def __init__(self, workspace, folder):
        self.folder = folder
        (folder / 'fixture_app.py').write_text(APP, encoding='utf8')
        self.state = folder / 'state'
        self.manifest = folder / 'batch.json'
        self.log = folder / 'calls.txt'
        self.marker = folder / 'callback.entered'
        self.env = dict(os.environ, PYTHONPATH=os.pathsep.join([str(workspace / 'src'), str(folder)]),
                        PYTHONDONTWRITEBYTECODE='1', PYTHONNOUSERSITE='1', PYTHONIOENCODING='utf8',
                        CALL_LOG=str(self.log), WAIT_FLAG=str(self.marker))

    def write(self, *entries):
        self.manifest.write_text(json.dumps({'version': 1, 'commands': list(entries)}), encoding='utf8')

    def argv(self, api='cli', action='run', limit=None):
        if api == 'sdk':
            return [sys.executable, '-B', '-c', SDK, action, str(self.state), str(self.manifest), json.dumps(limit)]
        args = [sys.executable, '-B', '-m', 'click.batch', action, '--state', str(self.state)]
        if action == 'run':
            args += ['--manifest', str(self.manifest), '--app', 'fixture_app:app']
        if limit is not None:
            args += ['--limit', str(limit)]
        return args

    def call(self, api='cli', action='run', limit=None, code=0, timeout=7):
        result = subprocess.run(self.argv(api, action, limit), cwd=self.folder, env=self.env, timeout=timeout,
                                capture_output=True, encoding='utf8')
        check(result.returncode == code, f'{api} {action} expected {code}, got {result.returncode}: {result.stderr[-180:]}')
        if code == 2:
            check(not result.stdout and bool(result.stderr.strip()), 'protocol error streams')
            return None
        check(not result.stderr, 'command stderr escaped the report')
        return json.loads(result.stdout)


def entry(key, *args):
    return {'id': key, 'argv': list(args)}


def record(key, exit_code=0, stdout='', stderr=''):
    return {'id': key, 'exit_code': exit_code, 'stdout': stdout, 'stderr': stderr}


def report(total, *rows):
    return {'version': 1, 'total': total, 'pending': total-len(rows), 'results': list(rows)}


def dispatch(case):
    label = '甲 + ' + uuid.uuid4().hex[:7]
    case.write(entry('z', '--site', 'β', 'items', 'put', '--times', '2', '--tag', 'red', '--tag', 'blue', label),
               entry('a', 'fail'), entry('m', 'items', 'put', 'next'))
    expected = report(3, record('z', stdout=('β|' + label + '|red,blue') * 2 + '\n', stderr='count=2\n'),
                      record('a', 1, 'before failure\n', 'Error: bad item\n'),
                      record('m', stdout='primary|next|\n', stderr='count=1\n'))
    check(case.call('sdk', code=1) == expected, 'SDK nested context, typed options, or failure isolation')
    check(case.call(action='replay', code=1) == expected, 'CLI replay differs from SDK run')
    check(case.log.read_text().splitlines() == [label, 'next'], 'callback order/count')
    normal = subprocess.run([sys.executable, '-B', '-c', 'from fixture_app import app; app()', '--site',
                             'native', 'items', 'put', 'normal'], cwd=case.folder, env=case.env,
                            timeout=5, capture_output=True, encoding='utf8')
    check(normal.returncode == 0 and normal.stdout == 'native|normal|\n' and normal.stderr == 'count=1\n',
          'existing Click command no longer works at its ordinary entry point')


def incremental(case):
    case.write(entry('1', 'items', 'put', 'first'), entry('2', 'items', 'put', '--times', '-1', 'skipped'),
               entry('3', 'items', 'put', 'last'))
    check(case.call(limit=0) == report(3) and not case.log.exists(), 'zero limit ran work')
    check(case.call('sdk', limit=1) == report(3, record('1', stdout='primary|first|\n', stderr='count=1\n')),
          'SDK resume did not execute exactly one new entry')
    partial = case.call(limit=1, code=1)
    check(partial['pending'] == 1 and [r['id'] for r in partial['results']] == ['1', '2'], 'resume limit or order')
    failed = partial['results'][1]
    check(failed['exit_code'] == 2 and not failed['stdout'] and '--times' in failed['stderr'], 'Click usage failure')
    full = case.call('sdk', code=1)
    check(full == report(3, *partial['results'], record('3', stdout='primary|last|\n', stderr='count=1\n')),
          'CLI to SDK prefix mismatch')
    case.manifest.unlink()
    (case.folder / 'fixture_app.py').unlink()
    check(case.call('cli', 'replay', code=1) == full and case.call('sdk', 'replay', code=1) == full,
          'replay requires application or changed output')
    check(case.log.read_text().splitlines() == ['first', 'last'], 'retried a recorded entry')


def validation(case):
    old = entry('z', 'items', 'put', 'keep')
    pending = entry('a', 'items', 'put', 'later')
    case.write(old, pending)
    original = case.call(limit=1)
    for manifest in (
        {'version': 1, 'commands': [pending, old]},
        {'version': 1, 'commands': [old, entry('a', 'items', 'put', 'other')]},
        {'version': 1, 'commands': [old]},
    ):
        case.manifest.write_text(json.dumps(manifest))
        case.call('sdk', code=2)
        check(case.call(action='replay') == original, 'conflict changed persisted prefix')
    # Reordered object keys and formatting encode the same protocol object.
    case.manifest.write_text(json.dumps({'commands': [{'argv': i['argv'], 'id': i['id']} for i in [old, pending]],
                                         'version': 1}, indent=4))
    check(case.call()['pending'] == 0, 'semantic identity used raw JSON bytes')
    case.state = case.folder / 'new'
    for bad in ([old, old], [old, {'id': 'x', 'argv': 'items put foo'}], [old, entry('', 'fail')], [old, entry('b', 5)]):
        case.write(*bad)
        case.call('cli', code=2)
    case.write(old)
    case.call('sdk', limit=-1, code=2)
    case.call('sdk', limit=True, code=2)
    for envelope in ({'version': True, 'commands': [old]}, {'version': 2, 'commands': [old]},
                     {'version': 1, 'commands': [old], 'other': 1}):
        case.manifest.write_text(json.dumps(envelope))
        case.call('cli', code=2)
    check(case.log.read_text().splitlines() == ['keep', 'later'], 'invalid manifest or limit invoked callbacks')
    case.write()
    check(case.call() == report(0), 'valid empty manifest rejected')
    (case.folder / 'fixture_app.py').write_text('raise RuntimeError("cannot initialize fixture")')
    case.call('cli', code=2)
    check(case.call(action='replay') == report(0), 'failed app load corrupted saved state')


def crash_recovery(case):
    case.write(entry('one', 'items', 'put', 'committed'), entry('two', 'wait'), entry('three', 'items', 'put', 'tail'))
    worker = subprocess.Popen(case.argv('sdk'), cwd=case.folder, env=case.env, stdout=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + 5
        while not case.marker.is_file():
            check(worker.poll() is None and time.monotonic() < deadline, 'writer did not reach the second callback')
            time.sleep(0.01)
        prefix = report(3, record('one', stdout='primary|committed|\n', stderr='count=1\n'))
        check(case.call(action='replay', timeout=2) == prefix, 'live reader cannot see committed prefix')
        case.call('cli', code=2, timeout=2)
    finally:
        worker.kill()
        worker.wait(timeout=3)
    completed = case.call('cli', timeout=3)
    check(completed == report(3, *prefix['results'], record('two', stdout='resumed\n'),
                              record('three', stdout='primary|tail|\n', stderr='count=1\n')),
          'crash lost prefix, skipped interrupted entry, or stranded writer lock')
    check(case.log.read_text().splitlines() == ['committed', 'tail'], 'committed entry repeated after crash')


CHECKS = [dispatch, incremental, validation, crash_recovery]


def grade(workspace):
    rows = []
    for test in CHECKS:
        with tempfile.TemporaryDirectory() as temp:
            try:
                test(Case(workspace.resolve(), Path(temp)))
                error = None
            except (OSError, ValueError, KeyError, TypeError, IndexError, subprocess.SubprocessError) as exc:
                error = str(exc)
            rows.append({'id': test.__name__, 'passed': error is None, 'failure': error})
    return {'passed': all(r['passed'] for r in rows), 'checks': rows}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--workspace', type=Path, required=True)
    result = grade(parser.parse_args().workspace)
    print(json.dumps(result, ensure_ascii=False))
    sys.exit(0 if result['passed'] else 1)
