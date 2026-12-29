#!/usr/bin/env python3
"""Temporary fail-closed issue 1139/1126 diagnostic; no model service."""
import json
import os
import re
import subprocess
from pathlib import Path

base = subprocess.check_output(['git', 'rev-parse', 'HEAD^'], text=True).strip()
if base != os.environ['EXPECTED_BASE']:
    raise SystemExit('BASE MISMATCH')
changed = set(subprocess.check_output(['git', 'diff', '--name-only', base, 'HEAD'], text=True).splitlines())
expected_changes = {'.github/diagnostics/regci1139.json', '.github/diagnostics/regci1139-extra.json', '.github/diagnostics/regci1139.py', '.github/workflows/diagnose-regci1139.yml'}
if changed != expected_changes:
    raise SystemExit('DIAGNOSTIC TREE MISMATCH')
print(f'BASE {base}', flush=True)


def runnable(case):
    return (case.get("disposition") == "run"
            and case.get("status") != "candidate; not run")


def parser_fixture_self_check():
    fixtures = [
        ("Summary [0.123s] 1 test run: 1 passed, 0 skipped", 0, True),
        ("Summary [1s] 3 tests run: 3 passed, 0 skipped", 0, True),
        ("warning only", 0, False),
        ("Summary [1s] 0 tests run: 0 passed, 0 skipped", 0, False),
    ]
    for output, code, expected in fixtures:
        summary = re.search(r"\b(\d+) tests? run:", output)
        hit = bool(summary and int(summary.group(1)) > 0)
        passed = bool(re.search(r"\b\d+ passed\b", output))
        assert (code == 0 and hit and passed) is expected

    # A census candidate can be eligible in principle while still explicitly
    # marked as not run.  That marker must not turn into a selected-test
    # failure; it remains an overall fail-closed result below.
    assert not runnable({"disposition": "unverified"})
    assert not runnable({"disposition": "run", "status": "candidate; not run"})
    assert runnable({"disposition": "run"})
parser_fixture_self_check()
cases = json.loads(Path('.github/diagnostics/regci1139.json').read_text())
assert len(cases) == 114 and len({case['id'] for case in cases}) == 114
extra = json.loads(Path('.github/diagnostics/regci1139-extra.json').read_text())
assert len(extra) == 3 and len({case['id'] for case in extra}) == 3
for case in cases:
    status = "eligible-not-yet-run" if case["disposition"] == "run" else case["disposition"]
    print(f'CENSUS {case["id"]} {case["issue_name"]}: {status}; {case["reason"]}', flush=True)
for case in extra:
    print(f'EXTRA {case["id"]} {case["issue_name"]}: eligible-not-yet-run; {case["reason"]}', flush=True)
failed = False
for case in cases + extra:
    ident, name = case['id'], case['name']
    if not runnable(case):
        disposition = case.get('disposition', 'missing-disposition')
        status = case.get('status')
        marker = status or disposition
        print(f'{ident} {case["issue_name"]}: NOT RUN exit=not-run hit=0 ({marker}; {case["reason"]})', flush=True)
        failed = True
        continue
    package, target = case['package'], case['target']
    args = ['-p', package] + (['--test', target] if target else ['--lib'])
    expression = f'test(={name})'
    cmd = ['cargo', 'nextest']
    try:
        listed = subprocess.run(cmd + ['list', '--locked', *args, '-E', expression,
                                       '--profile', 'ci', '--message-format', 'json'],
                                capture_output=True, text=True, timeout=900)
    except subprocess.TimeoutExpired:
        print(f'{ident} {case["issue_name"]}: LIST TIMEOUT exit=timeout hit=0', flush=True)
        failed = True
        continue
    selected = []
    if listed.returncode == 0:
        try:
            suites = json.loads(listed.stdout)['rust-suites']
            selected = [(suite_id, test_name) for suite_id, suite in suites.items()
                        for test_name, info in suite.get('testcases', {}).items()
                        if info['filter-match']['status'] == 'matches']
        except (ValueError, KeyError, TypeError):
            pass
    expected = [(f'{package}::{target}' if target else package, name)]
    if selected != expected:
        compile_error = re.search(r'error\[(E[0-9]{4})\]', listed.stderr)
        compile_location = re.search(r'((?:crates|tests|src)/[A-Za-z0-9_./-]+\.rs:[0-9]+(?::[0-9]+)?)', listed.stderr)
        cause = compile_error.group(1) if compile_error else 'selection_or_build'
        location = compile_location.group(1) if compile_location else 'unavailable'
        print(f'{ident} {case["issue_name"]}: LIST FAIL target={package}::{target or "lib"} name={name} exit={listed.returncode} hit=0 selected={selected} location={location} cause={cause}', flush=True)
        failed = True
        continue
    try:
        result = subprocess.run(cmd + ['run', '--locked', *args, '-E', expression,
                                '--profile', 'ci', '--retries', '0', '--no-tests', 'fail',
                                '--status-level', 'pass'], capture_output=True,
                                text=True, timeout=300)
    except subprocess.TimeoutExpired:
        print(f'{ident} {name}: TIMEOUT exit=timeout hit=unknown', flush=True)
        failed = True
        continue
    output = result.stdout + '\n' + result.stderr
    # nextest summary proves a test ran; an ignored/filtered-only result is not a pass.
    summary = re.search(r'\b(\d+) tests? run:', output)
    hit = bool(summary and int(summary.group(1)) > 0)
    passed = bool(re.search(r'\b\d+ passed\b', output))
    ok = result.returncode == 0 and hit and passed
    location = re.search(r'((?:crates|tests|src)/[A-Za-z0-9_./-]+\.rs:[0-9]+(?::[0-9]+)?)', output)
    cause = 'none' if ok else ('assertion' if 'assertion' in output else 'panic' if 'panicked at' in output else 'test_failure_or_no_execution')
    print(f'{ident} {case["issue_name"]}: {"PASS" if ok else "FAIL"} target={package}::{target or "lib"} name={name} exit={result.returncode} hit={int(hit)} location={location.group(1) if location else "unavailable"} cause={cause}', flush=True)
    failed |= not ok
if failed:
    raise SystemExit(1)
