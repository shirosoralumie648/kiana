from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import run_public_rechecks as runner


class PublicRechecks(unittest.TestCase):
    def setUp(self):
        area=TemporaryDirectory()
        self.addCleanup(area.cleanup)
        self.data=Path(area.name)
        self.root=self.data/'runs/master'
        self.state=self.root/'upstream-network-rechecks'
        self.state.mkdir(parents=True)
        (self.state/'.lock').touch()
        self.selection=self.data/'selection.json'
        self.tasks=[{'id':f'task-{n:02}','split':'calibration' if n in {0,11,22,33,44,55} else 'formal'} for n in range(66)]
        self.selection.write_bytes(runner.encoded({'tasks':self.tasks}))
        self.protocol={'images':{x['id']:'sha256:'+'1'*64 for x in self.tasks},'network':'kiana-eval-actors',
                       'tools_image':'tools','gateway':'http://frozen','timeout':3000}
        self.proto_bytes=runner.encoded(self.protocol)
        (self.root/'protocol.json').write_bytes(self.proto_bytes)
        self.policy={'workers':3,'registry_pull_timeout':7200,'profile':'upstream-public','actor_network':self.protocol['network'],
                     'selection_sha256':runner.sha(self.selection.read_bytes()),'suite_sha256':runner.sha(self.proto_bytes)}
        policy=runner.encoded(self.policy)
        (self.state/'policy.json').write_bytes(policy)
        self.old=runner.encoded({'schema':1,'old_snapshot':True,'scanned_unix':3})
        (self.state/'scan.json').write_bytes(self.old)
        self.candidates=[]
        self.mod(runner.review,'ROOT',self.root)
        self.mod(runner.review,'SELECTION',self.selection)
        self.mod(runner.review,'SOURCE',self.data/'source')
        self.mod(runner.review,'IMAGE_LOCK',self.data/'images')
        self.mod(runner.review,'TRACE',self.data/'trace')
        self.mod(runner,'CACHE',self.data/'cache')
        self.mod(runner,'POLICY_SHA256',runner.sha(policy))
        self.mod(runner.review,'scan',self.scan)

    def mod(self,obj,name,value):
        p=patch.object(obj,name,value)
        p.start()
        self.addCleanup(p.stop)

    def scan(self,root):
        eligible=[]
        rest=[]
        for row in self.tasks:
            task=row['id']
            if task not in self.candidates:
                rest.append({'task':task,'split':row['split'],'reason':'no controls'})
                continue
            proof=dict(task=task,stage='v2_gold_and_noop_both_zero_before_first_actor',schema=1,
                       image=runner.review.REGISTRY+'@'+self.protocol['images'][task],suite_protocol_sha256=self.policy['suite_sha256'],
                       native_candidate_evidence=False,wire_requests_observed=False)
            digest=runner.review.proof_sha(proof)
            argv=[sys.executable,'-B',str(runner.RUNNER),'--output',str(root),'--checkout',str(runner.review.SOURCE),
                  '--image-lock',str(runner.review.IMAGE_LOCK),'--wiretap-root',str(runner.review.TRACE),'--tools-image','tools',
                  '--network','kiana-eval-actors','--base-url','http://frozen','--timeout','3000','--only-task',task,
                  '--retry-controls','--verifier-profile','upstream-public','--public-review-sha256',digest]
            eligible.append({'proof':proof,'task':task,'split':row['split'],'proof_sha256':digest,'argv':argv})
        return {'mode':'review_only','schema':1,'planned_tasks':66,'eligible':eligible,'excluded':rest}

    def test_readonly_check_never_writes_even_when_ready(self):
        self.candidates=['task-01','task-11']
        before={p:p.read_bytes() for p in self.state.iterdir()}
        stream=io.StringIO()
        with redirect_stdout(stream),patch.object(runner.subprocess,'run',side_effect=AssertionError('dispatch during check')):
            self.assertEqual(runner.main(['--check']),0)
        self.assertEqual(before,{p:p.read_bytes() for p in self.state.iterdir()})
        record=json.loads(stream.getvalue())
        self.assertEqual(record['ready'],2)
        self.assertEqual(record['ready_argv'][0][record['ready_argv'][0].index('--only-task')+1],'task-11')

    def test_policy_selection_and_suite_are_bound_before_scanning(self):
        self.selection.write_bytes(b'{}')
        with self.assertRaisesRegex(ValueError,'selection or suite'):
            runner.inspect(self.root)
        (self.state/'policy.json').write_bytes(b'{}')
        with self.assertRaisesRegex(ValueError,'policy digest'):
            runner.inspect(self.root)

    def test_uses_trusted_review_argv_and_original_ids_then_resumes_without_repeating(self):
        self.candidates=['task-01','task-11']
        execute=Mock(return_value=SimpleNamespace(returncode=1))
        with runner.owner(self.state) as lock:
            first=runner.step(self.root,self.state,lock,execute)
            next_=runner.step(self.root,self.state,lock,execute)
            empty=runner.step(self.root,self.state,lock,execute)
            with runner.owner(self.state) as contender:
                self.assertIsNone(contender)
        self.assertEqual([first['launched'],next_['launched']],['task-11','task-01'])
        self.assertEqual(empty['ready'],0)
        self.assertEqual(execute.call_count,2)
        self.assertEqual(execute.call_args.args[0][-6:],['--workers','3','--image-pull-timeout','7200','--prefetch-cache',str(runner.CACHE)])
        self.assertTrue((self.state/'scan-history'/(runner.sha(self.old)+'.json')).is_file())
        for tid in self.candidates:
            out=runner.attempt_dir(self.state,tid)
            self.assertEqual(runner.read(out/'registration.json')['source']['proof']['task'],tid)
            self.assertEqual(runner.read(out/'result.json')['exit_code'],1)

    def test_uncertain_child_start_preserves_single_reservation(self):
        self.candidates=['task-01']
        with runner.owner(self.state) as lock:
            with self.assertRaises(OSError):
                runner.step(self.root,self.state,lock,Mock(side_effect=OSError('child start uncertain')))
            replay=Mock()
            result=runner.step(self.root,self.state,lock,replay)
        self.assertEqual(result['ready'],0)
        replay.assert_not_called()
        path=runner.attempt_dir(self.state,'task-01')
        self.assertTrue((path/'registration.json').is_file())
        self.assertFalse((path/'result.json').exists())

    def test_scanner_cannot_inject_additional_flags_or_change_review_hash(self):
        self.candidates=['task-01']
        item=self.scan(self.root)['eligible'][0]
        item['argv']+=['--network','bridge']
        with self.assertRaisesRegex(ValueError,'unexpected command'):
            runner.command(item,self.root,self.policy,self.protocol)
        item['proof']['wire_requests_observed']=True
        with self.assertRaisesRegex(ValueError,'admission'):
            runner.command(item,self.root,self.policy,self.protocol)

    def test_watch_waits_for_old_owner_without_scanning_or_dispatch(self):
        with runner.owner(self.state) as old:
            self.assertIsNotNone(old)
            with redirect_stdout(io.StringIO()),patch.object(runner,'step',side_effect=AssertionError('overlap')), \
                    patch.object(runner.time,'sleep',side_effect=KeyboardInterrupt) as delay:
                with self.assertRaises(KeyboardInterrupt):
                    runner.main(['--watch','--interval','10'])
                delay.assert_called_once_with(10)


if __name__=='__main__':
    unittest.main()
