"""Seal the original 900-cell comparison after every original ID has an evidenced disposition."""
import argparse
from collections import Counter
from datetime import datetime, timezone
from hashlib import sha256
import json
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

import compare_formal
import formal_report

ABLATION = Path(__file__).resolve().parents[1] / 'suites/engineering/heldout/ablation'
sys.path.insert(0, str(ABLATION))
import primary_gate


def rebuild(data):
    return formal_report.build(data/'runs', 'swe-pro-six-high-suite-dec01', 'work-switch-formal-high-dec01-a',
                               'heldout-engineering-high-a', 'evo-dvc-high-formal-dec01-a',
                               'evo-dask-high-formal-dec01-a', wiretap_root=data/'wiretap/isolated-actors-dec01')


def encode(obj):
    return (json.dumps(obj, ensure_ascii=False, indent=2) + '\n').encode()


def reviewed_public_cell(cell, matrix_path):
    from evo_grade_review import ORIGINAL_FAILURES, TERMINAL_UNSCORED, failed_as, grading_paths, read_review
    from dask_orphan import verify_cell

    root = matrix_path.parent
    if verify_cell(cell,root):
        return True
    tid = cell['trial_id']
    directory = root/'grading-reviews'/tid
    if not directory.exists():
        primary_gate.require(not cell.get('grade_disposition','').startswith('same_patch'),
                             'reviewed outcome has no original grading review directory')
        original = grading_paths(root/('grade-'+tid),cell['task'])
        if original['upstream_log'].is_file() and any(failed_as(original,cause)
                for cause in ORIGINAL_FAILURES):
            return False
        return True
    plan = json.loads((root/'plan.json').read_bytes())
    job, = [j for j in plan['jobs'] if j['trial_id'] == tid]
    actor, _ = primary_gate.read_ref(cell['artifacts']['receipt'], root)
    review = read_review(root,plan,job,actor)
    if not review or review['disposition'] not in ('same_patch_official_scored', *TERMINAL_UNSCORED):
        return False
    primary_gate.require(cell.get('grade_disposition') == review['disposition'] and
                         all(cell['artifacts'].get(k) == v for k,v in review['refs'].items()),
                         'primary ledger differs from the original same-patch review')
    grade = review['scored']
    expected = formal_report.classify(actor['status'], int(grade['resolved'])) if grade else (
        'unverified' if actor['status'] == 'submitted' else formal_report.classify(actor['status'], None))
    primary_gate.require(cell['status'] == expected, 'same-patch grading changed the original delivery status')
    return True


def public_matrices(source):
    completed, waiting = {}, []
    for task in (formal_report.DVC, formal_report.DASK):
        trials = {r['trial_id']:r for r in source['trials'] if (r['track'],r['task']) == ('engineering',task)}
        roots = {Path(r['run']) for r in trials.values()}
        primary_gate.require(len(trials) == 18 and len(roots) == 1, 'expected 18 original public engineering jobs')
        path = roots.pop()/'report.json'
        if not path.exists():
            waiting.append(task)
            continue
        raw = path.read_bytes()
        final = json.loads(raw)
        rows = final['rows']
        primary_gate.require(len(rows) == final['planned'] == 18 and {r['trial_id'] for r in rows} == trials.keys(),
                             'public matrix has missing or foreign trial IDs')
        for row in rows:
            cell = trials[row['trial_id']]
            primary_gate.require(all(row[k] == cell[k] for k in ('product','model','repeat')),
                                 'public matrix identity mismatch')
            scored = cell['artifacts'].get('scored')
            if scored:
                grade, _ = primary_gate.read_ref(scored, path.parent)
                primary_gate.require(grade == row and type(row['resolved']) is bool, 'official public verdict changed')
            else:
                primary_gate.require(row['resolved'] is None and row['on_time_pass'] is None and
                                     row['status'] == 'infra_review' and row.get('error_type'),
                                     'missing independent public grading disposition')
                if not reviewed_public_cell(cell, path):
                    waiting.append(cell['trial_id'])
        primary_gate.require(final['scored'] == sum(type(r['resolved']) is bool for r in rows)
                             and final['on_time_passes'] == sum(r['on_time_pass'] is True for r in rows),
                             'public matrix totals disagree with official scoring')
        completed[task] = (path, raw)
    return completed, waiting


