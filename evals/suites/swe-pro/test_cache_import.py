"""Check cache admission, exact identity, two-process status, and official fallback offline."""
from contextlib import ExitStack
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import cache_import as cache
import image_acquisition
import pull_retry
import run_suite

DIGEST='sha256:'+'a'*64
IMAGE=run_suite.REGISTRY+'@'+DIGEST
META={'image_digest':DIGEST,'compressed_layer_bytes':32}


class CacheImportTests(unittest.TestCase):
    def setUp(self):
        tmp=TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root=Path(tmp.name)
        self.work=self.root/'work'
        self.cache=self.root/'cache'
        self.work.mkdir()
        self.cache.mkdir()
        self.row={'id':'t','split':'formal'}
        self.matrix=self.work/'native'
        self.args=SimpleNamespace(output=self.root,prefetch_cache=self.cache,docker_disk=self.root,
                                  reserve_gib=0,data_reserve_gib=0,actor_staging_gib=1,
                                  image_pull_timeout=7,reuse_controls=[],retry_controls=False,
                                  wiretap_root=self.root/'trace',checkout=self.root,verifier_timeout=1)
        self.window={'schema':1,'repository':run_suite.REGISTRY,'images':{'t':META}}
        self.write_window(self.window)
        self.inspection=dict(canonical_digest=IMAGE,platform='linux/amd64',image_id=DIGEST)
        self.patches=ExitStack()
        self.addCleanup(self.patches.close)
        self.load=self.patches.enter_context(patch.object(cache,'stream_load',return_value=(0,0)))
        self.inspect=self.patches.enter_context(patch.object(cache,'inspect_canonical',return_value=self.inspection))

    def write_window(self,value):
        (self.cache/'window.json').write_text(json.dumps(value))

    def consume(self):
        return cache.consume(self.cache,self.work,'t',IMAGE,META,7)

    def latest(self):
        return json.loads(sorted((self.work/'cache-import').glob('attempt-*.json'))[-1].read_bytes())

    def test_disabled_missing_and_wrong_identity_never_load(self):
        self.assertFalse(cache.consume(None,self.work,'t',IMAGE,META,7))
        self.assertFalse(cache.consume(self.root/'missing',self.work,'t',IMAGE,META,7))
        self.assertFalse((self.work/'cache-import').exists())
        for window,reason in [
            ({**self.window,'images':{'other':META}},'not_ready'),
            ({**self.window,'images':{'t':{**META,'image_digest':'sha256:'+'b'*64}}},'identity_mismatch'),
            ({**self.window,'repository':'example.invalid'},'identity_mismatch'),
            ({**self.window,'schema':True},'identity_mismatch')]:
            with self.subTest(reason=reason):
                self.write_window(window)
                self.assertFalse(self.consume())
                self.assertEqual(self.latest()['status'],reason)
        self.load.assert_not_called()
        self.inspect.assert_not_called()

    def test_success_double_checks_digest_and_preserves_registry_budget(self):
        self.assertTrue(self.consume())
        self.load.assert_called_once_with(self.cache,'t',DIGEST,7)
        self.inspect.assert_called_once_with(IMAGE)
        rec=self.latest()
        self.assertEqual((rec['image'],rec['task'],rec['inspection']),(IMAGE,'t',self.inspection))
        self.assertEqual((rec['producer_exit'],rec['loader_exit'],rec['status']),(0,0,'succeeded'))
        self.assertTrue(rec['window_sha256'])
        self.assertEqual(image_acquisition.attempts(self.work,IMAGE),[])

    def test_pipe_failure_and_unconfirmed_digest_fall_back_without_sensitive_logs(self):
        for codes in ((1,0),(0,1),(1,1)):
            self.load.return_value=codes
            self.assertFalse(self.consume())
            self.assertEqual(self.latest()['status'],'stream_failed')
        self.inspect.assert_not_called()
        self.load.return_value=(0,0)
        self.inspect.return_value=None
        self.assertFalse(self.consume())
        self.assertEqual(self.latest()['status'],'digest_or_platform_unconfirmed')
        self.load.side_effect=subprocess.TimeoutExpired('private sentinel',7)
        self.assertFalse(self.consume())
        rec=self.latest()
        self.assertEqual((rec['status'],rec['error_type']),('import_error','TimeoutExpired'))
        self.assertNotIn('private sentinel',str(rec))
        self.assertEqual(image_acquisition.attempts(self.work,IMAGE),[])

    def test_cache_resolves_only_its_exact_preceding_eligible_pull(self):
        folder=self.work/'image-pull'
        folder.mkdir()
        first=dict(attempt=1,stage='image_pull',image=IMAGE,timeout_seconds=7,started_at_unix=1.0,
                   finished_at_unix=2.0,status='timeout',returncode=None)
        def put(i,record):
            (folder/f'attempt-{i:03d}.json').write_text(json.dumps(record))
        def retry():
            return pull_retry.admission(self.row,IMAGE,self.work,self.matrix,self.args,[],{},now=1e12)
        put(1,first)
        self.load.return_value=(1,0)
        self.assertFalse(self.consume())
        self.assertEqual(retry()['prior_pull_attempts'],1)
        self.load.return_value=(0,0)
        self.assertTrue(self.consume())
        self.assertIsNone(retry())
        self.assertEqual(image_acquisition.attempts(self.work,IMAGE),[first])
        receipt=sorted((self.work/'cache-import').glob('attempt-*.json'))[-1]
        good=receipt.read_bytes()
        for field,value in [('loader_exit',False),('window_sha256','?'*64),('task','other')]:
            receipt.write_text(json.dumps({**json.loads(good),field:value}))
            self.assertEqual(retry()['prior_pull_attempts'],1)
        receipt.write_bytes(good)
        put(2,{**first,'attempt':2,'finished_at_unix':3})
        self.assertEqual(retry()['prior_pull_attempts'],2)
        put(3,{**first,'attempt':3,'finished_at_unix':4})
        self.assertEqual(retry()['disposition'],'exhausted')

    def test_normal_dispatch_gates_ownership_controls_and_fallback(self):
        events=[]
        space=SimpleNamespace(free=2**40)
        with ExitStack() as stack:
            stack.enter_context(patch.object(run_suite,'claim_images',side_effect=lambda *a:events.append('claim') or {}))
            stack.enter_context(patch.object(run_suite,'retire',side_effect=lambda *a:events.append('retire') or []))
            stack.enter_context(patch.object(run_suite,'image_info',return_value=None))
            disk=stack.enter_context(patch.object(run_suite.shutil,'disk_usage',return_value=space))
            controls=stack.enter_context(patch.object(run_suite,'run_control',return_value=False))
            upstream=stack.enter_context(patch.object(image_acquisition,'pull',return_value={'status':'timeout','attempt':1}))
            self.load.side_effect=lambda *a:events.append('load') or (0,0)
            def run():
                return run_suite.execute(self.row,IMAGE,META,self.work,self.matrix,'tag',self.args)
            disk.return_value=SimpleNamespace(free=1)
            self.assertEqual(run()['status'],'awaiting_disk')
            self.assertEqual(events,['claim','retire'])
            disk.return_value=space
            self.assertEqual(run()['status'],'control_mismatch')
            self.assertEqual(events[-3:],['claim','load','retire'])
            self.assertEqual(controls.call_count,2)
            upstream.assert_not_called()
            self.load.side_effect=None
            self.load.return_value=(0,1)
            result=run()
            self.assertEqual(result['status'],'image_pull_timeout')
            self.assertEqual(result['image_pull_evidence'],str(self.work/'image-pull/attempt-001.json'))
            upstream.assert_called_once_with(self.work,IMAGE,7)
            upstream.reset_mock()
            disk.side_effect=[space,space,SimpleNamespace(free=1)]
            self.assertEqual(run()['status'],'awaiting_disk')
            upstream.assert_not_called()
            self.assertEqual(self.latest()['status'],'stream_failed')

    def test_prior_failed_controls_review_before_image_and_explicit_retry_reuses_normal_path(self):
        old=self.work/'controls/attempt-001'
        old.mkdir(parents=True)
        events=[]
        shared=self.root/'approved-pair'
        def run():
            return run_suite.execute(self.row,IMAGE,META,self.work,self.matrix,'tag',self.args)
        with ExitStack() as stack:
            stack.enter_context(patch.object(run_suite,'claim_images',side_effect=lambda *a:events.append('claim') or {}))
            stack.enter_context(patch.object(run_suite,'retire',side_effect=lambda *a:events.append('retire') or []))
            verify=stack.enter_context(patch.object(run_suite,'verified_pair',return_value=False))
            disk=stack.enter_context(patch.object(run_suite.shutil,'disk_usage',return_value=SimpleNamespace(free=2**40)))
            stack.enter_context(patch.object(run_suite,'image_info',return_value=None))
            controls=stack.enter_context(patch.object(run_suite,'run_control',return_value=False))
            upstream=stack.enter_context(patch.object(image_acquisition,'pull'))
            result=run()
            self.assertEqual((result['status'],result['evidence']),('control_review',str(old)))
            self.assertEqual(events,['claim','retire'])
            disk.assert_not_called()
            self.load.assert_not_called()
            upstream.assert_not_called()
            self.args.retry_controls=True
            self.assertEqual(run()['status'],'control_mismatch')
            self.assertEqual([a.args[3] for a in controls.call_args_list],
                             [old.parent/'attempt-002'/kind for kind in ('oracle','nop')])
            self.assertEqual(self.load.call_count,1)
            self.args.retry_controls=False
            self.args.reuse_controls=[shared]
            verify.side_effect=lambda p,*a:p==shared
            self.args.actor_staging_gib=2**20
            self.assertEqual(run()['status'],'awaiting_actor_disk')
            self.assertEqual(controls.call_count,2)
            self.assertEqual(self.load.call_count,2)
            self.assertEqual(events,['claim','retire']*3)


