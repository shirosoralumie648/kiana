#!/usr/bin/env python3
"""Verify and run every non-ignored runtime_metrics library test."""
import json
import subprocess
import sys

prefix = 'session_telemetry::runtime_metrics::'
args = ['--locked', '-p', 'kiana-agent-core', '--lib', '-E',
        f'package(=kiana-agent-core) & kind(lib) & test({prefix})', '--profile', 'ci']
result = subprocess.run(['cargo', 'nextest', 'list', *args, '--message-format', 'json'],
                        capture_output=True, text=True, encoding='utf-8', errors='replace')
if result.returncode:
    print('LIST FAILED:', result.stderr, flush=True)
    sys.exit(1)
try:
    report = json.loads(result.stdout)
    all_module = {(suite, name, info['ignored'])
                  for suite, data in report['rust-suites'].items()
                  for name, info in data.get('testcases', {}).items()
                  if name.startswith(prefix)}
    selected = [(suite, name, info['ignored'])
                for suite, data in report['rust-suites'].items()
                for name, info in data.get('testcases', {}).items()
                if info['filter-match']['status'] == 'matches']
except (ValueError, KeyError) as error:
    sys.exit(f'INVALID LIST: {error}')
print('SELECTED:', selected, flush=True)
if not selected or set(selected) != all_module or any(suite != 'kiana-agent-core' or not name.startswith(prefix) or ignored
                       for suite, name, ignored in selected):
    sys.exit('Module selection is empty, unexpected, or ignored')
result = subprocess.run(['cargo', 'nextest', 'run', *args, '--test-threads', '1',
                         '--retries', '0', '--no-fail-fast', '--no-tests', 'fail',
                         '--success-output', 'immediate', '--failure-output', 'immediate'])
print('MODULE EXIT:', result.returncode, flush=True)
sys.exit(result.returncode)
