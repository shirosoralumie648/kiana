"""Evidence for SWE-Pro exports that ended before the original submission was published."""
import hashlib
import json
import math
import os
from pathlib import Path
import re
import stat
import subprocess
import time

from harbor_snapshot import file_sha256
from eval_manifest import index_plan, trial_id
from native_work import events
from swe_candidate_events import SUITE_SHA
from swe_grader_clock import RUN, json_snapshot, publish


EXPORTER = Path(__file__).resolve().parents[1]/'suites/engineering/swe-evo/run_candidate.py'
EXPORTER_SHA = '44389c9faa78dad9f5896ca97348c52433d08bc807c5c872af6f5a3fdbfa5040'
TIMEOUT = 120
ATTEMPT_STATES = ('completed','agent_timeout','unclassified_error')


def require(ok, message):
    if not ok:
        raise ValueError(message)


def expected_command(image, base, workspace):
    # The separately frozen SWE-EVO exporter is also used by engineering trials. Keep its source intact.
    return ['docker','run','--rm','--network','none','--read-only','--cap-drop','ALL',
            '--user',f'{os.getuid()}:{os.getgid()}','--security-opt','no-new-privileges',
            '--tmpfs','/tmp:rw,nosuid,nodev,size=1g,mode=1777',
            '--mount',f'type=bind,src={base},dst=/base,readonly',
            '--mount',f'type=bind,src={workspace},dst=/workspace,readonly',
            '--entrypoint','/bin/sh',image,'-ec',
            'cp -R /base/.git /tmp/git && export GIT_DIR=/tmp/git GIT_WORK_TREE=/workspace HOME=/tmp '
            'GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null && git add -A && '
            'git diff --cached --binary --no-ext-diff HEAD']


def command_sha256(image, base, workspace):
    argv=expected_command(image,base,workspace)
    return hashlib.sha256(json.dumps(argv,ensure_ascii=True,separators=(',',':')).encode()).hexdigest()


def stable_file(path):
    require(path==path.resolve(),'redirected SWE export evidence')
    info=path.stat()
    require(stat.S_ISREG(info.st_mode),'non-regular SWE export evidence')
    sha=file_sha256(path)
    after=path.stat()
    def identity(s):
        return s.st_dev,s.st_ino,s.st_size,s.st_mtime_ns,s.st_ctime_ns
    require(identity(info)==identity(after) and path==path.resolve(),'SWE export evidence changed while hashing')
    return {'path':str(path),'sha256':sha,'bytes':info.st_size}


def exists(path):
    return os.path.lexists(path)


def read_provenance(ref, data_root):
    path=Path(ref['path'])
    require(path.suffix=='.json' and path.is_relative_to(data_root/'reports') and path==path.resolve()
            and path.stat().st_size<=1<<20,'invalid post-hoc export adjudication source')
    record,sha,_=json_snapshot(path)
    require(sha==ref['sha256'],'post-hoc export adjudication source digest mismatch')
    return record