def verify(destination, source):
    result = primary_gate.validate(destination/'seal.json', source)
    final = json.loads((destination/'seal.json').read_bytes())
    matrices, waiting = public_matrices(source)
    refs = final['public_matrices']
    primary_gate.require(not waiting and set(refs) == set(matrices), 'missing final public matrix')
    for task, (path, raw) in matrices.items():
        ref = refs[task]
        primary_gate.require(ref['origin'] == str(path) and ref['sha256'] == sha256(raw).hexdigest(),
                             'original public matrix changed')
        primary_gate.read_ref(ref, destination)
    return result


def publish(destination, read_source, decisions=(), *, issue=False):
    source = read_source()
    compare_formal.validate(source)
    by_id = primary_gate.indexed(source)
    if destination.exists():
        result = verify(destination, source)
        return {'status':'sealed', **result}

    excluded = set()
    copies = {}
    for path in decisions:
        raw = path.read_bytes()
        decision = json.loads(raw)
        ids = decision['trial_ids']
        primary_gate.require(ids and len(ids) == len(set(ids)) and set(ids) <= by_id.keys()
                             and not excluded.intersection(ids), 'unknown or duplicate excluded trial ID')
        primary_gate.require(all(Path(ref['path']).is_absolute() for ref in decision['controls'].values()),
                             'archived technical reviews must identify original controls by absolute path')
        for trial_id in ids:
            primary_gate.exclusion(decision, by_id[trial_id], path.parent)
        excluded.update(ids)
        copies[sha256(raw).hexdigest()] = raw

    pending = Counter()
    for key, row in by_id.items():
        if key in excluded:
            continue
        if row['status'] not in formal_report.CLOSED or row['status'] == 'stale' or not row['artifacts'].get('receipt'):
            pending[row['track'], row['status']] += 1
    if pending:
        return dict(status='pending', unresolved=sum(pending.values()), reviewed_exclusions=len(excluded),
                    groups=[dict(track=t, state=s, count=n) for (t,s),n in sorted(pending.items())])
    matrices, waiting = public_matrices(source)
    if waiting:
        return dict(status='pending', unresolved=0, awaiting_final_public_matrix=waiting)
    if not issue:
        return dict(status='ready_for_verification', unresolved=0, reviewed_exclusions=len(excluded))

    destination.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix='.seal-900-', dir=destination.parent) as tmp:
        stage = Path(tmp)/'publish'
        stage.mkdir(mode=0o700)
        ledger = encode(source)
        (stage/'ledger.json').write_bytes(ledger)
        references = []
        for digest, raw in sorted(copies.items()):
            name = f'exclusion-{digest}.json'
            (stage/name).write_bytes(raw)
            references.append(dict(path=name, sha256=digest))
        matrix_refs = {}
        for task, (path, raw) in matrices.items():
            name = f'{path.parent.name}-final.json'
            (stage/name).write_bytes(raw)
            matrix_refs[task] = dict(origin=str(path), path=name, sha256=sha256(raw).hexdigest())
        seal = dict(schema=1, status='sealed', sealed_at=datetime.now(timezone.utc).isoformat(),
                    ledger=dict(path='ledger.json', sha256=sha256(ledger).hexdigest()),
                    exclusions=references, public_matrices=matrix_refs)
        (stage/'seal.json').write_bytes(encode(seal))
        # Re-read original receipts, grade links, and input manifests while the seal is still private.
        latest = read_source()
        verify(stage, latest)
        for file in stage.iterdir():
            file.chmod(0o400)
        try:
            stage.rename(destination)
        except OSError:
            if not (destination/'seal.json').is_file():
                raise
        result = verify(destination, latest)
        return {'status':'sealed', **result}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--data', type=Path, default=Path('/data/kiana-evals'))
    parser.add_argument('--output', type=Path)
    parser.add_argument('--reviewed-exclusion', action='append', type=Path, default=[])
    parser.add_argument('--publish', action='store_true', help='publish after checking original evidence twice')
    args = parser.parse_args()
    data = args.data.resolve()
    dest = (args.output or data/'reports/formal-900-sealed').resolve()
    os.umask(0o077)
    result = publish(dest, lambda: rebuild(data), args.reviewed_exclusion, issue=args.publish)
    print(json.dumps(result, ensure_ascii=False))
    return 3 if result['status'] == 'pending' else 0


if __name__ == '__main__':
    raise SystemExit(main())
