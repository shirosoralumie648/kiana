"""Exercise restart, patch retention and paired accounting without Docker or model calls."""
from concurrent.futures import ThreadPoolExecutor
import fcntl
import hashlib
import json
from pathlib import Path
import sys
import tempfile
from threading import Event
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).resolve().parent))
import run_suite as runner


def put(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value))


class RunSuiteTests(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name)
        self.row={'id':'task-a','split':'calibration','task_tree':'tree-a','project':'NodeBB/NodeBB'}
        self.image=runner.REGISTRY+'@sha256:'+'a'*64
        spec={'run_id':'matrix','products':runner.PRODUCTS,'suites':[{
            'suite':'swe-pro-v2-calibration','tasks':['task-a'],'conditions':runner.MODELS,'repeats':1}]}
        self.plan=runner.generate_plan(spec)
        put(self.root/'protocol.json',dict(plan=self.plan,effort='high',official_image=self.image,task_tree='tree-a'))

    def make_receipts(self, fail_last=False):
        for i,cell in enumerate(self.plan['trials']):
            out=self.root/cell['trial_id']
            (out/'actor'/'workspace').mkdir(parents=True)
            patch_content=f'candidate-{i}'.encode()
            digest=hashlib.sha256(patch_content).hexdigest()
            reward=int(i!=5 or not fail_last)
            (out/'candidate.patch').write_bytes(patch_content)
            put(out/'submitted.json',{'patch_sha256':digest})
            put(out/'grade'/'result.json',{'reward':reward})
            put(out/'receipt.json',dict(trial_id=cell['trial_id'],attempt=1,status='completed',reward=reward,
                                        cost_usd=None,profile_observed=True,patch_sha256=digest))
        (self.root/'seed').mkdir()

    def test_external_future_matrix_is_not_acquired(self):
        directory=self.root/'swe-pro-nodebb-six-still-building'
        result=runner.external_matrices([str(directory)],[self.row])
        self.assertEqual(result,{'task-a':directory.resolve()})
        self.assertFalse(directory.exists())

    def test_target_reuses_full_identity_and_preserves_global_queue(self):
        out = self.root/'suite'
        row2 = {**self.row,'id':'task-b','split':'formal'}
        rows = [self.row,row2]
        selection = self.root/'selection.json'
        put(selection,{'revision':'revision','tasks':rows})
        locked = {r['id']:{'image_digest':self.image.split('@')[1]} for r in rows}
        args = SimpleNamespace(checkout=self.root,output=out,only_task=None,phase='calibration',
                               image_lock=None,reuse_matrix=[],timeout=3000,tools_image='tools',network='net',base_url='gw')
        with patch.object(runner,'SELECTION',selection), patch.object(runner,'verify_inputs'), \
                patch.object(runner,'read_lock',return_value=locked), \
                patch.object(runner,'execute',return_value={'status':'infrastructure_review'}) as execute:
            runner.schedule(args)
            self.assertEqual([c.args[0]['id'] for c in execute.call_args_list],['task-a'])
            protocol=(out/'protocol.json').read_bytes()
            queue=(out/'queue.json').read_bytes()
            args.only_task='task-b'
            runner.schedule(args)
            self.assertEqual([c.args[0]['id'] for c in execute.call_args_list],['task-a','task-b'])
            self.assertEqual((out/'protocol.json').read_bytes(),protocol)
            self.assertEqual((out/'queue.json').read_bytes(),queue)
            sidecar=next(out.glob('tasks/*/targeted_run.json'))
            self.assertEqual(runner.read(sidecar)['task'],'task-b')
            args.timeout=99
            with self.assertRaisesRegex(ValueError,'protocol changed'):
                runner.schedule(args)

    def test_legacy_handoff_requires_a_later_running_task_and_clean_ownership(self):
        target=self.root/'matrix'
        target.mkdir()
        rows=[self.row,{'id':'later'}]
        states={'task-a':{'status':'matrix_incomplete','receipts':0,'matrix':str(target),
                           'controls':str(self.root/'controls')}}
        with self.assertRaisesRegex(ValueError,'passed'):
            runner.check_legacy_turn(rows,'task-a',states,self.root,target,self.image,'tag')
        states['later']={'status':'running_controls_or_matrix'}
        put(self.root/'image_ownership.json',{'base':self.image,'actor':'tag','pending_cleanup':[]})
        put(self.root/'cleanup.json',{'retained':[]})
        for name,reward in [('oracle','1'),('nop','0')]:
            put(self.root/'controls'/name/'result.json',dict(task='task-a',control=name,verified=True,
                                                            image=self.image,reward=reward))
        runner.check_legacy_turn(rows,'task-a',states,self.root,target,self.image,'tag')
        (target/'unbound-actor').mkdir()
        with self.assertRaisesRegex(ValueError,'previous candidate'):
            runner.check_legacy_turn(rows,'task-a',states,self.root,target,self.image,'tag')

    def test_only_genuine_scored_success_compacts(self):
        self.make_receipts(fail_last=True)
        first=self.root/self.plan['trials'][0]['trial_id']
        (first/'candidate.patch').write_text('digest mismatch')
        runner.compact_scored_workspaces(self.root,self.row,self.image)
        retention=json.loads((self.root/'retention.json').read_text())
        self.assertEqual(len(retention['verified_and_compacted']),4)
        self.assertTrue((first/'actor'/'workspace').exists())
        self.assertTrue((self.root/'seed').exists())
        for key in retention['verified_and_compacted']:
            self.assertFalse((self.root/key/'actor'/'workspace').exists())
            self.assertTrue((self.root/key/'candidate.patch').exists())

    def test_complete_matrix_resumes_with_archived_workspace(self):
        self.make_receipts()
        for _ in range(2):
            runner.compact_scored_workspaces(self.root,self.row,self.image)
            self.assertEqual(len(runner.matrix_rows(self.root,self.row,self.image)),6)
        self.assertFalse((self.root/'seed').exists())

    def test_interrupted_not_recharged_and_submitted_awaits_grade(self):
        pending=self.root/self.plan['trials'][1]['trial_id']
        posted=self.root/self.plan['trials'][2]['trial_id']
        pending.mkdir()
        put(posted/'submitted.json',dict(status='completed'))
        runner.recover_interrupted(self.root,self.row,self.image)
        runner.recover_interrupted(self.root,self.row,self.image)
        rows=runner.matrix_rows(self.root,self.row,self.image)
        self.assertEqual(len(rows),1)
        self.assertEqual(rows[0][1]['status'],'unclassified_error')
        self.assertIsNone(rows[0][1]['cost_usd'])
        self.assertFalse((posted/'receipt.json').exists())

    def test_coordinator_loss_preserves_live_actor_and_wire_only_attempt(self):
        cells=self.plan['trials']
        work=self.root/cells[0]['trial_id']/'actor'/'workspace'
        work.mkdir(parents=True)
        (work/'partial.py').write_text('original work')
        wire=self.root/'traces'
        (wire/(cells[1]['product']+'__'+cells[1]['trial_id'])).mkdir(parents=True)
        empty=self.root/cells[2]['trial_id']
        empty.mkdir()
        with patch.object(runner,'execute',side_effect=AssertionError('duplicate actor')), \
             patch.object(runner,'retire',side_effect=AssertionError('active image retired')):
            from types import SimpleNamespace
            args=SimpleNamespace(wiretap_root=wire)
            state=runner.run_task(self.row,self.image,{},self.root,self.root,'tag',args,lambda _:None)
        self.assertEqual(state['status'],'native_unfinished')
        self.assertCountEqual(state['trial_ids'],[c['trial_id'] for c in cells[:2]])
        self.assertFalse(any(self.root.glob('*/receipt.json')))
        self.assertEqual((work/'partial.py').read_text(),'original work')

    @patch.object(runner,'image_info')
    def test_claim_persists_prior_ownership(self, inspect):
        inspect.side_effect=lambda s: ('local',123) if s==self.image else None
        claim=runner.claim_images(self.root,self.image,'private-tag')
        self.assertTrue(claim['base_preexisted'])
        inspect.side_effect=AssertionError('resume must reuse original ownership')
        self.assertEqual(runner.claim_images(self.root,self.image,'private-tag'),claim)
        with self.assertRaises(ValueError):
            runner.claim_images(self.root,'another-digest','private-tag')