def verify_posthoc(detail, folder, row, protocol, partial):
    data_root=Path(row['run']).parent.parent
    incident=read_provenance(detail['provenance'],data_root)
    if 'incident' in incident and 'partial_patch' not in incident:
        incident=read_provenance(incident['incident'],data_root)
    require(incident['original_trial_id']==folder.name and incident['task']==row['task']
            and incident['matrix']==str(folder.parent) and incident['product']==row['product']
            and incident['model']==row['model'] and incident['partial_patch']['source']==partial
            and incident['local_protocol']['sha256']==row['artifacts']['local_protocol']['sha256']
            and incident['master_protocol']['sha256']==SUITE_SHA and incident['partial_patch']['stat_before_and_after_streaming_identical'] is True
            and incident['exporter']['image']==protocol['actors_image'],'post-hoc incident and original seat disagree')
    helper=incident['exporter']['helper_config']
    require(helper['source']['sha256']==EXPORTER_SHA and helper['function']=='docker_git_diff'
            and helper['host_docker_cli_timeout_seconds']==TIMEOUT and helper['network']=='none'
            and helper['configured_both_bind_mounts_readonly'] is True and helper['rootfs_readonly'] is True
            and helper['source_paths']=={'/base':detail['base'],'/workspace':detail['workspace']},
            'post-hoc incident and original read-only export configuration disagree')
    timing=incident['timing']
    handoff=timing.get('next_worker_started_after_patch_open_seconds',timing.get('fourth_worker_started_after_patch_open_seconds'))
    later=timing.get('exporter_die_after_next_worker_start_seconds',timing.get('exporter_die_after_fourth_worker_start_seconds'))
    require(timing['actor_native_terminal_before_patch_open'] is True
            and type(handoff) in (float,int) and abs(handoff-TIMEOUT)<1 and type(later) in (float,int) and later>0
            and incident['exporter']['container_lifetime_seconds']>TIMEOUT,
            'post-hoc incident lacks the observed client time-limit and later exporter exit')
    for key in ('stdout','stderr'):
        require(incident['native_cli'][key]==stable_file(folder/'actor'/('turn-001.'+key)),
                'original post-hoc native diagnostic log differs')
    output=events((folder/'actor/turn-001.stdout').read_text(errors='replace'))
    if row['product']=='codex':
        starts=[v for v in output if v.get('type')=='thread.started']
        terminal=[v for v in output if v.get('type') in ('turn.completed','turn.failed')]
        completed=len(starts)==1 and len(terminal)==1 and terminal[0]['type']=='turn.completed'
    else:
        terminal=[v for v in output if v.get('type')=='result']
        completed=len(terminal)==1 and terminal[0].get('subtype')=='success' and not terminal[0].get('is_error')
    require(detail['native_status']=='completed' and completed and incident['candidate_observer']['actor_exit_code']==0,
            'post-hoc incident lacks the claimed original native completion')


def publish_timeout(folder, row, image, native_status, error, *, elapsed):
    base=folder.parent/'seed'
    workspace=folder/'actor/workspace'
    path=folder/'candidate.patch'
    require(isinstance(error,subprocess.TimeoutExpired) and error.cmd==expected_command(image,base,workspace)
            and type(error.timeout) in (int,float) and 0<error.timeout<=TIMEOUT
            and math.isfinite(elapsed) and elapsed>=TIMEOUT-0.1
            and file_sha256(EXPORTER)==EXPORTER_SHA,'unrecognized SWE export timeout')
    require(folder==folder.resolve() and row['trial_id']==folder.name
            and native_status in ATTEMPT_STATES and re.fullmatch(r'sha256:[0-9a-f]{64}',image)
            and all(p.is_dir() and p==p.resolve() for p in (base,workspace))
            and not any(exists(folder/p) for p in ('receipt.json','submitted.json','grade')),
            'SWE export timeout conflicts with original seat')
    matrix=folder.parent
    root=matrix.parents[2]
    suffix=hashlib.sha256(row['task'].encode()).hexdigest()[:16]
    require(root.name==RUN and matrix==root/'tasks'/suffix/(RUN+'-'+suffix)
            and row['suite']=='swe-pro-v2-formal','export timeout outside original formal suite')
    master,master_sha,_=json_snapshot(root/'protocol.json')
    local,local_sha,_=json_snapshot(matrix/'protocol.json')
    formal=trial_id(RUN,row)
    require(master_sha==SUITE_SHA and index_plan(master['plan'])[formal]=={**row,'trial_id':formal}
            and local['plan']['run_id']==matrix.name and index_plan(local['plan'])[folder.name]==row
            and local['actors_image']==image and local['effort']==master['effort']=='high',
            'export timeout differs from frozen original protocols')
    partial=stable_file(path)
    logs={key:stable_file(folder/'actor'/('turn-001.'+key)) for key in ('stdout','stderr')}
    detail=dict(schema=1,reason='export_timeout',source='runner_timeout',**partial,native_status=native_status,
                export_timeout_seconds=TIMEOUT,exception_timeout_seconds=error.timeout,export_elapsed_seconds=elapsed,
                observed_unix_ns=time.time_ns(),actor_image=image,base=str(base),workspace=str(workspace),
                command_sha256=command_sha256(image,base,workspace),exporter_sha256=EXPORTER_SHA,native_logs=logs,
                suite_protocol_sha256=master_sha,local_protocol_sha256=local_sha)
    record=dict(trial_id=folder.name,attempt=1,status='unclassified_error',reward=None,cost_usd=None,
                reason='interrupted_before_submission',evidence=str(folder),partial_export=detail)
    publish(folder/'receipt.json',record)
    return record


