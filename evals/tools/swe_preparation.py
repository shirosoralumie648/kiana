"""Read image-acquisition evidence without changing the SWE candidate ledger."""
from collections import defaultdict
import hashlib
import json
import math
from pathlib import Path
import re
import sys

from eval_manifest import trial_id

SUITE=Path(__file__).resolve().parents[1]/'suites/swe-pro'
sys.path.insert(0,str(SUITE))
try:
    import cache_import
    from image_acquisition import attempts
    from pull_retry import REGISTRY, legacy_timeout, prior_evidence
finally:
    sys.path.remove(str(SUITE))


def source(path, snapshot):
    return {'path':str(path),'sha256':snapshot.sha(path)}


def cache_receipt(record, task, image):
    """Check the cache consumer's stage and outcome before using its two wall-clock events."""
    if (type(record.get('schema')) is not int or record['schema'] != 1 or record.get('stage') != cache_import.STAGE
            or (record.get('task'), record.get('image')) != (task, image)):
        raise ValueError('cache import identity mismatch')
    status = record['status']
    started, ended = record['started_at_unix'], record['finished_at_unix']
    def epoch(value):
        return type(value) in (int, float) and math.isfinite(value) and value > 0
    if (not epoch(started) or (status in ('checking', 'loading') and ended is not None)
            or (status not in ('checking', 'loading') and (not epoch(ended) or ended < started))):
        raise ValueError('invalid cache import clock')
    codes = (record['producer_exit'], record['loader_exit'])
    completed = all(type(code) is int for code in codes)
    if status not in ('checking', 'import_error') and not re.fullmatch(r'[a-f0-9]{64}', record.get('window_sha256', '')):
        raise ValueError('cache window digest unavailable')
    if status in ('succeeded', 'digest_or_platform_unconfirmed'):
        if not completed or codes != (0, 0):
            raise ValueError('cache import has inconsistent process exits')
        if status == 'succeeded':
            inspected = record['inspection']
            if (inspected.get('canonical_digest') != image or inspected.get('platform') != 'linux/amd64'
                    or not cache_import.PIN.fullmatch(inspected.get('image_id', ''))):
                raise ValueError('cache import canonical identity unconfirmed')
    elif status in ('not_ready', 'identity_mismatch', 'loading', 'checking'):
        if codes != (None, None):
            raise ValueError('unexpected cache import process exit')
    elif status == 'stream_failed':
        if not completed or codes == (0, 0):
            raise ValueError('cache stream failure lacks a failing process')
    elif status != 'import_error' or not isinstance(record.get('error_type'), str) or not record['error_type']:
        raise ValueError('unrecognized cache import outcome')


def image_clock(work, task, image, snapshot, legacy=()):
    """Measure each recorded acquisition separately. Missing boundaries stay unknown."""
    events, issues = [], []
    def add(method, row, path):
        start, end = row.get('started_at_unix'), row.get('finished_at_unix')
        events.append(dict(method=method, status=row['status'], started_at_unix=start, finished_at_unix=end,
                           seconds=end-start if start is not None and end is not None else None,
                           evidence=source(path, snapshot)))
    if (work.name != hashlib.sha256(task.encode()).hexdigest()[:16] or work.is_symlink()
            or work.parent.is_symlink()):
        return dict(events=[], issues=['unexpected task acquisition directory'])
    try:
        for row in attempts(work, image):
            path = work/'image-pull'/f"attempt-{row['attempt']:03d}.json"
            if snapshot.read(path) != row:
                raise ValueError('pull receipt changed during sampling')
            add('registry_pull', row, path)
    except (ValueError, KeyError, TypeError, OSError) as error:
        issues.append('registry_pull: '+str(error))
    for row in legacy:
        if row.get('kind') == 'legacy_timeout':
            path = Path(row['evidence']['path'])
            try:
                if not path.is_file() or path.is_symlink() or snapshot.sha(path) != row['evidence']['sha256']:
                    raise ValueError('legacy timeout evidence changed')
                original=snapshot.read(path)
                if path == work/'image-pull/legacy-timeout.json':
                    if (original.get('task'), original.get('image'), original.get('stage'), original.get('status'),
                        original.get('source_record_sha256')) != (task, image, 'image_pull', 'timeout', row['source_record_sha256']):
                        raise ValueError('legacy timeout marker identity mismatch')
                else:
                    root=work.parent.parent
                    if path == root/'queue.json':
                        state=original[task]
                    elif path == root/'recovery.json':
                        state=original['tasks'][task]['state']
                    elif path == work/'targeted_run.json' and (original.get('task'),original.get('image')) == (task,image):
                        state=original
                    else:
                        raise ValueError('unexpected legacy timeout source')
                    event=legacy_event(state,path,image,work/(root.name+'-'+work.name),snapshot)
                    if not event or event['source_record_sha256'] != row['source_record_sha256']:
                        raise ValueError('legacy timeout state mismatch')
                # This historic timeout has a configured limit but no start or finish.
                add('registry_pull', {'status':'timeout'}, path)
            except (ValueError, KeyError, AttributeError, TypeError, OSError) as error:
                issues.append('legacy timeout: '+str(error))
    folder = work/'cache-import'
    if folder.is_symlink() or (folder.exists() and not folder.is_dir()):
        issues.append('invalid cache import directory')
    else:
        for path in sorted(folder.glob('attempt-*')):
            try:
                if (not re.fullmatch(r'attempt-[0-9]{20}\.json', path.name) or path.is_symlink()
                        or not path.is_file() or path.stat().st_size > 16384):
                    raise ValueError('invalid cache import receipt path')
                row = snapshot.read(path)
                cache_receipt(row, task, image)
                add('cache_import', row, path)
            except (ValueError, KeyError, AttributeError, TypeError, OSError) as error:
                issues.append(path.name+': '+str(error))
    return dict(events=events, issues=issues)


