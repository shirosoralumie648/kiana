"""Verify a Docker start-to-die clock against one original, independently graded SWE patch."""
import hashlib
import json
from pathlib import Path
import re


def reference(path):
    if not path.is_file() or path.resolve() != path:
        raise ValueError('missing or redirected clock source')
    raw = path.read_bytes()
    return raw, {'path':str(path), 'sha256':hashlib.sha256(raw).hexdigest()}


def binary_reference(path):
    if not path.is_file() or path.resolve() != path:
        raise ValueError('missing or redirected grader artifact')
    sha = hashlib.sha256()
    size = 0
    with path.open('rb') as stream:
        for block in iter(lambda:stream.read(1024*1024),b''):
            sha.update(block)
            size += len(block)
    return size, {'path':str(path),'sha256':sha.hexdigest()}


def verify(row, receipt, directory, folder):
    local_id = row['local_trial_id']
    candidates = list((folder/'trials'/local_id).glob('*.json'))
    if not candidates:
        return {}
    if len(candidates) != 1:
        raise ValueError('multiple observed grading containers')
    data, end_ref = reference(candidates[0])
    end = json.loads(data)
    cid = end['container_id']
    if (not re.fullmatch(r'[0-9a-f]{64}',cid) or candidates[0].name != cid+'.json'
            or directory.name != local_id):
        raise ValueError('invalid grader container or local trial identity')
    data, start_ref = reference(folder/'starts'/(cid+'.json'))
    start = json.loads(data)
    if (end['start_record_sha256'] != start_ref['sha256'] or
            any(end.get(key) != value for key,value in start.items()) or start['schema'] != 2
            or (start['container_id'],start['matrix'],start['trial_id'],start['task'])
            != (cid,str(directory.parent),local_id,row['task'])):
        raise ValueError('clock sources refer to different original trials')

    for key in ('invocation_identity','verifier_log_identity'):
        identity = start[key]
        if (not isinstance(identity,dict) or type(identity.get('dev')) is not int or identity['dev'] < 0
                or type(identity.get('ino')) is not int or identity['ino'] <= 0):
            raise ValueError('missing original verifier file identity')
    if any(type(start[key]) is not int or start[key] <= 0 for key in ('logger_pid','logger_start_ticks')):
        raise ValueError('missing original verifier log writer')

    artifacts = row['artifacts']
    grade_path = directory/'grade/result.json'
    grade_raw, grade_ref = reference(grade_path)
    _, patch_ref = binary_reference(directory/'candidate.patch')
    proto_raw, proto_ref = reference(directory.parent/'protocol.json')
    if (grade_ref != artifacts['grade'] or patch_ref != artifacts['patch']
            or proto_ref != artifacts['local_protocol'] or receipt.get('evidence') != str(grade_path)
            or receipt.get('trial_id') != local_id or receipt.get('patch_sha256') != patch_ref['sha256']
            or start['patch_sha256'] != patch_ref['sha256']):
        raise ValueError('clock, graded patch and primary trial disagree')
    proto = json.loads(proto_raw)
    matches = [r for r in proto['plan']['trials'] if r['trial_id']==local_id]
    if (len(matches)!=1 or (matches[0]['product'],matches[0]['condition'],matches[0]['task'])
            != (row['product'],row['model'],row['task']) or proto['official_image'] != start['image']):
        raise ValueError('clock differs from the original model, product, task or image')
    submit_raw, submit_ref = reference(directory/'submitted.json')
    invoke_raw, invoke_ref = reference(directory/'grade/invocation.json')
    log_bytes, log_ref = binary_reference(directory/'grade/verifier.log')
    invocation, submission, grade = map(json.loads, (invoke_raw,submit_raw,grade_raw))
    if (start['submission_sha256'] != submit_ref['sha256'] or start['invocation_sha256'] != invoke_ref['sha256']
            or end['verifier_log_sha256'] != log_ref['sha256'] or end['verifier_log_bytes'] != log_bytes
            or (submission['model'],submission['product'],submission['patch_sha256'])
            != (row['model'],row['product'],patch_ref['sha256']) or invocation['image'] != start['image']
            or invocation['task'] != row['task'] or invocation['kind'] != 'patch'
            or grade.get('consistent') is not True or type(grade.get('exit_code')) is not int
            or type(end['exit_code']) is not int or grade['exit_code'] != end['exit_code'] or grade['reward'] != receipt.get('reward')):
        raise ValueError('original submission, invocation, verifier log or exit differs from observed grader')
    begin_ns, end_ns = start['start_event_ns'], end['die_event_ns']
    if type(begin_ns) is not int or type(end_ns) is not int or not 0 < begin_ns <= end_ns:
        raise ValueError('invalid Docker event interval')
    return {'independent_evaluation_envelope_seconds':(end_ns-begin_ns)/1e9,
            'swe_verifier_clock':{'container_start':start_ref,'container_exit':end_ref,'invocation':invoke_ref,
                                  'verifier_log':log_ref,'official_grade':grade_ref}}


def timing(row, receipt, directory):
    run = Path(row.get('run') or '')
    local_id = row.get('local_trial_id')
    if run.name!='swe-pro-six-high-suite-dec01' or not isinstance(local_id,str) or not re.fullmatch('[0-9a-f]{64}', local_id):
        return {}
    try:
        return verify(row,receipt,directory,run.parent.parent/'reports/swe-original-grader-clocks-v1')
    except (OSError, ValueError, TypeError, KeyError) as error:
        return {'swe_verifier_timing_issue':str(error)}
