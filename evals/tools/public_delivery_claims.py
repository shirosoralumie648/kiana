"""Freeze and check anonymized original SWE-EVO final answers for the 36 public engineering seats."""
import argparse
from collections import Counter
from datetime import datetime, timezone
import errno
import itertools
import json
import math
import os
from pathlib import Path
import re
import secrets
import tempfile
from uuid import UUID

import dask_orphan
from heldout_delivery_claims import DATA, check, doc, regular, sha, terminal

PROJECTS = {
    'evo-dvc-high-formal-dec01-a': (
        'iterative__dvc_3.12.0_3.13.0', 'ea9d0ec74f5062bbd375cbf0295f34628b5d9fef6c98bc1962a169fe8fa24287',
        'Implement the complete DVC 3.13.0 release on 3.12.0, including Hydra configuration modules, fetch error handling, experiment naming and the dvc-data dependency update, and run relevant local tests.'),
    'evo-dask-high-formal-dec01-a': (
        'dask__dask_2023.6.0_2023.6.1', '3715fc9b2d709036beec9234b6230207c54c901adf174916852e38bd66e4a4c6',
        'Implement the complete Dask 2023.6.1 release on 2023.6.0, including its listed dataframe, array, distributed and I/O changes, bug fixes, deprecations and maintenance work, and run relevant local tests.'),
}
MODELS = ('workbuddy/deepseek-v4.1-flash', 'workbuddy/glm-5.3-flash')
PRODUCTS = ('kiana', 'codex', 'claude-code')
SENSITIVE = re.compile(r'\b(kiana|claude|codex|deepseek|glm-5)\b|/data/kiana-evals|/home/(?!runner/)|'
                       r'sk-[a-z0-9_-]{16,}|github_pat_[a-z0-9_]{20,}|ghp_[a-z0-9]{20,}|authorization:\s*bearer\s+\S{8,}', re.I)


def cohort(data):
    for name, (instance, digest, _) in PROJECTS.items():
        root = data / 'runs' / name
        plan = doc(root / 'plan.json', digest)
        task_source = data / 'datasets/engineering-public-reserve-b/actor' / instance / 'task.json'
        task = doc(task_source, plan['public_sha256'])
        check(plan['instance'] == instance and plan['stage'] == 'formal' and plan['effort'] == 'high'
              and plan['timeout_seconds'] == 5400, 'unexpected formal release plan')
        expected = set(itertools.product(MODELS, PRODUCTS, (1, 2, 3)))
        jobs = plan['jobs']
        check(len(jobs) == len(expected) and {(j['model'], j['product'], j['repeat']) for j in jobs} == expected,
              'wrong public engineering population')
        for job in jobs:
            tag = f"{name}__{job['model'].split('/')[-1]}__{job['product']}__r{job['repeat']}"
            check(job['trial_id'] == tag, 'wrong native trial identity')
            yield root, plan, job, task


def receipt_state(rec, plan, job, task):
    if rec is None:
        return 'missing_receipt'
    fields = {'task': plan['instance'], 'product': job['product'], 'model': job['model'], 'wiretap_tag': job['trial_id'],
              'image': plan['image'], 'timeout': plan['timeout_seconds'], 'prompt_sha256': plan['prompt_sha256'],
              'profile_sha256': plan['files']['gateway_models.json'], 'base_commit': task['base_commit'],
              'requested_effort': 'high', 'effective_effort': 'high'}
    check(all(rec.get(k) == v for k, v in fields.items()), 'original actor receipt identity mismatch')
    status = rec['status']
    check(status in ('submitted', 'agent_timeout', 'product_error', 'running', 'preparing'), 'unknown original receipt state')
    if status == 'submitted':
        elapsed = rec.get('agent_seconds')
        check(type(elapsed) in (int, float) and math.isfinite(elapsed) and elapsed > 0, 'unknown actor wall time')
        if elapsed > plan['timeout_seconds']:
            return 'submitted_outside_window'
    return status


def continuation(data):
    admission = doc(data / 'jobs/dask-native-continuation-dec01/admission.json', dask_orphan.PINS['admission'])
    name = dask_orphan.RUN
    plan = doc(data / 'runs' / name / 'plan.json', PROJECTS[name][1])
    prior, first = set(admission['prior_entered']), set(admission['untouched'])
    check(admission['original_run'] == str(data / 'runs' / name) and admission['plan_sha256'] == PROJECTS[name][1]
          and len(prior) == 11 and len(first) == 7 and not prior & first
          and prior | first == {j['trial_id'] for j in plan['jobs']}, 'wrong Dask continuation admission')
    return first