def legacy_event(state, path, image, matrix, snapshot):
    if state.get('matrix')!=str(matrix):
        return None
    seconds=legacy_timeout(state,image)
    if seconds is None:
        return None
    return dict(kind='legacy_timeout',status='timeout',timeout_seconds=seconds,
                source_record_sha256=hashlib.sha256(json.dumps(state,sort_keys=True,separators=(',',':')).encode()).hexdigest(),
                evidence=source(path,snapshot))


def preparation_events(root, frozen, snapshot, suite, wiretap_root=None):
    queue_file=root/'queue.json'
    queue=snapshot.read(queue_file) or {}
    rec_file=root/'recovery.json'
    recovery=snapshot.read(rec_file) or {}
    if recovery.get('protocol_sha256')!=snapshot.sha(root/'protocol.json'):
        recovery={}
    trace=Path(wiretap_root or recovery.get('wiretap_root') or '/data/kiana-evals/wiretap/isolated-actors-dec01')
    by_task=defaultdict(list)
    for trial in frozen['plan']['trials']:
        if trial['suite']==suite:
            by_task[trial['task']].append(trial)
    result={}
    for task,cells in by_task.items():
        if task in frozen.get('external_matrices',{}):
            continue
        short=hashlib.sha256(task.encode()).hexdigest()[:16]
        work=root/'tasks'/short
        matrix=work/(root.name+'-'+short)
        image=REGISTRY+'@'+frozen['images'][task]
        directory=work/'image-pull'
        queued=queue.get(task) or {}
        target_path=work/'targeted_run.json'
        target=snapshot.read(target_path) or {}
        if target.get('task')!=task or target.get('image')!=image:
            target={}
        entry=recovery.get('tasks',{}).get(task,{})
        states=[(queue_file,queued,queued.get('updated_at_unix') or 0),
                (target_path,target,target.get('updated_at_unix') or 0),
                (rec_file,entry.get('state',{}),entry.get('at') or 0)]
        states=[(p,s,t) for p,s,t in states if s.get('matrix')==str(matrix)]
        events={}
        for path,state,_ in states:
            event=legacy_event(state,path,image,matrix,snapshot)
            if event:
                events[event['source_record_sha256']]=event
        if not directory.exists() and not events:
            continue
        marker=directory/'legacy-timeout.json'
        legacy=snapshot.read(marker)
        if legacy:
            seconds=legacy.get('observed_timeout_seconds')
            record_hash=legacy.get('source_record_sha256')
            if (legacy.get('task')==task and legacy.get('image')==image and legacy.get('stage')=='image_pull'
                    and legacy.get('status')=='timeout' and type(seconds) in (int,float)
                    and math.isfinite(seconds) and seconds>0 and isinstance(record_hash,str)
                    and re.fullmatch(r'[a-f0-9]{64}',record_hash) and not marker.is_symlink()):
                events[record_hash]=dict(kind='legacy_timeout',status='timeout',timeout_seconds=seconds,
                                         source_record_sha256=record_hash,evidence=source(marker,snapshot))
        history=list(events.values())
        valid=True
        try:
            records=attempts(work,image)
            for rec in records:
                path=directory/f"attempt-{rec['attempt']:03d}.json"
                if snapshot.read(path)!=rec:
                    raise ValueError('image acquisition changed during sampling')
                history.append(dict(kind='pull_attempt',**rec,evidence=source(path,snapshot)))
        except (ValueError,KeyError,TypeError,OSError):
            valid=False
        if not any(event['status']=='timeout' for event in history):
            continue
        _,latest,state_time=max(states,key=lambda x:x[2]) if states else (None,{},0)
        status=history[-1]['status']
        local=[{**row,'trial_id':trial_id(matrix.name,row)} for row in cells]
        try:
            after=prior_evidence(task,image,work,matrix,trace,local,[]) if trace.is_dir() else 'trace_location_unavailable'
        except OSError:
            after='candidate_evidence_unavailable'
        last_finish=history[-1].get('finished_at_unix')
        active=(valid and not after and status=='timeout' and (
            legacy_timeout(latest,image) is not None or latest.get('status') in ('image_pull_timeout','image_pull_retries_exhausted')
            or not latest or (type(last_finish) in (int,float) and last_finish>state_time)))
        result[task]=dict(stage='image_pull',image=image,current_block=active,
                          current_queue_status=latest.get('status'),last_pull_status=status,
                          history=history,candidate_or_control_evidence=after,
                          wiretap_root=str(trace),history_verified=valid)
    return result


def preparation_summary(rows):
    groups=defaultdict(list)
    for row in rows:
        if row.get('preparation'):
            groups[row['task']].append(row)
    return [dict(task=task,associated_cells=len(cells),blocked_cells=sum(bool(r['preparation']['current_block']) for r in cells),
                 **{key:v for key,v in cells[0]['preparation'].items() if key!='current_block'}) for task,cells in groups.items()]


def preparation_markdown(summary):
    if not summary:
        return []
    lines=['','## SWE 候选派发前的镜像准备','','镜像准备记录按题关联三个产品与两个模型。当前等待的席位保留原有计划状态。','',
           '| 任务 | 关联席位 | 当前等待席位 | 最近拉取状态 | 准备阶段证据 |','|---|---:|---:|---|---|']
    for task in summary:
        evidence=next(e for e in reversed(task['history']) if e['status']=='timeout')['evidence']
        lines.append(f"| `{task['task']}` | {task['associated_cells']} | {task['blocked_cells']} | {task['last_pull_status']} | "
                     f"[冻结镜像拉取超时]({evidence['path']}) |")
    return lines