class SubprocessTests(unittest.TestCase):
    def test_registry_identity_and_platform_required(self):
        args=['docker','image','inspect']
        with patch.object(cache.subprocess,'run') as run:
            for refs,osname,arch,expected in [
                ([IMAGE],'linux','amd64',True),
                ([run_suite.REGISTRY+'@sha256:'+'b'*64],'linux','amd64',False),
                ([IMAGE],'linux','arm64',False),([IMAGE],'darwin','amd64',False)]:
                run.return_value=subprocess.CompletedProcess(args,0,f'{json.dumps(refs)} {osname} {arch} {DIGEST}')
                self.assertEqual(bool(cache.inspect_canonical(IMAGE)),expected)
                self.assertEqual(run.call_args.args[0][-1],IMAGE)

    def test_real_pipe_waits_for_both_processes_and_reaps_timeout(self):
        real_popen=subprocess.Popen
        for code,consumer,expected in [(0,'ok',(0,0)),(2,'ok',(2,0)),(0,'bad',(0,3)),(0,'timeout',None)]:
            with self.subTest(code=code,consumer=consumer):
                children=[]
                def start(command,**kwargs):
                    if command[0]==sys.executable:
                        self.assertEqual(command[-2:],['--expect-digest',DIGEST])
                        program=f'import sys;sys.stdout.buffer.write(b"fixture");sys.exit({code})'
                    else:
                        self.assertEqual(command,['docker','image','load','--quiet'])
                        program=('import time;time.sleep(20)' if consumer=='timeout' else
                                 'import sys;sys.exit(0 if sys.stdin.buffer.read()==b"fixture" else 4)'
                                 if consumer=='ok' else 'import sys;sys.stdin.buffer.read();sys.exit(3)')
                    child=real_popen([sys.executable,'-c',program],**kwargs)
                    children.append(child)
                    return child
                with patch.object(cache.subprocess,'Popen',side_effect=start):
                    if expected is None:
                        with self.assertRaises(subprocess.TimeoutExpired):
                            cache.stream_load(Path('/unused'),'t',DIGEST,0.1)
                    else:
                        self.assertEqual(cache.stream_load(Path('/unused'),'t',DIGEST,5),expected)
                self.assertTrue(all(p.poll() is not None for p in children))


if __name__=='__main__':
    unittest.main()
