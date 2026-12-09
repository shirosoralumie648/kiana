from datetime import datetime,timezone
import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import dask_orphan as orphan
import formal_report
import seal_formal


def write(path,obj):
    path.parent.mkdir(parents=True,exist_ok=True)
    raw=json.dumps(obj).encode()
    path.write_bytes(raw)
    return hashlib.sha256(raw).hexdigest()


class RecoveryTests(unittest.TestCase):
    def setUp(self):
        tmp=tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.data=Path(tmp.name)
        self.root=self.data/'runs'/orphan.RUN
        self.incident=self.data/'jobs'/orphan.INCIDENT
        self.pins={}
        self.actors={}
        pin=patch.dict(orphan.PINS,self.pins,clear=True)
        pin.start();self.addCleanup(pin.stop)
        products=('claude-code','kiana')
        jobs=[dict(product=p,model=orphan.MODEL,repeat=2,trial_id=orphan.RUN+'__glm-5.3-flash__'+p+'__r2') for p in products]
        controls=[]
        for resolved in (True,False):
            path=self.data/f'{resolved}.json';sha=write(path,{orphan.TASK:{'resolved':resolved}})
            controls.append(dict(resolved=resolved,report=str(path),sha256=sha))
        plan=dict(instance=orphan.TASK,stage='formal',effort='high',image='frozen',timeout_seconds=5400,
                  prompt_sha256='prompt',files={'run_candidate.py':'export'},controls=controls,jobs=jobs)
        plan_sha=write(self.root/'plan.json',plan)
        self.set_pin('admission',self.data/'jobs/dask-native-continuation-dec01/admission.json',
                     dict(original_run=str(self.root),plan_sha256=plan_sha,prior_entered=[j['trial_id'] for j in jobs],
                          untouched=[],terminal_report_requires_affected_actor_reconciliation=True))
        trace=[]
        start=1796100000.0
        upper=start+5400;paused=upper+109.2
        for j in jobs:
            p,tid=j['product'],j['trial_id'];w=self.root/tid
            actor=dict(task=orphan.TASK,image='frozen',requested_effort='high',effective_effort='high',
                       prompt_sha256='prompt',model=orphan.MODEL,product=p,wiretap_tag=tid,status='running',timeout=5400,reward=None)
            receipt=write(w/'receipt.json',actor)
            self.actors[p]=(j,actor)
            b=self.incident/'frozen-actors'/tid
            b.mkdir(parents=True);change=b/'retained-workspace.patch';change.write_bytes(b'late artifact')
            cap=dict(trial=tid,original_receipt=str(w/'receipt.json'),original_receipt_sha256=receipt,
                     workspace=str(w/'actor/workspace'),seed=str(w/'tmp1'),native_image='frozen',exporter_sha256='export',
                     patch_bytes=change.stat().st_size,patch_sha256=hashlib.sha256(change.read_bytes()).hexdigest(),
                     sampled_unix=paused+100,observed_container_states=['a'*64+' true'] if p=='claude-code' else [])
            self.set_pin(p,b/'capture.json',cap)
            samp=dict(trace=tid,first_after=None)
            for t,side in [(3,'last_before'),(4,'first_after')]:
                if p=='kiana' and side=='first_after':
                    continue
                f=self.data/'wiretap/isolated-actors-dec01'/tid/f'turn-{t:04d}.meta.json'
                sha=write(f,dict(trial_id=tid,turn=t,status_code=200))
                samp[side]=dict(path=str(f),sha256=sha,turn=t,http_status=200)
            trace.append(samp)
            if p=='claude-code':
                d=dict(trial=tid,actor_receipt_path=str(w/'receipt.json'),running_receipt_sha256=receipt,
                       native_start_utc=datetime.fromtimestamp(start,timezone.utc).strftime('%Y-%m-%dT%H:%M:%S.%fZ'),
                       image='frozen',container='a'*64,deadline_upper_unix=upper,observed_running_unix=upper+108,
                       paused_unix=paused,late_freeze_seconds=paused-upper,time_limit_seconds=5400)
                self.deadline=self.incident/'dask-glm-claude-r2-deadline.json'
                self.set_pin('deadline',self.deadline,d)
                self.stat=self.incident/'dask-glm-claude-r2-postdeadline-stat.json'
                self.set_pin('postdeadline',self.stat,dict(freeze_record_sha256=orphan.PINS['deadline'],
                             workspace=cap['workspace'],processes=['100 10 Ssl claude'],
                             files=[dict(mtime_ns=int((upper+2)*1e9),ctime_ns=int((upper+2)*1e9))],
                             sampled_unix=paused+1))
        self.set_pin('incident',self.incident/'boundary.json',dict(kind='evaluation_infrastructure_incident',
                     pre_recovery_tcp='ECONNREFUSED',health={'ok':True},exact_outage_start_unix=None,boundary_traces=trace))

    def set_pin(self,k,path,obj):
        orphan.PINS[k]=write(path,obj)

    def rows(self):
        return {r['product']:r for r in formal_report.public_rows(self.root,formal_report.Snapshot(),{},0,reserved=True)}

    def test_original_wall_clock_is_separate_from_retained_output(self):
        rows=self.rows()
        self.assertEqual(rows['claude-code']['status'],'timeout')
        self.assertEqual(rows['kiana']['status'],'unverified')
        for row in rows.values():
            self.assertTrue(seal_formal.reviewed_public_cell(row,self.root/'report.json'))
            self.assertEqual(row['raw_status'],'running')
            self.assertFalse(row['timed_submission_proven'])
            self.assertEqual(row['product_causality'],'unverified')
            self.assertNotIn('patch',row['artifacts'])
            altered={**row,'status':'failed'}
            with self.assertRaises(ValueError):
                seal_formal.reviewed_public_cell(altered,self.root/'report.json')

    def test_late_patch_cannot_become_a_timed_submission(self):
        row=self.rows()['claude-code']
        row['artifacts']['patch']=row['artifacts']['dask_orphan_retained_patch']
        with self.assertRaises(ValueError):
            seal_formal.reviewed_public_cell(row,self.root/'report.json')
        s=json.loads(self.stat.read_bytes())
        s['files'][0]['mtime_ns']=0
        self.set_pin('postdeadline',self.stat,s)
        self.assertEqual(self.rows()['claude-code']['status'],'stale')
        self.assertEqual(self.rows()['kiana']['status'],'unverified')

    def test_spliced_receipt_or_altered_incident_trace_cannot_close(self):
        j,actor=self.actors['kiana'];tid=j['trial_id']
        p=self.root/tid/'receipt.json'
        write(p,dict(actor,status='submitted',reward=1))
        self.assertEqual(self.rows()['kiana']['status'],'stale')
        write(p,actor)
        trace=self.data/'wiretap/isolated-actors-dec01'/tid/'turn-0003.meta.json'
        write(trace,dict(trial_id='other',turn=3,status_code=200))
        self.assertEqual(self.rows()['kiana']['status'],'stale')


if __name__=='__main__':
    unittest.main()
