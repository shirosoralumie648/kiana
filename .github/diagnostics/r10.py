#!/usr/bin/env python3
"""One-shot exact selections; retain failures and selection misses independently."""
import json
import subprocess
import sys

windows = sys.argv[1:] == ['windows']
diagnostic = sys.argv[1:] == ['diagnostic']
if windows:
    cases = [('kiana-tools::suite_files', 'write::success_text_reports_the_path_relative_to_the_project_root'),
             ('kiana-tools::suite_shell', 'shell_persist_cwd::workdir_accepts_absolute_path_and_does_not_update_persisted_cwd')]
else:
    with open('.github/diagnostics/r10-cases.txt', encoding='utf-8') as stream:
        cases = [tuple(line.split()) for line in stream if line.strip()]
if diagnostic:
    wanted = {'skill_lookup::skill_file_change_mid_session_reminds_once_on_the_next_turn',
              'sdk_stream_options::changes_search_stays_disabled_across_session_requests',
              'rpc_side::rpc_side_open_prompt_and_close_leave_the_main_session_untouched',
              'rpc_side::rpc_side_bring_back_adds_one_conclusion_message_to_the_main_session',
              'work_checkpoint_isolation::work_checkpoint_isolates_compaction_between_works'}
    cases = [(suite, name) for suite, name in cases if name in wanted]
    if len(cases) != 5:
        sys.exit(f'Diagnostic selection expected 5, got {len(cases)}')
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
