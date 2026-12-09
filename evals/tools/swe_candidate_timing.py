"""Read a formal SWE candidate's observed Docker lifetime as of the ledger cut-off."""
import calendar
from datetime import datetime
import json
import os
import stat

from eval_manifest import index_plan
from swe_candidate_events import ARCHIVE, ID, IMAGE, NATIVE_NAME, PROGRAM, SELECTION_SHA, SUITE_SHA, digest


def cutoff_ns(iso):
    timestamp = datetime.fromisoformat(iso.replace('Z', '+00:00'))
    if timestamp.tzinfo is None:
        raise ValueError('ledger clock lacks timezone')
    return calendar.timegm(timestamp.utctimetuple())*1_000_000_000 + timestamp.microsecond*1_000


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read_at(path, limit):
    """Bound reads to ordinary immutable records published before the requested cut-off."""
    if path != path.resolve():
        raise ValueError('redirected candidate event source')
    try:
        info = path.stat()
    except FileNotFoundError:
        return None
    require(stat.S_ISREG(info.st_mode), 'unexpected candidate event source type')
    if max(info.st_mtime_ns, info.st_ctime_ns)>limit:
        return None
    with path.open('rb') as stream:
        raw = stream.read(16_385)
        opened = os.fstat(stream.fileno())
    require(len(raw)<=16_384, 'oversized candidate event record')
    def fingerprint(item):
        return (item.st_dev,item.st_ino,item.st_size,item.st_mtime_ns,item.st_ctime_ns)
    require(len(raw)==info.st_size and fingerprint(info)==fingerprint(opened)==fingerprint(path.stat())
            and path==path.resolve(), 'candidate event source changed while reading')
    return json.loads(raw), {'path':str(path),'sha256':digest(raw)}


def observation(row, matrix, protocol, suite_sha, selection_sha, archive, limit):
    unseen = {'state':'unobserved','oom_state':'unknown'}
    local_id = row.get('local_trial_id')
    if local_id is None:
        return unseen
    try:
        require(ID.fullmatch(local_id), 'invalid local candidate trial ID')
        directory = archive/'trials'/local_id
        require(directory==directory.resolve() and directory/'oom'==(directory/'oom').resolve(),
                'redirected candidate event directory')
        first = read_at(directory/'start.json',limit)
        if first is None:
            for path in [directory/'die.json', *(directory/'oom').glob('*.json')]:
                if read_at(path,limit) is not None:
                    raise ValueError('candidate event without a recorded start')
            return unseen
        start, start_ref = first
        begin = start['start_ns']
        require(type(begin) is int and begin>0, 'invalid candidate start timestamp')
        if begin>limit:
            return unseen
        require(isinstance(protocol,dict), 'missing verified local candidate protocol')
        local_ref = row['artifacts']['local_protocol']
        local = index_plan(protocol['plan'])[local_id]
        product = row['product']
        require(protocol['plan']['run_id']==matrix.name and local['suite']=='swe-pro-v2-formal'
                and (local['task'],local['product'],local['condition'],local['repeat'])
                ==(row['task'],product,row['model'],1)
                and local_ref['path']==str(matrix/'protocol.json')
                and suite_sha==SUITE_SHA and selection_sha==SELECTION_SHA,
                'candidate seat differs from frozen protocols')
        cid = start['container_id']
        name = start['container_name']
        image = start['image']
        actor = matrix/local_id/'actor'
        expected = dict(task=row['task'], product=product, model=row['model'], trial_id=local_id,
                        suite_trial_id=row['trial_id'], matrix=str(matrix), protocol_sha256=local_ref['sha256'],
                        suite_protocol_sha256=suite_sha, selection_sha256=selection_sha, image=protocol['actors_image'],
                        network=protocol['network'], program=PROGRAM[product], cli_effort='high',
                        workspace=str(actor/'workspace'),home=str(actor/'home'), memory_bytes=2**31,
                        nano_cpus=2_000_000_000,pids_limit=256)
        require(type(start['schema']) is int and start['schema']==1 and ID.fullmatch(cid)
                and NATIVE_NAME.fullmatch(name) and IMAGE.fullmatch(image)
                and protocol['effort']=='high' and expected['network']=='kiana-eval-actors'
                and type(start['host_init_pid']) is int and start['host_init_pid']>0
                and all(start[k]==v for k,v in expected.items()), 'candidate start identity mismatch')
        # The per-seat file is published first and is authoritative. The observer can rebuild its CID index.
        reverse = read_at(archive/'starts'/(cid+'.json'),limit)
        if reverse is not None:
            require(reverse[1]['sha256']==start_ref['sha256'], 'candidate start reverse index mismatch')
        result = {'state':'start_only','container_id':cid,'container_name':name,'host_init_pid':start['host_init_pid'],
                  'start':{'event_ns':begin,'source':start_ref},'start_index':reverse[1] if reverse else None,
                  'die':None,'container_seconds':None,'oom_events':[],'oom_state':'unknown'}
        common = dict(schema=1,container_id=cid,container_name=name,image=image,trial_id=local_id,
                      start_sha256=start_ref['sha256'])
        def event(path, kind):
            source = read_at(path,limit)
            if source is None:
                return None
            value, ref = source
            ns = value['event_ns']
            require(type(ns) is int and ns>begin, 'invalid candidate event timestamp')
            if ns>limit:
                return None
            require(type(value['schema']) is int and value['action']==kind and all(value[k]==v for k,v in common.items()),
                    'candidate event identity or start digest mismatch')
            item = {'event_ns':ns,'source':ref}
            if kind=='die':
                code = value['exit_code']
                require(type(code) is int and 0<=code<=255,'invalid candidate exit code')
                item['exit_code']=code
            else:
                require(path.name==str(ns)+'.json','candidate OOM filename differs from event timestamp')
            return item
        die = event(directory/'die.json','die')
        if die is not None:
            result.update(state='exited',die=die,container_seconds=(die['event_ns']-begin)/1e9)
        for path in sorted((directory/'oom').glob('*.json')):
            entry = event(path,'oom')
            if entry is not None:
                require(die is None or entry['event_ns']<=die['event_ns'], 'candidate OOM after exit')
                result['oom_events'].append(entry)
        result['oom_events'].sort(key=lambda e:e['event_ns'])
        if result['oom_events']:
            result['oom_state']='observed'
        return result
    except (AttributeError, KeyError, OSError, TypeError, ValueError, RuntimeError) as error:
        return {'state':'evidence_issue','oom_state':'unknown','issue':str(error),
                'source_directory':str(archive/'trials'/local_id) if isinstance(local_id,str) and ID.fullmatch(local_id) else None}
