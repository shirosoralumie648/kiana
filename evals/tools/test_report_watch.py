import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import report_watch as watch


class ReportWatchTests(unittest.TestCase):
    def setUp(self):
        temp=tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.temp=Path(temp.name)

    def test_plan_is_observation_only_and_covers_all_registered_outputs(self):
        jobs=watch.catalog()
        roles=[n for _,ns in watch.LANES for n in ns]
        self.assertEqual(set(roles),set(jobs))
        self.assertEqual(len(roles),len(set(roles)))
        self.assertEqual(watch.LANES[0],(60,('formal','health','usage','summary')))
        self.assertIn(watch.DASK,jobs['formal'].argv)
        self.assertIn('--once',jobs['usage'].argv)
        for j in jobs.values():
            self.assertTrue(Path(j.argv[3]).is_file())
            self.assertEqual(j.argv[1:3],('-u','-B'))
            self.assertFalse(any(p.is_relative_to(watch.DATA/'runs') for p in j.outputs))
        self.assertEqual(len({p for j in jobs.values() for p in j.outputs}),sum(len(j.outputs) for j in jobs.values()))

    def test_second_supervisor_does_not_start_workers(self):
        with (self.temp/'writer.lock').open('a') as lock:
            watch.fcntl.flock(lock,watch.fcntl.LOCK_EX|watch.fcntl.LOCK_NB)
            with patch.object(watch,'ThreadPoolExecutor',side_effect=AssertionError('duplicate worker')),contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(watch.serve(self.temp,{}),0)

    def test_active_identity_survives_status_but_stale_pid_is_not_reused(self):
        key=watch.process_id(os.getpid())
        self.assertTrue(watch.owner_alive(key))
        self.assertFalse(watch.owner_alive(key+'0'))
        self.assertEqual(watch.external_map(['formal='+key],watch.catalog()),{'formal':key})
        with self.assertRaises(ValueError):
            watch.external_map(['formal='+key+'0'],watch.catalog())
        prior={'formal':key+'0'}
        self.assertEqual(watch.external_map(['formal='+prior['formal']],watch.catalog(),prior),prior)

    def test_source_failure_blocks_dependent_publishers(self):
        order=[]
        with patch.object(watch,'execute',side_effect=lambda j,*a: order.append(j.role) or j.role!='usage'):
            watch.run_lane(watch.LANES[0][1],watch.catalog(),self.temp,{})
        self.assertEqual(order,['formal','health','usage'])

    def test_role_records_output_missing_fresh_child_and_external(self):
        result=self.temp/'out'
        script=self.temp/'helper.py'
        script.write_text("from pathlib import Path\nimport sys\nPath(sys.argv[1]).write_text('ready')\n")
        j=watch.job('local',script,[result],result)
        with patch.object(watch,'direct_writers',return_value={'local':[]}):
            self.assertTrue(watch.execute(j,self.temp,{}))
            self.assertEqual(watch.load(self.temp/'local.json')['status'],'succeeded')
            self.assertTrue(watch.execute(j,self.temp,{'local':watch.process_id(os.getpid())}))
            self.assertEqual(watch.load(self.temp/'local.json')['status'],'external_writer')
            script.write_text('pass\n')
            result.unlink()
            self.assertFalse(watch.execute(j,self.temp,{}))
            row=watch.load(self.temp/'local.json')
            self.assertEqual(row['status'],'failed')
            self.assertIn('last_success_utc',row)

    def test_host_reporter_probe_requires_exact_destinations_and_live_pid(self):
        script=self.temp/'probe.py'
        script.write_text("import time\ntime.sleep(60)\n")
        out=self.temp/'source.json'
        other=self.temp/'diagnostic.json'
        cmd=[sys.executable,'-u','-B',str(script),'--json',str(out)]
        p=subprocess.Popen(cmd,stdin=subprocess.DEVNULL)
        try:
            true=watch.job('canonical',script,['--json',out],out)
            false=watch.job('scratch',script,['--json',other],other)
            found=watch.direct_writers({'canonical':true,'scratch':false})
            self.assertIn(watch.process_id(p.pid),found['canonical'])
            self.assertEqual(found['scratch'],[])
        finally:
            p.terminate()
            p.wait()

    def test_gateway_archive_treats_wrong_evidence_as_unknown(self):
        baseline=self.temp/'runs/model-effort-probe-dec01-a/gateway-models.json'
        baseline.parent.mkdir(parents=True)
        catalog={'id':'x'}
        watch.save(baseline,{'models':[catalog]})
        digest=watch.hashlib.sha256(b'{"x":{"id":"x"}}').hexdigest()
        orig={'models':{'x':catalog},'sha256':digest,'reference_sha256':digest,'match':True,
              'baseline':str(baseline),'at_utc':watch.utc()}
        archive=self.temp/'gateway-metadata-observations.jsonl'
        with patch.object(watch,'REPORTS',self.temp),patch.object(watch,'DATA',self.temp):
            archive.write_text(json.dumps(orig)+'\n')
            self.assertTrue(watch.gateway_observation()['matches_baseline'])
            orig['sha256']='wrong'
            archive.write_text(json.dumps(orig)+'\n')
            self.assertIsNone(watch.gateway_observation()['matches_baseline'])

    def test_drift_errors_remain_separate_and_private(self):
        from unittest.mock import Mock
        sampler=Mock(side_effect=RuntimeError('private request information'))
        module=SimpleNamespace(sample=sampler)
        archive={'matches_baseline':True,'within_35_minutes':True}
        with patch.dict(sys.modules,{'sample_gateway_metadata':module}),patch.object(watch,'REPORTS',self.temp), \
                patch.object(watch,'gateway_observation',return_value=archive), \
                patch.object(watch,'cli_image',return_value={'current_image_matches':True,'all_plans_match':True}):
            self.assertEqual(watch.drift(),1)
            result=watch.load(self.temp/'native-cli-image-observation.json')
            self.assertTrue(result['current_image_matches'])
            self.assertFalse(result['gateway_sampler_completed'])
            self.assertNotIn('private request information',json.dumps(result))
            sampler.side_effect=None
            with patch.object(watch,'cli_image',side_effect=ValueError('drift')):
                self.assertEqual(watch.drift(),1)
                result=watch.load(self.temp/'native-cli-image-observation.json')
                self.assertIsNone(result['current_image_matches'])
                self.assertTrue(result['gateway_sampler_completed'])
            self.assertEqual(watch.drift(),0)


if __name__=='__main__':
    unittest.main()
