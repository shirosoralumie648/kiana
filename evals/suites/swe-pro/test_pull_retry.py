"""Check the normal scheduler and recovery handoff without a registry, Docker, or model."""
import hashlib
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import image_acquisition
import pull_retry
import recover_queue
import run_suite as runner


def put(path,value):
    path.parent.mkdir(parents=True,exist_ok=True)
    path.write_text(json.dumps(value))


class PullRetryTests(unittest.TestCase):
    def setUp(self):
        d=TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.root=Path(d.name)
        self.image=runner.REGISTRY+'@sha256:'+'a'*64
        self.row={'id':'task','task_tree':'tree','split':'formal'}
        self.work=self.root/'tasks/w'
        self.matrix=self.work/'native'
        self.work.mkdir(parents=True)
        self.args=SimpleNamespace(output=self.root,wiretap_root=self.root/'trace',reuse_controls=[],image_pull_timeout=8901,
            reserve_gib=0,data_reserve_gib=0,docker_disk=self.root)
        self.task=dict(row=self.row,image=self.image,work=self.work,matrix=self.matrix,tag='actor',meta={},external=None)
        self.cmd=['docker','pull','--platform','linux/amd64',self.image]
        self.state=dict(status='infrastructure_review',matrix=str(self.matrix),updated_at_unix=100.,
                        error='TimeoutExpired: '+str(subprocess.TimeoutExpired(self.cmd,1799.999970195)))

    def receipt(self,n,status,finished=50):
        rec=dict(attempt=n,stage='image_pull',image=self.image,timeout_seconds=7200,started_at_unix=1.,
            finished_at_unix=None if status=='running' else finished,status=status,
            returncode={'running':None,'timeout':None,'succeeded':0,'transient_error':1,'permanent_error':1}[status])
        put(self.work/'image-pull'/f'attempt-{n:03d}.json',rec)

    def admit(self,state=None,bind=False):
        return runner.pull_admission(self.row,self.image,self.work,self.matrix,self.args,
                                     self.state if state is None else state,bind=bind)

    def test_exact_legacy_pull_recognized_only_for_frozen_digest_platform_and_stage(self):
        self.assertEqual(pull_retry.legacy_timeout(self.state,self.image),1799.999970195)
        for command in (['docker','start','-a','container'],self.cmd+['--other'],self.cmd[:-1]+['other'],
                        ['docker','pull','--platform','linux/arm64',self.image]):
            state={**self.state,'error':'TimeoutExpired: '+str(subprocess.TimeoutExpired(command,1800))}
            self.assertIsNone(self.admit(state))
        self.assertEqual(recover_queue.eligibility(self.task,self.state,self.args),'pull_retry')
        self.assertTrue(recover_queue.waitable_backfill(self.state,'pull_retry'))
        self.assertFalse(recover_queue.waitable_backfill(self.state,'verifier_upgrade'))

    def test_timeout_and_transient_only_two_additional_pulls_across_restarts(self):
        self.assertEqual(self.admit(bind=True)['prior_pull_attempts'],1)
        witness=self.work/'image-pull/legacy-timeout.json'
        old=json.loads(witness.read_text())
        self.assertIsNone(old['started_at_unix'])
        self.assertEqual(old['observed_timeout_seconds'],1799.999970195)
        self.receipt(1,'transient_error')
        self.assertEqual(self.admit({'status':'image_pull_transient_error'})['disposition'],'retry')
        self.receipt(2,'timeout')
        stopped=self.admit({'status':'image_pull_timeout'})
        self.assertEqual((stopped['disposition'],stopped['prior_pull_attempts']),('exhausted',3))
        with patch.object(runner,'execute') as execute:
            state=runner.run_task(self.row,self.image,{},self.work,self.matrix,'tag',self.args,lambda x:None,self.state)
        self.assertEqual(state['status'],'image_pull_retries_exhausted')
        execute.assert_not_called()
        self.assertEqual(old,json.loads(witness.read_text()))

    def test_success_resets_history_and_does_not_prevent_normal_scoring(self):
        self.receipt(1,'timeout')
        self.receipt(2,'succeeded')
        self.assertIsNone(self.admit({'status':'awaiting_disk'}))
        self.receipt(3,'timeout')
        self.assertEqual(self.admit({'status':'image_pull_timeout'})['prior_pull_attempts'],1)

    def test_no_retry_for_controls_or_candidate_evidence_and_no_attempt_overwrite(self):
        for kind in ('control','native','trace','registered_control'):
            with self.subTest(kind=kind), TemporaryDirectory(dir=self.root) as tmp:
                base=Path(tmp); work=base/'work'; matrix=work/'native'; trace=base/'trace'
                args=SimpleNamespace(wiretap_root=trace,reuse_controls=[])
                state={**self.state,'matrix':str(matrix)}
                if kind=='control':
                    put(work/'controls/attempt-001/nop/result.json',dict(verified=False))
                if kind=='native':
                    (matrix/'seed').mkdir(parents=True)
                if kind=='trace':
                    trials=runner.generate_plan(dict(run_id=matrix.name,products=runner.PRODUCTS,suites=[dict(
                        suite='swe-pro-v2-formal',tasks=['task'],conditions=runner.MODELS,repeats=1)]))['trials']
                    (trace/(trials[0]['product']+'__'+trials[0]['trial_id'])).mkdir(parents=True)
                if kind=='registered_control':
                    args.reuse_controls.append(base/'shared')
                    put(base/'shared/oracle/result.json',dict(task='task',image=self.image,verified=False))
                outcome=runner.pull_admission(self.row,self.image,work,matrix,args,state)
                self.assertEqual(outcome['disposition'],'review')
                self.assertFalse((work/'image-pull').exists())

    def test_fresh_backoff_and_unrelated_infra_errors_do_not_spin(self):
        self.receipt(1,'transient_error',finished=1000)
        with patch.object(pull_retry.time,'time',return_value=1002):
            d=self.admit({'status':'image_pull_transient_error'})
            self.assertEqual((d['disposition'],d['eligible_at_unix']),('backoff',1060))
        other={**self.state,'error':'RuntimeError: conflicting image ownership'}
        self.assertEqual(self.admit(other)['disposition'],'review')
        self.receipt(2,'permanent_error')
        self.assertEqual(self.admit({'status':'image_pull_review'})['disposition'],'review')
        self.receipt(3,'running')
        self.assertEqual(self.admit({})['disposition'],'review')

    def test_full_and_targeted_preserve_legacy_before_overwriting_state(self):
        for is_queue in (True,False):
            with self.subTest(is_queue=is_queue), TemporaryDirectory(dir=self.root) as tmp:
                args=SimpleNamespace(output=Path(tmp),wiretap_root=Path(tmp)/'trace',reuse_controls=[])
                work=Path(tmp)/'work'; matrix=work/'native'
                state={**self.state,'matrix':str(matrix)}
                if is_queue:
                    put(args.output/'queue.json',{'task':state})
                else:
                    put(work/'targeted_run.json',{**state,'task':'task','image':self.image})
                captured=[]
                def save(value):
                    captured.append(value)
                    self.assertTrue((work/'image-pull/legacy-timeout.json').is_file())
                with patch.object(runner,'execute',return_value={'status':'observed'}):
                    outcome=runner.run_task(self.row,self.image,{},work,matrix,'tag',args,save,{})
                self.assertEqual(outcome['status'],'observed')
                self.assertEqual(captured[0]['status'],'running_controls_or_matrix')

    def test_configured_pull_timeout_is_separate_from_candidate_timeout(self):
        self.args.timeout=3000
        with patch.object(runner,'claim_images',return_value={}),patch.object(runner,'retire',return_value=[]), \
                patch.object(runner,'image_info',return_value=None),patch.object(image_acquisition,'pull',
                return_value=dict(status='timeout',attempt=1)) as pull:
            result=runner.execute(self.row,self.image,{'compressed_layer_bytes':1},self.work,self.matrix,'tag',self.args)
        self.assertEqual(result['status'],'image_pull_timeout')
        pull.assert_called_once_with(self.work,self.image,8901)
        self.assertEqual(self.args.timeout,3000)
        self.assertEqual(image_acquisition.DEFAULT_PULL_TIMEOUT,7200)


if __name__=='__main__':
    unittest.main()