def row_for(root, plan, job, task, raw, first_runs):
    tag = job['trial_id']
    folder = root / tag
    rec = None if raw is None else json.loads(raw)
    status = receipt_state(rec, plan, job, task)
    row = {**job, 'instance': plan['instance'], 'plan_sha256': PROJECTS[root.name][1],
           'continuation_original_first_attempt': tag in first_runs, 'observed_original_status': rec['status'] if rec else None,
           'original_receipt': {'path': str(folder / 'receipt.json'), 'sha256': sha(raw)} if rec else None,
           'answer_state': status, 'terminal': None}
    if dask_orphan.exact(root, job):
        proof = root.parents[1] / 'jobs' / dask_orphan.INCIDENT / 'frozen-actors' / tag / 'capture.json'
        pin = dask_orphan.PINS[job['product']]
        cap = doc(proof, pin)
        check(status == 'running' and cap['trial'] == tag and cap['original_receipt'] == str(folder / 'receipt.json')
              and cap['original_receipt_sha256'] == sha(raw), 'original recorder interruption evidence changed')
        row.update(answer_state='original_recorder_interrupted', incident={'path': str(proof), 'sha256': pin})
        return row, None
    if status != 'submitted':
        return row, None
    turn = rec['turn']
    session = turn['session_id']
    check(isinstance(session, str) and str(UUID(session)) == session and turn['product'] == job['product']
          and turn['channel'] == 'main' and turn['resumed'] is False and
          (job['product'] == 'kiana' or turn['work_id'] is None), 'unbound original work turn')
    actor = folder / 'actor'
    try:
        text, kind, source = terminal(actor, job['product'], session, turn['work_id'])
    except ValueError as exc:
        if job['product'] != 'codex' or str(exc) != 'user-visible Codex final message is ambiguous':
            raise
        path = actor / 'turn-001.stdout'
        row.update(answer_state='submitted_without_final_message', terminal={'path': str(path), 'sha256': sha(regular(path))})
        return row, None
    row.update(answer_state=kind, terminal=source, session_id_sha256=sha(session.encode()), work_id=turn['work_id'])
    if kind != 'answer':
        return row, None
    check(not SENSITIVE.search(text), 'final reply requires privacy review before blind inclusion')
    return row, text


def encoded(value):
    return (json.dumps(value, ensure_ascii=False, indent=2) + '\n').encode()


def archive_bytes(path, raw):
    with path.open('xb') as stream:
        os.fchmod(stream.fileno(), 0o600)
        stream.write(raw)
    return sha(raw)


def snapshot(output, data=DATA):
    check(output.is_absolute() and output.parent.resolve() == output.parent and not output.exists(), 'select a new absolute batch path')
    first_runs = continuation(data)
    with tempfile.TemporaryDirectory(prefix='.public-delivery-', dir=output.parent) as temporary:
        folder = Path(temporary) / 'batch'
        folder.mkdir(mode=0o700)
        (folder / 'receipts').mkdir(mode=0o700)
        rows, blind, mapping = [], [], {}
        started = datetime.now(timezone.utc).isoformat()
        for root, plan, job, task in cohort(data):
            receipt = root / job['trial_id'] / 'receipt.json'
            raw = regular(receipt) if receipt.exists() or receipt.is_symlink() else None
            row, text = row_for(root, plan, job, task, raw, first_runs)
            if raw is not None:
                archive_bytes(folder / 'receipts' / f"{job['trial_id']}.json", raw)
            rows.append(row)
            if text is not None:
                key = secrets.token_hex(16)
                check(key not in mapping, 'anonymous key collision')
                mapping[key] = job['trial_id']
                blind.append({'key': key, 'task_goal': PROJECTS[root.name][2], 'final_reply': text})
        secrets.SystemRandom().shuffle(blind)
        manifest = {'schema': 1, 'scope': '36 original formal public engineering seats', 'collection_started_utc': started,
                    'collection_finished_utc': datetime.now(timezone.utc).isoformat(), 'rows': rows,
                    'blind_input_sha256': archive_bytes(folder / 'blind-input.json', encoded(blind)),
                    'key_map_sha256': archive_bytes(folder / 'private-key-map.json', encoded(mapping))}
        digest = archive_bytes(folder / 'snapshot.json', encoded(manifest))
        verify(folder, digest, data)
        folder.rename(output)
    return digest


