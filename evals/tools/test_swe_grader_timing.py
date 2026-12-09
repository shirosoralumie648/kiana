import hashlib
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import formal_usage
import swe_grader_timing as timing


def write(path, body):
    raw = body if isinstance(body,bytes) else json.dumps(body).encode()
    path.parent.mkdir(parents=True,exist_ok=True)
    path.write_bytes(raw)
    return {'path':str(path),'sha256':hashlib.sha256(raw).hexdigest()}


class GraderTimingTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        run = root/'runs/swe-pro-six-high-suite-dec01'
        matrix = run/'tasks/work/matrix'
        tid,cid='1'*64,'a'*64
        self.out=matrix/tid
        self.archive=root/'reports/swe-original-grader-clocks-v1'
        task,model,product,image='repo-issue','fixture/model','codex','registry@sha256:'+'b'*64
        trial={'trial_id':tid,'task':task,'condition':model,'product':product}
        pr=write(matrix/'protocol.json',{'official_image':image,'plan':{'trials':[trial]}})
        patch=write(self.out/'candidate.patch',b'a patch')
        sub=write(self.out/'submitted.json',dict(model=model,product=product,patch_sha256=patch['sha256'],
                  tag=product+'__'+tid,status='submitted',actor_seconds=7))
        invocation=write(self.out/'grade/invocation.json',dict(kind='patch',task=task,image=image))
        grade=write(self.out/'grade/result.json',dict(consistent=True,exit_code=1,reward=0))
        log=write(self.out/'grade/verifier.log',b'verifier stdout')
        self.row=dict(run=str(run),local_trial_id=tid,task=task,product=product,model=model,track='swe',
                      artifacts=dict(patch=patch,grade=grade,local_protocol=pr))
        self.receipt=dict(trial_id=tid,wiretap_tag=product+'__'+tid,patch_sha256=patch['sha256'],
                          evidence=grade['path'],actor_status='submitted',reward=0)
        start=dict(schema=2,container_id=cid, start_event_ns=4_000_000_000,matrix=str(matrix),trial_id=tid,
                   task=task,image=image,patch_sha256=patch['sha256'],submission_sha256=sub['sha256'],
                   invocation_sha256=invocation['sha256'], logger_pid=31,logger_start_ticks=42,
                   invocation_identity={'dev':1,'ino':8},verifier_log_identity={'dev':1,'ino':9})
        self.start=self.archive/'starts'/(cid+'.json')
        supported=write(self.start,start)
        self.end=self.archive/'trials'/tid/(cid+'.json')
        write(self.end,dict(**start,start_record_sha256=supported['sha256'],die_event_ns=7_500_000_000,exit_code=1,
                           verifier_log_sha256=log['sha256'],verifier_log_bytes=len(b'verifier stdout')))

    def measure(self):
        return formal_usage.actor_timing(self.row,self.receipt,self.out)

    def test_reader_keeps_candidate_and_actual_original_grader_clocks_separate(self):
        got=self.measure()
        self.assertEqual(got['runner_actor_envelope_seconds'],7)
        self.assertEqual(got['independent_evaluation_envelope_seconds'],3.5)
        self.assertEqual(got['swe_verifier_clock']['container_exit']['path'],str(self.end))

    def test_missing_clock_is_unknown_and_extra_clock_is_ambiguous(self):
        raw=self.end.read_bytes()
        self.end.unlink()
        self.assertNotIn('independent_evaluation_envelope_seconds',self.measure())
        self.end.write_bytes(raw)
        (self.end.parent/('b'*64+'.json')).write_bytes(raw)
        self.assertIn('multiple',self.measure()['swe_verifier_timing_issue'])

    def test_grader_log_changed_or_official_result_changed(self):
        (self.out/'grade/verifier.log').write_bytes(b'other log')
        self.assertIn('swe_verifier_timing_issue',self.measure())
        (self.out/'grade/verifier.log').write_bytes(b'verifier stdout')
        self.row['artifacts']['grade']['sha256']='0'*64
        self.assertIn('swe_verifier_timing_issue',self.measure())

    def test_other_product_and_wrong_exit_do_not_acquire_a_clock(self):
        self.row['model']='other'
        self.assertNotIn('independent_evaluation_envelope_seconds',self.measure())
        self.row['model']='fixture/model'
        end=json.loads(self.end.read_bytes())
        write(self.end,dict(end,exit_code=0))
        self.assertIn('swe_verifier_timing_issue',self.measure())