class DispatchAdmissionTests(unittest.TestCase):
    def test_finishing_owner_cannot_reenter_ahead_of_admitted_waiter(self):
        with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(max_workers=1) as workers:
            root=Path(tmp)
            path=root/'.dispatch.lock'
            in_line, allow_disk=Event(),Event()
            real_flock=fcntl.flock
            with path.open('a') as previous, path.open('a') as waiting, path.open('a') as next_task:
                runner.acquire_dispatch(root,previous)
                def delayed(file,flags):
                    if file is waiting:
                        in_line.set()
                        if not allow_disk.wait(5):
                            raise TimeoutError('admission holder not released')
                    return real_flock(file,flags)
                with patch.object(runner.fcntl,'flock',side_effect=delayed):
                    future=workers.submit(runner.acquire_dispatch,root,waiting)
                    try:
                        self.assertTrue(in_line.wait(5))
                        real_flock(previous,fcntl.LOCK_UN)
                        with self.assertRaises(BlockingIOError):
                            runner.acquire_dispatch(root,next_task,wait=False)
                    finally:
                        allow_disk.set()
                        real_flock(previous,fcntl.LOCK_UN)
                    future.result(timeout=5)
                with self.assertRaises(BlockingIOError):
                    runner.acquire_dispatch(root,next_task,wait=False)
                real_flock(waiting,fcntl.LOCK_UN)
                runner.acquire_dispatch(root,next_task,wait=False)


if __name__=='__main__':
    unittest.main()
