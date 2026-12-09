from pathlib import Path
import hashlib
import json
import tempfile
import unittest

import calibration_report
from eval_manifest import generate_plan, trial_id
import formal_report
from swe_preparation import REGISTRY, image_clock, preparation_summary


class PreparationTests(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root=Path(self.tmp.name)/'suite'
        self.trace=Path(self.tmp.name)/'trace'
        self.trace.mkdir()
        self.digest='sha256:'+'a'*64
        self.image=REGISTRY+'@'+self.digest
        self.key='test-project'
        self.split='swe-pro-v2-formal'
        self.plan=generate_plan(dict(run_id=self.root.name,products=list(formal_report.PRODUCTS),
                                    suites=[dict(suite=self.split,tasks=[self.key],conditions=list(formal_report.MODELS),repeats=1)]))
        self.put(self.root/'protocol.json',dict(plan=self.plan,effort='high',images={self.key:self.digest},external_matrices={}))
        short=hashlib.sha256(self.key.encode()).hexdigest()[:16]
        self.work=self.root/'tasks'/short
        self.matrix=self.work/(self.root.name+'-'+short)
        cmd=['docker','pull','--platform','linux/amd64',self.image]
        self.state=dict(status='infrastructure_review',updated_at_unix=10,matrix=str(self.matrix),
                        error=f"TimeoutExpired: Command '{cmd}' timed out after 1799.999970195 seconds")
        self.put(self.root/'queue.json',{self.key:self.state})

    @staticmethod
    def put(path,record):
        path.parent.mkdir(parents=True,exist_ok=True)
        path.write_text(json.dumps(record))

    def rows(self):
        return list(formal_report.swe_rows(self.root,formal_report.Snapshot(),{},suite=self.split,wiretap_root=self.trace))

    def test_clock_keeps_individual_acquisitions_and_legacy_unknown(self):
        pull=dict(attempt=1,image=self.image,stage='image_pull',timeout_seconds=7200,
                  started_at_unix=10,finished_at_unix=15,status='succeeded',returncode=0)
        self.put(self.work/'image-pull/attempt-001.json',pull)
        base=dict(schema=1,stage='prefetch_cache_import',task=self.key,image=self.image,window_sha256='a'*64,
                  started_at_unix=11,finished_at_unix=13,status='not_ready',producer_exit=None,loader_exit=None)
        folder=self.work/'cache-import'
        self.put(folder/'attempt-00000000000000000001.json',base)
        loaded={**base,"status":"succeeded","producer_exit":0,"loader_exit":0,
                "inspection":dict(canonical_digest=self.image,platform='linux/amd64',image_id=self.digest)}
        self.put(folder/'attempt-00000000000000000002.json',loaded)
        history=self.rows()[0]['preparation']['history']
        clock=image_clock(self.work,self.key,self.image,formal_report.Snapshot(),history)
        self.assertEqual(clock['issues'],[])
        self.assertCountEqual([(r['method'],r['status'],r['seconds']) for r in clock['events']],
                              [('registry_pull','succeeded',5),('registry_pull','timeout',None),
                               ('cache_import','not_ready',2),('cache_import','succeeded',2)])
        for event in clock['events']:
            path=Path(event['evidence']['path'])
            self.assertEqual(event['evidence']['sha256'],hashlib.sha256(path.read_bytes()).hexdigest())

    def test_clock_preserves_open_or_missing_receipts_and_rejects_misbound_imports(self):
        def read():
            return image_clock(self.work,self.key,self.image,formal_report.Snapshot())
        self.assertEqual(read(),{'events':[],'issues':[]})
        path=self.work/'cache-import/attempt-00000000000000000001.json'
        base=dict(schema=1,stage='prefetch_cache_import',task=self.key,image=self.image,window_sha256='a'*64,
                  started_at_unix=10,finished_at_unix=None,status='loading',producer_exit=None,loader_exit=None)
        self.put(path,base)
        self.assertIsNone(read()['events'][0]['seconds'])
        for changed in (dict(task='other'),dict(finished_at_unix=9,status='not_ready'),
                        dict(status='succeeded',finished_at_unix=11,producer_exit=0,loader_exit=0,
                             inspection=dict(canonical_digest=self.image,platform='linux/arm64',image_id=self.digest)),
                        dict(status='stream_failed',finished_at_unix=11,producer_exit=0,loader_exit=0)):
            self.put(path,{**base,**changed})
            result=read()
            self.assertTrue(result['issues'])
            self.assertFalse(result['events'])

    def test_confirmed_pull_timeout_annotates_formal_and_calibration_without_changing_status(self):
        rows=self.rows()
        self.assertEqual(formal_report.summarize(rows)['by_status'],{'missing':6})
        self.assertEqual(formal_report.summarize(rows)['timeout'],0)
        self.assertEqual(preparation_summary(rows)[0]['blocked_cells'],6)
        self.assertEqual(rows[0]['preparation']['history'][0]['timeout_seconds'],1799.999970195)
        self.assertFalse(any(r['observed'] for r in formal_report.paired(rows)))
        cal=calibration_report.supplied_rows(iter(rows),[dict(r) for r in rows],self.root/'protocol.json',formal_report.Snapshot())
        self.assertEqual(calibration_report.summary(cal)['by_status'],{'planned':6})
        self.assertTrue(all(not r['dispatched'] and r['preparation']['current_block'] for r in cal))
        self.assertIn('冻结镜像拉取超时','\n'.join(formal_report.preparation_markdown(preparation_summary(cal))))
        # A stray trace may represent real activity even before any local protocol is committed.
        t=self.plan['trials'][0]
        (self.trace/(t['product']+'__'+trial_id(self.matrix.name,t))).mkdir()
        summary=preparation_summary(self.rows())[0]
        self.assertEqual((summary['blocked_cells'],summary['candidate_or_control_evidence']),(0,'native_request_evidence'))

    def test_historical_timeout_survives_queue_replacement_and_successful_retry(self):
        hist=self.work/'image-pull'
        self.put(hist/'legacy-timeout.json',dict(task=self.key,image=self.image,stage='image_pull',status='timeout',
                 observed_timeout_seconds=1799.99,source_record_sha256='b'*64))
        self.put(self.root/'queue.json',{self.key:dict(status='running_controls_or_matrix',matrix=str(self.matrix))})
        self.put(hist/'attempt-001.json',dict(image=self.image,stage='image_pull',attempt=1,started_at_unix=12,
                 finished_at_unix=15,timeout_seconds=3000,status='succeeded',returncode=0))
        group=preparation_summary(self.rows())[0]
        self.assertEqual(group['blocked_cells'],0)
        self.assertEqual([r['status'] for r in group['history']],['timeout','succeeded'])
        self.assertTrue(all(Path(r['evidence']['path']).is_file() for r in group['history']))

    def test_structured_timeout_and_unrelated_subprocess_or_image(self):
        bad=self.state.copy()
        bad['error']=bad['error'].replace(self.digest,'sha256:'+'f'*64)
        self.put(self.root/'queue.json',{self.key:bad})
        self.assertFalse(preparation_summary(self.rows()))
        self.put(self.root/'queue.json',{self.key:{**self.state,'error':"TimeoutExpired: Command '['docker', 'start', '-a', 'id']' timed out after 3000 seconds"}})
        self.assertFalse(preparation_summary(self.rows()))
        self.put(self.root/'queue.json',{self.key:{'matrix':str(self.matrix),'status':'image_pull_timeout'}})
        hist=self.work/'image-pull'
        self.put(hist/'attempt-001.json',dict(image=self.image,stage='image_pull',attempt=1,started_at_unix=12,
                 finished_at_unix=15,timeout_seconds=3,status='timeout',returncode=None))
        self.assertEqual(preparation_summary(self.rows())[0]['blocked_cells'],6)
        d=self.work/'controls'/'attempt-001';d.mkdir(parents=True)
        self.assertEqual(preparation_summary(self.rows())[0]['blocked_cells'],0)


if __name__=='__main__':
    unittest.main()