def export_original(exporter, folder, row, actor_image, native_status):
    started=time.monotonic()
    try:
        exporter(actor_image,folder.parent/'seed',folder/'actor/workspace',folder/'candidate.patch')
    except subprocess.TimeoutExpired as error:
        if row.get('suite')!='swe-pro-v2-formal' or folder.parent.parents[2].name!=RUN:
            raise
        publish_timeout(folder,row,actor_image,native_status,error,elapsed=time.monotonic()-started)
        return False
    return True


def verify_receipt(folder, protocol, row, receipt):
    require(receipt.get('trial_id')==folder.name==row['local_trial_id'] and type(receipt.get('attempt')) is int
            and receipt['attempt']==1 and receipt.get('status')=='unclassified_error'
            and receipt.get('reason')=='interrupted_before_submission' and receipt.get('evidence')==str(folder)
            and all(k in receipt and receipt[k] is None for k in ('reward','cost_usd'))
            and not any(k in receipt for k in ('wiretap_tag','patch_sha256','profile_observed'))
            and not any(exists(folder/p) for p in ('submitted.json','grade')),
            'invalid original interrupted-before-submission disposition')
    detail=receipt.get('partial_export')
    if detail is None:
        require(not exists(folder/'candidate.patch'),'unbound partial patch in interrupted seat')
        return {'reason':'interrupted_before_submission','partial_export':None}
    require(type(detail.get('schema')) is int and detail['schema']==1 and detail.get('reason')=='export_timeout'
            and detail.get('source') in ('runner_timeout','posthoc_adjudication')
            and type(detail.get('export_timeout_seconds')) is int and detail['export_timeout_seconds']==TIMEOUT
            and detail['native_status'] in ATTEMPT_STATES,'invalid SWE export timeout disposition')
    image=protocol['actors_image']
    base=folder.parent/'seed'
    workspace=folder/'actor/workspace'
    require(detail.get('actor_image')==image and re.fullmatch(r'sha256:[0-9a-f]{64}',image)
            and (detail.get('base'),detail.get('workspace'))==(str(base),str(workspace))
            and detail.get('command_sha256')==command_sha256(image,base,workspace),
            'partial export source differs from original matrix, workspace or exporter command')
    partial=stable_file(folder/'candidate.patch')
    require(type(detail.get('bytes')) is int and all(detail.get(k)==v for k,v in partial.items()),
            'partial export bytes/digest differ from original')
    if detail['source']=='runner_timeout':
        elapsed=detail.get('export_elapsed_seconds')
        exception=detail.get('exception_timeout_seconds')
        require(type(elapsed) in (float,int) and math.isfinite(elapsed) and elapsed>=TIMEOUT-0.1
                and type(exception) in (float,int) and 0<exception<=TIMEOUT
                and type(detail.get('observed_unix_ns')) is int and detail['observed_unix_ns']>0
                and detail.get('exporter_sha256')==EXPORTER_SHA and file_sha256(EXPORTER)==EXPORTER_SHA
                and detail.get('suite_protocol_sha256')==SUITE_SHA
                and detail.get('local_protocol_sha256')==row['artifacts']['local_protocol']['sha256'],
                'original runner export-timeout evidence is incomplete')
        for key in ('stdout','stderr'):
            require(detail['native_logs'][key]==stable_file(folder/'actor'/('turn-001.'+key)),
                    'original native diagnostic log differs')
    else:
        verify_posthoc(detail,folder,row,protocol,partial)
    return {'reason':'interrupted_before_submission','partial_export':detail}
