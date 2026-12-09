"""Read-only candidate clocks must remain bound to the source seat and the ledger snapshot."""
import json
import os
import time
import unittest

import swe_candidate_timing as clock
from swe_candidate_timing import observation
from swe_results import candidate_events_md
import test_swe_candidate_events as writer_tests


class CandidateTimingTests(unittest.TestCase):
    def setUp(self):
        f = writer_tests.CandidateEventsTests()
        f.setUp()
        self.addCleanup(f.doCleanups)
        self.f = f
        p = f.matrix/'protocol.json'
        self.row = dict(task=f.task,model=f.info['model'],product='claude-code',
                        local_trial_id=f.trial,trial_id=f.catalogue[f.matrix]['seats'][f.trial]['trial_id'],
                        artifacts={'local_protocol':{'path':str(p),'sha256':clock.digest(p.read_bytes())}})

    def obs(self,limit=None):
        return observation(self.row,self.f.matrix,self.f.protocol,clock.SUITE_SHA,
                           clock.SELECTION_SHA,self.f.archive,limit or time.time_ns())

    def test_missing_then_running_then_known_exit_with_bound_oom_and_sources(self):
        self.assertEqual(self.obs(),{'state':'unobserved','oom_state':'unknown'})
        self.f.emit('start',100)
        start = self.obs()
        self.assertEqual((start['state'],start['container_seconds'],start['oom_state']),('start_only',None,'unknown'))
        self.f.emit('oom',200)
        self.f.emit('oom',200)
        self.f.emit('oom',250)
        self.f.emit('die',1_000_000_100,137)
        result = self.obs()
        self.assertEqual((result['state'],result['container_seconds'],result['die']['exit_code']),('exited',1.0,137))
        self.assertEqual([r['event_ns'] for r in result['oom_events']],[200,250])
        source = self.f.trial_archive/'die.json'
        self.assertEqual(result['die']['source'],{'path':str(source),'sha256':clock.digest(source.read_bytes())})
        self.row['trial_id']='0'*64
        self.assertEqual(self.obs()['state'],'evidence_issue')

    def test_event_and_file_both_must_precede_snapshot(self):
        self.f.emit('start',10)
        start = (self.f.trial_archive/'start.json').stat()
        self.assertEqual(self.obs(max(start.st_ctime_ns,start.st_mtime_ns)-1)['state'],'unobserved')
        cutoff = time.time_ns()
        self.f.emit('die',30,0)
        os.utime(self.f.trial_archive/'die.json',ns=(cutoff,cutoff+10**12))
        self.assertEqual(self.obs(cutoff)['state'],'start_only')
        self.assertEqual(self.obs(cutoff+10**12+1)['oom_state'],'unknown')
        (self.f.trial_archive/'die.json').unlink()
        self.f.emit('die',time.time_ns()+10**12,0)
        self.assertEqual(self.obs()['state'],'start_only')
        self.assertEqual(clock.cutoff_ns('1970-01-01T08:00:00.123456+08:00'),123456000)

    def test_misbound_corrupt_and_redirected_evidence_remain_unknown(self):
        self.f.emit('start',100)
        self.f.emit('oom',101)
        path=self.f.trial_archive/'oom/101.json'
        original=path.read_bytes()
        for key,value in [('container_id','1'*64),('start_sha256','0'*64),('event_ns',105),('schema',True)]:
            row=json.loads(original)
            row[key]=value
            path.write_text(json.dumps(row))
            result=self.obs()
            self.assertEqual((result['state'],result['oom_state']),('evidence_issue','unknown'))
        path.write_bytes(original)
        path.rename(path.with_name('real'))
        path.symlink_to(path.with_name('real'))
        self.assertEqual(self.obs()['state'],'evidence_issue')
        path.unlink()
        self.f.emit('die',105,0)
        row=json.loads((self.f.trial_archive/'die.json').read_bytes())
        row.update(exit_code=False)
        (self.f.trial_archive/'die.json').write_text(json.dumps(row))
        self.assertEqual(self.obs()['state'],'evidence_issue')

    def test_existing_snapshots_render_without_observer_and_error_has_own_denominator(self):
        task='repo-'+'a'*40
        cell=dict(task=task,product='claude-code',model=self.row['model'])
        self.assertEqual(candidate_events_md([dict(trials=[cell])],('Kiana','Codex','Claude Code')),[])
        self.f.emit('start',100)
        self.f.emit('oom',101)
        self.f.emit('die',1_000_000_100,137)
        cells=[cell,{**cell,'candidate_container':self.obs()},
               {**cell,'candidate_container':{'state':'evidence_issue','issue':'bad source','oom_state':'unknown'}}]
        md='\n'.join(candidate_events_md([dict(trials=cells)],('Kiana','Codex','Claude Code')))
        self.assertIn('1 席有启动和退出事件',md)
        self.assertIn('1 席的时钟证据有异常',md)
        self.assertIn('1 席共观察到 1 次容器内存组 OOM，其他 2 席是否发生 OOM 未知',md)
        self.assertIn('1.00 | 137',md)
