#!/usr/bin/env python3
"""Print only validated fixed-stage, numeric trace; incomplete traces fail."""
import csv
import os
import sys
from pathlib import Path

STAGES = ['assistant_end', 'finish_boundary_end', 'finish_hook_start', 'fit_end', 'fit_start', 'mint_cache', 'mint_digest_end', 'mint_digest_start', 'mint_start', 'next_compact_end', 'next_previous_end', 'next_prompt_end', 'next_prompt_start', 'next_scope_end', 'next_skill_end', 'next_threshold_branch_end', 'next_threshold_end', 'next_turn_end', 'next_turn_start', 'persist_end', 'persist_start', 'prepare_start', 'prompt_compile_end', 'prompt_compile_start', 'prompt_loadout_start', 'request_sent', 'revision_cache', 'revision_digest_end', 'revision_digest_start', 'revision_end', 'revision_start', 'scope_gate_end', 'scoped_projection_end', 'scoped_projection_start', 'tool_end', 'tool_path_rules_start', 'tool_rules_end', 'tool_rules_start', 'tool_start', 'transform_end', 'transform_start', 'turn_end', 'turn_event_end', 'verify_cache', 'verify_digest_end', 'verify_digest_start', 'verify_end', 'verify_start']
EXPECTED = set(range(1, 6)) | {40, 80, 120} | set(range(156, 161))
path = Path(os.environ['RUNNER_TEMP']) / 'r13-perf.csv'
if not path.is_file():
    sys.exit('TRACE MISSING: no CSV produced')
seen = set()
stage_seen = set()
cache_seen = set()
rows = []
try:
    with path.open(newline='', encoding='utf-8') as stream:
        reader = csv.reader(stream)
        if next(reader) != ['step', 'stage', 'elapsed_us', 'slot', 'reused_messages', 'serialized_messages']:
            sys.exit('TRACE INVALID: header')
        for row in reader:
            if len(row) != 6 or row[1] not in STAGES:
                sys.exit('TRACE INVALID: stage or field count')
            if not row[0].isdigit() or int(row[0]) not in EXPECTED or not row[2].isdigit():
                sys.exit('TRACE INVALID: step or time')
            if row[3:] != ['', '', ''] and not all(x.isdigit() for x in row[3:]):
                sys.exit('TRACE INVALID: cache fields')
            step = int(row[0])
            seen.add(step)
            stage_seen.add(row[1])
            if row[1] in {'revision_cache', 'mint_cache', 'verify_cache'}:
                if not all(x.isdigit() for x in row[3:]):
                    sys.exit('TRACE INVALID: missing cache counts')
                cache_seen.add((step, row[1]))
            rows.append(row)
except (OSError, UnicodeError, csv.Error, StopIteration) as error:
    sys.exit(f'TRACE INVALID: {type(error).__name__}')
print('step,stage,elapsed_us,slot,reused_messages,serialized_messages', flush=True)
for row in rows:
    print(','.join(row), flush=True)
missing = sorted(EXPECTED - seen)
missing_stages = sorted(set(STAGES) - stage_seen)
missing_caches = sorted((step, stage) for step in EXPECTED
                        for stage in ('revision_cache', 'mint_cache', 'verify_cache')
                        if (step, stage) not in cache_seen)
print(f'TRACE rows={len(rows)} missing_steps={missing}', flush=True)
print(f'TRACE missing_stages={missing_stages} missing_cache_counts={missing_caches}', flush=True)
if missing or missing_stages or missing_caches:
    sys.exit('TRACE INCOMPLETE')
