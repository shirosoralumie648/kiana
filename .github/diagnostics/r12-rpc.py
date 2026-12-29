#!/usr/bin/env python3
"""One-shot exact selections; retain failures and selection misses independently."""
import json
import subprocess
import sys

with open('.github/diagnostics/r12-rpc-cases.txt', encoding='utf-8') as stream:
    cases = [tuple(line.split()) for line in stream if line.strip()]
if len(sys.argv) == 2:
    cases = [(suite, name) for suite, name in cases if name == sys.argv[1]]
    if len(cases) != 1:
        sys.exit(f'Expected exactly one diagnostic case, got {len(cases)}')
elif len(sys.argv) != 1:
    sys.exit('Expected zero or one exact case name')
failed = []
for suite, name in cases:
    package, *binary = suite.split('::')
    target = ['--test', binary[0]] if binary else ['--lib']
    expression = f'package(={package}) & ' + (f'binary(={binary[0]})' if binary else 'kind(lib)') + f' & test(={name})'
    common = ['cargo', 'nextest']
    args = ['--locked', '-p', package, *target, '-E', expression, '--profile', 'ci']
    print(f'CASE {suite} {name}', flush=True)
    result = subprocess.run([*common, 'list', *args, '--message-format', 'json'], capture_output=True, text=True, encoding='utf-8', errors='replace')
    if result.returncode:
        print('LIST FAILED', result.stderr, flush=True)
        failed.append((suite, name, 'list failed'))
        continue
    try:
        report = json.loads(result.stdout)
        selected = {(key, test, info['ignored']) for key, value in report['rust-suites'].items()
                    for test, info in value.get('testcases', {}).items()
                    if info['filter-match']['status'] == 'matches'}
    except (ValueError, KeyError) as error:
        print('INVALID LIST', error, flush=True)
        failed.append((suite, name, 'invalid list'))
        continue
    if selected != {(suite, name, False)}:
        print(f'SELECTION MISMATCH: {selected}', flush=True)
        failed.append((suite, name, 'selection mismatch'))
        continue
    result = subprocess.run([*common, 'run', *args, '--test-threads', '1', '--retries', '0', '--no-tests', 'fail', '--success-output', 'immediate', '--failure-output', 'immediate'])
    print(f'CASE EXIT {suite} {name}: {result.returncode}', flush=True)
    if result.returncode:
        failed.append((suite, name, f'run exit {result.returncode}'))
print(f'FAILURES OR MISSES: {failed}', flush=True)
sys.exit(bool(failed))
