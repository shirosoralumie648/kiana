import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import prefetch_ahead as ahead


def write(path, value):
    path.parent.mkdir(parents=True,exist_ok=True)
    path.write_text(json.dumps(value))


class AheadTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.args = SimpleNamespace(run=root/'run',cache=root/'cache',cap_gib=4,reserve_gib=20,
                                    once=True,interval=1)
        self.args.run.mkdir()
        self.tasks = {t:dict(compressed_layer_bytes=5*1024**2,image_digest='sha256:'+str(i)*64)
                      for i,t in enumerate(('A','B','C','D'))}
        disk = patch.object(ahead.shutil,'disk_usage',return_value=SimpleNamespace(free=30*ahead.prefetch.GIB))
        self.disk = disk.start()
        self.addCleanup(disk.stop)

    def state(self):
        return ahead.window_state(self.args,self.tasks)

    def ready(self,*keys):
        write(self.args.cache/'window.json',dict(schema=1,repository=ahead.prefetch.REGISTRY,
                                                images={k:self.tasks[k] for k in keys}))

    def test_frontier_uses_original_order_and_retains_handoff_until_import_finishes(self):
        self.assertEqual(self.state()['next_tasks'],['A','B'])
        self.assertFalse(self.args.cache.exists())
        self.ready('A','B')
        self.assertEqual(self.state()['status'],'prepared')
        work = ahead.workdir(self.args.run,'A')
        work.mkdir(parents=True)
        self.assertEqual(self.state()['status'],'awaiting_cache_consumer')
        write(self.args.run/'queue.json',{'A':dict(status='running_controls_or_matrix')})
        acquire = work/'cache-import/attempt-001.json'
        record = dict(task='A',image=ahead.prefetch.REGISTRY+'@'+self.tasks['A']['image_digest'],status='loading')
        write(acquire,record)
        self.assertEqual(self.state()['retained_for_dispatch'],['A'])
        write(acquire,dict(record,status='succeeded',task='another task'))
        self.assertEqual(self.state()['retained_for_dispatch'],['A'])
        write(acquire,dict(record,status='succeeded'))
        self.assertEqual((self.state()['status'],self.state()['next_tasks']),('fetch',['B','C']))
        with patch.object(ahead.prefetch,'fetch') as fetch:
            ahead.supervise(self.args,self.tasks)
        self.assertEqual(fetch.call_count,1)
        self.assertEqual(fetch.call_args.args[0].task,['B','C'])

    def test_capacity_floor_and_precedence(self):
        self.disk.return_value.free=20*ahead.prefetch.GIB
        self.assertEqual(self.state()['status'],'data_reserve')
        self.disk.return_value.free=30*ahead.prefetch.GIB
        limit = 20*1024**2
        self.args.cap_gib=limit/ahead.prefetch.GIB
        self.tasks['B']['compressed_layer_bytes']=15*1024**2
        self.assertEqual(self.state()['next_tasks'],['A'])  # Never leapfrog B with C.
        for meta in self.tasks.values():
            meta['compressed_layer_bytes']=limit
        self.assertEqual(self.state()['status'],'no_fitting_image')

    def test_disk_deferral_preserves_seed_until_a_later_real_acquisition(self):
        self.ready('A','B')
        work = ahead.workdir(self.args.run,'B')
        work.mkdir(parents=True)
        write(self.args.run/'queue.json',{'A':dict(status='awaiting_disk'),'B':dict(status='awaiting_disk')})
        self.assertEqual(self.state()['retained_for_dispatch'],['A','B'])
        write(work/'cache-import/attempt-001.json',dict(task='B',status='succeeded',
              image=ahead.prefetch.REGISTRY+'@'+self.tasks['B']['image_digest']))
        self.assertEqual(self.state()['retained_for_dispatch'],[])
        self.assertEqual(self.state()['next_tasks'],['C','D'])

    def test_foreground_pull_preempts_even_after_download_begins(self):
        def mock_fetch(args,*,priority_check):
            p=ahead.workdir(self.args.run,'old-task')/'image-pull/attempt-001.json'
            write(p,dict(status='running',stage='image_pull',started_at_unix=ahead.time.time(),timeout_seconds=10))
            with self.assertRaises(ahead.ForegroundPull):
                priority_check()
        with patch.object(ahead.prefetch,'fetch',side_effect=mock_fetch):
            ahead.supervise(self.args,self.tasks)
        self.assertEqual(self.state()['status'],'foreground_pull')
        with patch.object(ahead.time,'time',return_value=2**40):
            self.assertEqual(self.state()['status'],'fetch')

    def test_exhaustion_invalid_window_and_singleton(self):
        write(self.args.run/'queue.json',{t:dict(status='receipted') for t in self.tasks})
        self.assertEqual(self.state()['status'],'complete')
        self.ready('D')
        with self.assertRaisesRegex(ValueError,'unexpected'):
            ahead.window_state(self.args,{k:v for k,v in self.tasks.items() if k!='D'})
        lock_cache=self.args.cache.parent/'another-cache'
        with ahead.producer_lock(lock_cache):
            with self.assertRaises(BlockingIOError),ahead.producer_lock(lock_cache):
                self.fail('second rolling supervisor entered')
        with ahead.producer_lock(lock_cache):
            self.assertTrue((lock_cache/'cache-format').is_file())

    def test_foreground_guard_stops_fetch_before_registry_or_cache_write(self):
        args = SimpleNamespace(run=self.args.run,cache=self.args.cache,cap_gib=4,reserve_gib=20,task=['A'])
        write(self.args.run/'protocol.json',{'images':{'A':self.tasks['A']['image_digest']}})
        with patch.object(ahead.prefetch,'choices',return_value={'A':self.tasks['A']}), \
             patch.object(ahead.prefetch,'PublicRegistry') as registry, self.assertRaises(ahead.ForegroundPull):
            ahead.prefetch.fetch(args,priority_check=lambda: self.stop())
        registry.assert_not_called()
        self.assertFalse(self.args.cache.exists())

    @staticmethod
    def stop():
        raise ahead.ForegroundPull()


if __name__=='__main__':
    unittest.main()
