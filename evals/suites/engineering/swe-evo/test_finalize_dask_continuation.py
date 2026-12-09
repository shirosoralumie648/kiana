import fcntl
import hashlib
from itertools import product
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import finalize_dask_continuation as final


def put(path, obj):
    path.parent.mkdir(parents=True,exist_ok=True)
    if isinstance(obj,bytes):
        path.write_bytes(obj)
    else:
        path.write_text(json.dumps(obj))
    return final.sha(path)


class PublishTests(unittest.TestCase):
    def setUp(self):
        temp=tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.data=Path(temp.name)
        d=final.dask_orphan
        self.root=self.data/'runs'/d.RUN
        self.state=self.data/'jobs/dask-native-continuation-dec01'
        source={'base_commit':'base','instance_id':d.TASK,'test_patch':'test\n','image':'org/dask'}
        task=self.data/'datasets/engineering-public-reserve-b/verifier'/d.TASK/'task.json'
        digest=put(task,source)
        labels={'FAIL_TO_PASS':{'f'},'PASS_TO_PASS':{'p'}}
        inputs={'gold':{'test_script':{'sha256':hashlib.sha256(b'eval').hexdigest()}}}
        ctx=patch.object(final,'project_files',return_value=(source,labels,None,inputs))
        ctx.start();self.addCleanup(ctx.stop)
        rec=patch.object(final,'recovered',side_effect=lambda root,plan,j,actor,spec:
                         'timeout' if j['product']=='claude-code' else 'unverified')
        rec.start();self.addCleanup(rec.stop)
        jobs=[];rows=[];before=[];remaining=[];hashes={};normal_count=0;self.score_paths=[]
        for repeat,model,client in product((1,2,3),('workbuddy/deepseek-v4.1-flash',d.MODEL),('kiana','codex','claude-code')):
            tid=f"{d.RUN}__{model.split('/')[-1]}__{client}__r{repeat}"
            j=dict(trial_id=tid,repeat=repeat,model=model,product=client)
            jobs.append(j)
            w=self.root/tid;g=self.root/('grade-'+tid)
            actor=dict(task=d.TASK,product=client,model=model,wiretap_tag=tid,image='img',timeout=5400,
                       prompt_sha256='prompt',base_commit='base',requested_effort='high',effective_effort='high',
                       status='submitted',agent_seconds=11)
            orphan=d.exact(self.root,j)
            conflict=model==d.MODEL and repeat==1 and client in ('codex','claude-code')
            if orphan:
                actor['status']='running'
                self.retained=self.data/'jobs'/d.INCIDENT/'frozen-actors'/tid/'retained-grade.json'
                put(self.retained,{})
            put(w/'receipt.json',actor)
            if orphan or conflict:
                before.append(tid)
                rows.append(dict(**j,resolved=None,on_time_pass=None,status='infra_review',error_type='RuntimeError'))
            if orphan:
                continue
            change=w/'candidate.patch';c=put(change,b'change\n')
            f=final.grading_paths(g,d.TASK)
            put(f['task'],source);put(f['preds'],{d.TASK:{'model_patch':'change\n'}});put(f['merged_patch'],b'test\nchange\n')
            if conflict:
                put(f['upstream_log'],b'>>>>> Patch Apply Failed:\nAll instances run.\n')
                put(f['run_log'],b'Failed to apply patch to container:\n>>>>> Patch Apply Failed:\n')
                hashes[str(change)]=c
                continue
            groups={k:{'success':list(v),'failure':[]} for k,v in labels.items()}
            official={d.TASK:{'resolved':True,'tests_status':groups}}
            sh=put(f['report'],official);put(f['script'],b'eval')
            grade=dict(report=str(f['report']),sha256=sh,resolved=True,tests={k:{'success':1,'failure':0} for k in labels})
            row=dict(**j,status='submitted',grade=grade,resolved=True,on_time_pass=True,patch_sha256=c,seconds=11)
            out=w/'scored.json';s=put(out,row);rows.append(row);self.score_paths.append(out)
            if normal_count<7:
                before.append(tid);hashes[str(change)]=c;hashes[str(out)]=s
            else:
                remaining.append(tid)
            normal_count+=1
        self.plan={'instance':d.TASK,'jobs':jobs,'image':'img','timeout_seconds':5400,'prompt_sha256':'prompt','verifier_sha256':digest}
        ps=put(self.root/'plan.json',self.plan)
        self.adm=self.state/'admission.json'
        pin=put(self.adm,dict(original_run=str(self.root),workers=2,preserve_staged_inputs=True,
                terminal_report_requires_affected_actor_reconciliation=True,plan_sha256=ps,prior_entered=before,
                untouched=remaining,prior_evidence_sha256=hashes))
        pin_mock=patch.dict(d.PINS,admission=pin);pin_mock.start();self.addCleanup(pin_mock.stop)
        self.draft=dict(planned=18,scored=14,on_time_passes=14,rows=rows)
        self.report=self.root/'report.json'
        (self.root/'runner.lock').touch()

    def close(self):
        body=json.dumps(self.draft,indent=3).encode()+b'\n'
        put(self.state/'pending-report.json',body)
        put(self.state/'queue-finished.json',dict(native_return_code=1,pending_final_reconciliation=True))
        return body

    def test_waits_for_both_host_reviews_and_original_queue_then_no_replace(self):
        self.assertEqual(final.tick(self.data)['status'],'waiting_for_queue')
        self.retained.unlink()
        self.assertEqual(final.tick(self.data)['status'],'waiting_for_host_reviews')
        put(self.retained,{})
        body=self.close()
        with (self.root/'runner.lock').open() as holder:
            fcntl.flock(holder,fcntl.LOCK_EX)
            self.assertEqual(final.tick(self.data)['status'],'waiting_for_queue_lock')
        self.assertEqual(final.tick(self.data,True)['status'],'verified')
        self.assertFalse(self.report.exists())
        self.assertEqual(final.tick(self.data)['status'],'published')
        self.assertEqual(self.report.read_bytes(),body)
        self.assertEqual(final.tick(self.data)['status'],'already_published')
        self.report.write_bytes(b'other final')
        with self.assertRaisesRegex(ValueError,'refusing to replace'):
            final.tick(self.data)
        self.assertEqual(self.report.read_bytes(),b'other final')

    def test_rejects_source_drift_duplicates_and_misattributed_infra(self):
        self.draft['rows'][1]=self.draft['rows'][0]
        self.close()
        with self.assertRaisesRegex(ValueError,'ordered'):
            final.tick(self.data)
        self.score_paths[0].write_text('changed')
        with self.assertRaisesRegex(ValueError,'original scored row'):
            final.tick(self.data)
        self.assertFalse(self.report.exists())

    def test_raw_official_test_labels_are_checked_beyond_saved_counts(self):
        self.close()
        row=self.draft['rows'][-1]
        p=Path(row['grade']['report'])
        obj=final.doc(p);obj[final.dask_orphan.TASK]['tests_status']['FAIL_TO_PASS']['success']=['another-test']
        row['grade']['sha256']=put(p,obj)
        put(self.root/row['trial_id']/'scored.json',row)
        self.close()
        with self.assertRaisesRegex(ValueError,'unexpected official label'):
            final.tick(self.data)
        self.assertFalse(self.report.exists())

    def test_matrix_totals_and_unverified_infra_cannot_close(self):
        self.draft['on_time_passes']=15
        self.close()
        with self.assertRaisesRegex(ValueError,'totals'):
            final.tick(self.data)
        self.draft['on_time_passes']=14
        self.close()
        row=next(r for r in self.draft['rows'] if r['status']=='infra_review'
                 and not final.dask_orphan.exact(self.root,r))
        f=final.grading_paths(self.root/('grade-'+row['trial_id']),final.dask_orphan.TASK)
        put(f['upstream_log'],b'unexplained interruption')
        with self.assertRaisesRegex(ValueError,'unclassified'):
            final.tick(self.data)
        self.assertFalse(self.report.exists())


if __name__=='__main__':
    unittest.main()
