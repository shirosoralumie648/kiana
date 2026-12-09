"""Candidate Docker observations are admitted only for the frozen original native turn."""
import copy
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import Mock, patch

from eval_manifest import generate_plan
import swe_candidate_events as obs


class CandidateEventsTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.archive = root/'reports'
        self.matrix = root/'matrix'
        self.matrix.mkdir()
        self.cid = 'a'*64
        self.name = 'kiana-native-'+'d'*32
        self.image = 'sha256:'+'1'*64
        self.task = 'formal-task'
        spec = dict(products=list(obs.PROGRAM),suites=[dict(suite='swe-pro-v2-formal',tasks=[self.task],
                                                           conditions=list(obs.MODELS),repeats=1)])
        plan = generate_plan(dict(run_id=self.matrix.name,**spec))
        upstream = generate_plan(dict(run_id=obs.RUN,**spec))
        seats = {r['trial_id']:s for r,s in zip(plan['trials'],upstream['trials'])}
        self.trial = plan['trials'][2]['trial_id']
        self.workspace = self.matrix/self.trial/'actor/workspace'
        self.home = self.workspace.with_name('home')
        self.workspace.mkdir(parents=True)
        self.home.mkdir()
        self.trial_archive = self.archive/'trials'/self.trial
        self.protocol = dict(plan=plan,actors_image=self.image,official_image='official',effort='high',
                             task_tree='tree',network='kiana-eval-actors')
        (self.matrix/'protocol.json').write_text(json.dumps(self.protocol))
        self.catalogue = {self.matrix:dict(seats=seats,task=self.task,tree='tree',official='official',
                                           network='kiana-eval-actors')}
        self.info = dict(id=self.cid,name='/'+self.name,image=self.image,requested_image=self.image,
                         program='claude',model=obs.MODELS[0],host_init_pid=234,user=f'{os.getuid()}:{os.getgid()}',
                         mounts=[dict(Destination='/workspace',Source=str(self.workspace),RW=True,Type='bind'),
                                 dict(Destination='/eval-home',Source=str(self.home),RW=True,Type='bind')],
                         network='kiana-eval-actors',memory=2**31,nano_cpus=2_000_000_000,pids_limit=256,
                         working_dir='/workspace',read_only=True,auto_remove=True)

    def emit(self, action, ns, code=None, **opts):
        fields = [action,str(ns),opts.get('cid',self.cid),opts.get('name',self.name),opts.get('image',self.image)]
        if code is not None:
            fields.append(str(code))
        obs.handle(' '.join(fields),self.archive,self.catalogue,opts.get('inspect',lambda cid:self.info))

    def test_two_oom_events_then_die_and_idempotent_replay(self):
        for _ in range(2):
            self.emit('start',1)
            self.emit('oom',12)
            self.emit('oom',13)
            self.emit('die',14,137)
        start = self.trial_archive/'start.json'
        self.assertEqual(start.read_bytes(),(self.archive/'starts'/(self.cid+'.json')).read_bytes())
        self.assertEqual(obs.read(start)['suite_trial_id'],self.catalogue[self.matrix]['seats'][self.trial]['trial_id'])
        for ts in (12,13):
            event = obs.read(self.trial_archive/'oom'/f'{ts}.json')
            self.assertEqual((event['action'],event['event_ns'],event['start_sha256']),
                             ('oom',ts,obs.digest(start.read_bytes())))
        self.assertEqual(obs.read(self.trial_archive/'die.json')['exit_code'],137)
        with self.assertRaises(ValueError):
            self.emit('oom',15)
        with self.assertRaises(ValueError):
            self.emit('die',14,0)
        with self.assertRaises(ValueError):
            self.emit('start',2)

    def test_no_observed_oom_and_no_start_never_inferred_from_exit(self):
        missed = Mock(return_value=None)
        self.emit('start',100,inspect=missed)
        self.emit('oom',110)
        self.emit('die',120,137)
        self.assertFalse(self.archive.exists())
        missed.assert_called_once_with(self.cid)
        self.emit('start',130)
        self.emit('die',140,0)
        self.assertTrue((self.trial_archive/'die.json').exists())
        self.assertFalse((self.trial_archive/'oom').exists())
        # A prior OOM arriving on replay still qualifies if strictly inside the captured lifetime.
        self.emit('oom',135)
        self.assertTrue((self.trial_archive/'oom/135.json').exists())

    def test_interrupted_start_index_recovers_after_auto_removal(self):
        def fail_index(path, row):
            if path.parent.name=='starts':
                raise OSError('interrupted after canonical seat record')
            original_publish(path,row)
        original_publish = obs.publish
        with patch.object(obs,'publish',side_effect=fail_index):
            with self.assertRaises(OSError):
                self.emit('start',100)
        index = self.archive/'starts'/(self.cid+'.json')
        self.assertFalse(index.exists())
        gone = Mock(return_value=None)
        self.emit('die',150,137,inspect=gone)
        self.emit('start',100,inspect=gone)
        gone.assert_not_called()
        self.assertEqual(index.read_bytes(),(self.trial_archive/'start.json').read_bytes())
        self.assertEqual(obs.read(self.trial_archive/'die.json')['exit_code'],137)
        other = 'b'*64
        with self.assertRaises(ValueError):
            self.emit('start',160,cid=other,inspect=lambda cid:{**self.info,'id':other})

    def test_start_rejects_unrelated_native_containers_and_unfrozen_profiles(self):
        changes = [dict(id='b'*64),dict(name='/wrong'),dict(program='codex'),dict(model=obs.MODELS[1]),
                   dict(model=None),dict(image='sha256:'+'3'*64),dict(requested_image='tag'),
                   dict(read_only=False),dict(user='nobody'),dict(memory=2**30),dict(auto_remove=False),
                   dict(pids_limit=100),dict(network='none'),dict(nano_cpus=1),dict(working_dir='/'),dict(host_init_pid=0)]
        for change in changes:
            with self.subTest(change=change):
                self.emit('start',1,inspect=lambda cid:{**self.info,**change})
                self.assertFalse(self.archive.exists())
        for partial in (dict(Source=str(self.workspace)),dict(RW=False),dict(Type='volume')):
            mounts = copy.deepcopy(self.info['mounts'])
            mounts[1].update(partial)
            self.emit('start',1,inspect=lambda cid:{**self.info,'mounts':mounts})
            self.assertFalse(self.archive.exists())
        bad = copy.deepcopy(self.protocol)
        bad['plan']['trials'][0]['condition']='other'
        (self.matrix/'protocol.json').write_text(json.dumps(bad))
        with self.assertRaises(ValueError):
            self.emit('start',1)
        self.assertFalse(self.archive.exists())

    def test_capture_refuses_cross_trial_or_conflicting_events(self):
        self.emit('start',10)
        other = 'f'*64
        with self.assertRaises(ValueError):
            self.emit('start',11,cid=other,inspect=lambda cid:{**self.info,'id':other})
        self.assertFalse((self.archive/'starts'/(other+'.json')).exists())
        with self.assertRaises(ValueError):
            self.emit('oom',11,image='sha256:'+'3'*64)
        self.emit('oom',20)
        with self.assertRaises(ValueError):
            self.emit('die',19,0)
        self.emit('die',21,290)
        self.assertFalse((self.trial_archive/'die.json').exists())

    def test_inspect_requests_only_bounded_fields_and_model_comparisons(self):
        result = Mock(returncode=0,stdout='\n'.join(json.dumps(self.info[k]) for k in [*obs.FIELDS,'model']))
        with patch.object(obs.subprocess,'run',return_value=result) as run:
            self.assertEqual(obs.inspect_container(self.cid),self.info)
        argv = run.call_args.args[0]
        self.assertEqual(argv[:4],['docker','container','inspect','--format'])
        self.assertNotIn('.Env',argv[4])
        self.assertNotIn('{{json .Args',argv[4])
        self.assertNotIn('{{index .Args',argv[4])
        self.assertEqual(argv[-1],self.cid)


if __name__=='__main__':
    unittest.main()
