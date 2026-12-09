"""Classify official-image acquisitions separately from controls, grading and paid candidate attempts."""
import hashlib
import json
import math
from pathlib import Path
import re
import time

import image_acquisition
import cache_import
from prepare import REGISTRY, atomic_json

MAX_PULL_ATTEMPTS = 3  # Includes the original pull, whether instrumented or recorded by the legacy scheduler.
PULL_OUTCOMES = {'image_pull_timeout','image_pull_transient_error','image_pull_review','image_pull_retries_exhausted'}
IMAGE_PATTERN = re.compile(re.escape(REGISTRY) + r'@sha256:[a-f0-9]{64}')


def legacy_timeout(state, image):
    if (state.get('status') != 'infrastructure_review' or state.get('image',image)!=image
            or not IMAGE_PATTERN.fullmatch(image)):
        return None
    command = ['docker','pull','--platform','linux/amd64',image]
    prefix = f"TimeoutExpired: Command '{command}' timed out after "
    error = state.get('error')
    if not isinstance(error,str):
        return None
    match = re.fullmatch(re.escape(prefix) + r'(\d+(?:\.\d+)?) seconds',error)
    if match:
        seconds=float(match[1])
        if math.isfinite(seconds) and seconds>0:
            return seconds
    return None


def prior_evidence(task,image,work,matrix,trace_root,trials,reused):
    if matrix.exists() and (not matrix.is_dir() or any(p.name!='.lock' for p in matrix.iterdir())):
        return 'native_matrix_or_candidate_evidence'
    if any((trace_root/(t['product']+'__'+t['trial_id'])).exists() for t in trials):
        return 'native_request_evidence'
    if (work/'controls').is_dir() and any((work/'controls').iterdir()):
        return 'local_control_evidence'
    for directory in reused:
        pair=[]
        for kind in ('oracle','nop'):
            path=Path(directory)/kind/'result.json'
            pair.append(json.loads(path.read_text()) if path.is_file() else {})
        if any(c.get('task')==task and c.get('image')==image for c in pair) and not all(
            c.get('task')==task and c.get('image')==image and c.get('verified') is True
            and c.get('control')==kind and c.get('reward')==reward
            for c,kind,reward in zip(pair,('oracle','nop'),('1','0'))
        ):
            return 'partial_or_failed_reused_controls'
    return None


def admission(row,image,work,matrix,args,trials,state,*,bind=False,now=None):
    """Return None for ordinary suite work; never infer a retry from an unidentified subprocess failure."""
    history=image_acquisition.attempts(work,image)
    legacy_path=work/'image-pull/legacy-timeout.json'
    legacy=json.loads(legacy_path.read_text()) if legacy_path.is_file() else None
    seconds=legacy_timeout(state,image)
    if legacy and (legacy.get('task')!=row['id'] or legacy.get('image')!=image
                   or legacy.get('stage')!='image_pull' or legacy.get('status')!='timeout'
                   or not re.fullmatch('[0-9a-f]{64}',str(legacy.get('source_record_sha256','')))):
        raise ValueError('legacy image-pull witness identity mismatch')
    if history and history[-1]['status']=='succeeded':
        return None
    if not history and not legacy and seconds is None:
        return {'disposition':'review','reason':'pull_outcome_without_witness'} if state.get('status') in PULL_OUTCOMES else None
    if legacy is None and seconds is not None and not history:
        legacy=dict(task=row['id'],image=image,stage='image_pull',status='timeout',observed_timeout_seconds=seconds,
                    command=['docker','pull','--platform','linux/amd64',image],
                    recorded_at_unix=state.get('updated_at_unix'),started_at_unix=None,finished_at_unix=None,returncode=None,
                    source_record_sha256=hashlib.sha256(json.dumps(state,sort_keys=True,separators=(',',':')).encode()).hexdigest())
        if bind:
            atomic_json(legacy_path,legacy)
    since_success=[]
    for r in history:
        if r['status']=='succeeded':
            since_success=[]
            legacy=None
        else:
            since_success.append(r)
    count=len(since_success)+int(legacy is not None)
    last=history[-1] if history else legacy
    evidence=(work/'image-pull'/f"attempt-{last['attempt']:03d}.json") if history else legacy_path
    if (count<MAX_PULL_ATTEMPTS and last['status'] in ('timeout','transient_error') and
            cache_import.resolved_witness(work,row['id'],image,evidence,last.get('finished_at_unix') or
                                          last.get('recorded_at_unix'))):
        # The admitted retry acquired and inspected the exact local digest. Preserve the
        # original registry history and budget should a subsequent real pull be needed.
        return None
    base=dict(prior_pull_attempts=count,max_pull_attempts=MAX_PULL_ATTEMPTS,pull_status=last['status'],
              image_pull_evidence=str(evidence) if evidence.is_file() else None)
    previous=state.get('status')
    if (state.get('matrix',str(matrix))!=str(matrix)
            or (previous=='infrastructure_review' and seconds is None)
            or previous in ('matrix_incomplete','control_review','control_mismatch','image_pull_review','receipted')):
        return dict(base,disposition='review',reason='separate_runner_state_requires_review')
    if previous in ('running_controls_or_matrix','interrupted_recovery') and not (
            history and last.get('finished_at_unix') is not None and
            last['finished_at_unix']>=state.get('updated_at_unix',float('inf'))):
        return dict(base,disposition='review',reason='runner_interrupted_after_known_pull_witness')
    if last['status'] not in ('timeout','transient_error'):
        return dict(base,disposition='review',reason='unconfirmed_or_permanent_pull_outcome')
    reason=prior_evidence(row['id'],image,work,matrix,args.wiretap_root,trials,getattr(args,'reuse_controls',()))
    if reason:
        return dict(base,disposition='review',reason=reason)
    if count >= MAX_PULL_ATTEMPTS:
        return dict(base,disposition='exhausted',reason='infrastructure_pull_budget_spent')
    finished=last.get('finished_at_unix')
    if finished is not None:
        eligible_at=finished+60*(2**(count-1))
        if (time.time() if now is None else now)<eligible_at:
            return dict(base,disposition='backoff',eligible_at_unix=eligible_at)
    return dict(base,disposition='retry')