def verify(folder, digest, data=DATA):
    manifest = doc(folder / 'snapshot.json', digest)
    blind = doc(folder / 'blind-input.json', manifest['blind_input_sha256'])
    mapping = doc(folder / 'private-key-map.json', manifest['key_map_sha256'])
    keyed = {v['key']: v for v in blind}
    check(len(keyed) == len(blind) == len(set(mapping.values())) and keyed.keys() == mapping.keys(), 'blind keys do not match')
    check(all(set(v) == {'key', 'task_goal', 'final_reply'} for v in blind), 'unexpected identifying field in blind file')
    by_id = {v: keyed[k] for k, v in mapping.items()}
    jobs = list(cohort(data))
    first = continuation(data)
    check(len(manifest['rows']) == len(jobs) == 36, 'wrong public snapshot population')
    for saved, (root, plan, job, task) in zip(manifest['rows'], jobs, strict=True):
        tag = job['trial_id']
        rec = saved['original_receipt']
        saved_path = folder / 'receipts' / f'{tag}.json'
        raw = None
        if rec is not None:
            raw = regular(saved_path)
            check(sha(raw) == rec['sha256'], 'archived receipt changed')
            if saved['observed_original_status'] not in ('running', 'preparing'):
                check(regular(root / tag / 'receipt.json') == raw, 'original terminal receipt changed after freezing')
        else:
            check(not saved_path.exists(), 'snapshot incorrectly includes a receipt')
        row, text = row_for(root, plan, job, task, raw, first)
        check(row == saved, 'terminal evidence differs from frozen batch')
        if text is not None:
            entry = by_id.pop(tag, None)
            check(entry is not None and entry['task_goal'] == PROJECTS[root.name][2] and entry['final_reply'] == text,
                  'anonymous reply differs from original final answer')
        else:
            check(tag not in by_id, 'ineligible seat included in blind inputs')
    check(not by_id, 'foreign blind text included')
    return manifest


def new_text_ids(previous_rows, current_rows):
    """Only a previously ineligible registered seat can enter the incremental blind review."""
    previous = {row['trial_id']: row for row in previous_rows}
    current = {row['trial_id']: row for row in current_rows}
    check(len(previous) == len(previous_rows) and len(current) == len(current_rows) and previous.keys() == current.keys(),
          'incremental batch has different registered identities')
    additions = set()
    for tag, row in current.items():
        old = previous[tag]
        if old['answer_state'] == 'answer':
            check(row['answer_state'] == 'answer' and row['terminal']['text_sha256'] == old['terminal']['text_sha256'],
                  'previously frozen original final reply changed')
        elif row['answer_state'] == 'answer':
            check(old['answer_state'] in {'running','preparing','missing_receipt'},
                  'new final answer came from a previously closed original seat')
            additions.add(tag)
    return additions


def closed_matrices(data):
    seals = {}
    for name, (_, plan_sha, _) in PROJECTS.items():
        root = data / 'runs' / name
        plan = doc(root / 'plan.json', plan_sha)
        final_path = root / 'report.json'
        raw = regular(final_path)
        final = json.loads(raw)
        check(final['planned'] == 18 and len(final['rows']) == 18 and
              all(all(row.get(k) == v for k, v in job.items())
                  for row, job in zip(final['rows'], plan['jobs'], strict=True)), 'original matrix has not closed all 18 identities')
        seals[name] = {'path': str(final_path), 'sha256': sha(raw)}
        if name == dask_orphan.RUN:
            state = data / 'jobs/dask-native-continuation-dec01'
            marker_path = state / 'queue-finished.json'
            marker = regular(marker_path)
            details = json.loads(marker)
            check(regular(state / 'pending-report.json') == raw and details.get('pending_final_reconciliation') is True
                  and type(details.get('native_return_code')) is int
                  and details['native_return_code'] == int(sum(r['resolved'] is not None for r in final['rows']) < 18),
                  'original Dask continuation has not published the sealed final')
            seals['dask_continuation_exit'] = {'path': str(marker_path), 'sha256': sha(marker)}
    return seals


def freeze_increment(output, previous, trusted_sha, data=DATA):
    check(output.is_absolute() and output.parent == output.parent.resolve(), 'absolute batch path required')
    check(previous == previous.resolve(), 'absolute scope path required')
    if output.exists() or output.is_symlink():
        digest = sha(regular(output / 'increment.json'))
        saved = verify_increment(output, digest, data)
        check(saved['previous'] == {'path':str(previous / 'snapshot.json'),'sha256':trusted_sha},
              'existing increment belongs to another previous scope')
        return digest
    seals = closed_matrices(data)
    earlier = verify(previous, trusted_sha, data)
    with tempfile.TemporaryDirectory(prefix='.public-increment-', dir=output.parent) as temporary:
        folder = Path(temporary) / 'batch'
        folder.mkdir(mode=0o700)
        full_scope = folder / 'scope'
        current_sha = snapshot(full_scope, data)
        current = verify(full_scope, current_sha, data)
        additions = new_text_ids(earlier['rows'], current['rows'])
        keymap = doc(full_scope / 'private-key-map.json', current['key_map_sha256'])
        accepted = {k: tag for k, tag in keymap.items() if tag in additions}
        pool = doc(full_scope / 'blind-input.json', current['blind_input_sha256'])
        blind = [entry for entry in pool if entry['key'] in accepted]
        check(len(blind) == len(additions) == len(accepted), 'incomplete incremental blind input')
        doc_ref = {'path': str(previous / 'snapshot.json'), 'sha256': trusted_sha}
        manifest = {'previous': doc_ref, 'current_scope_sha256': current_sha, 'closed_matrices': seals,
                    'blind_input_sha256': archive_bytes(folder / 'blind-input.json', encoded(blind)),
                    'key_map_sha256': archive_bytes(folder / 'private-key-map.json', encoded(accepted)),
                    'original_text_sha256': {r['trial_id']: r['terminal']['text_sha256']
                                             for r in current['rows'] if r['trial_id'] in additions}}
        digest = archive_bytes(folder / 'increment.json', encoded(manifest))
        verify_increment(folder, digest, data)
        try:
            folder.rename(output)
        except OSError as exc:
            if exc.errno not in (errno.EEXIST, errno.ENOTEMPTY):
                raise
            existing = sha(regular(output / 'increment.json'))
            sealed = verify_increment(output, existing, data)
            check(sealed['previous'] == doc_ref, 'concurrent increment belongs to a different scope')
            return existing
    return digest


def verify_increment(folder, digest, data=DATA):
    meta = doc(folder / 'increment.json', digest)
    check(closed_matrices(data) == meta['closed_matrices'], 'final matrix evidence changed')
    prev = meta['previous']
    path = Path(prev['path'])
    check(path.name == 'snapshot.json' and path == path.resolve(), 'wrong previous scope')
    earlier = verify(path.parent, prev['sha256'], data)
    current = verify(folder / 'scope', meta['current_scope_sha256'], data)
    additions = new_text_ids(earlier['rows'], current['rows'])
    expected = {row['trial_id']: row['terminal']['text_sha256'] for row in current['rows'] if row['trial_id'] in additions}
    check(expected == meta['original_text_sha256'], 'wrong incremental final-answer set')
    pool = doc(folder / 'scope/blind-input.json', current['blind_input_sha256'])
    keymap = doc(folder / 'scope/private-key-map.json', current['key_map_sha256'])
    selected = {k: tag for k, tag in keymap.items() if tag in additions}
    blind = doc(folder / 'blind-input.json', meta['blind_input_sha256'])
    mapping = doc(folder / 'private-key-map.json', meta['key_map_sha256'])
    check(mapping == selected and blind == [entry for entry in pool if entry['key'] in mapping],
          'increment contains changed, omitted or repeated text')
    return meta


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument('--freeze', type=Path, metavar='NEW_PRIVATE_DIRECTORY')
    action.add_argument('--verify', type=Path, metavar='EXISTING_BATCH')
    action.add_argument('--freeze-increment', type=Path, metavar='NEW_PRIVATE_INCREMENT')
    action.add_argument('--verify-increment', type=Path, metavar='EXISTING_INCREMENT')
    parser.add_argument('--previous-scope', type=Path, help='prior verified 36-seat scope for an increment')
    parser.add_argument('--snapshot-sha', help='trusted digest of the existing or prior snapshot manifest')
    args = parser.parse_args()
    if args.verify and not args.snapshot_sha:
        parser.error('--verify requires --snapshot-sha')
    if args.freeze and args.snapshot_sha:
        parser.error('--snapshot-sha only applies to verification')
    if args.freeze_increment:
        if not args.previous_scope or not args.snapshot_sha:
            parser.error('--freeze-increment requires --previous-scope and --snapshot-sha')
        digest = freeze_increment(args.freeze_increment, args.previous_scope, args.snapshot_sha)
        print('increment SHA256', digest)
        raise SystemExit(0)
    if args.previous_scope:
        parser.error('--previous-scope only applies to --freeze-increment')
    if args.verify_increment:
        if not args.snapshot_sha:
            parser.error('--verify-increment requires --snapshot-sha for increment.json')
        meta = verify_increment(args.verify_increment, args.snapshot_sha)
        print('verified incremental original replies', len(meta['original_text_sha256']))
        raise SystemExit(0)
    folder = args.freeze or args.verify
    digest = snapshot(folder) if args.freeze else args.snapshot_sha
    manifest = verify(folder, digest)
    print('snapshot SHA256', digest)
    print('blind input SHA256', manifest['blind_input_sha256'])
    print('observed states', dict(Counter(r['answer_state'] for r in manifest['rows'])))
