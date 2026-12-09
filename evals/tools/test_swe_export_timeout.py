"""Only a witnessed timeout of the original exporter can close a native attempt before submission."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from eval_manifest import generate_plan
import swe_export_timeout as timeout
import swe_results
sys.path.insert(0,str(timeout.EXPORTER.parent))
try:
    from run_candidate import docker_git_diff
finally:
    sys.path.remove(str(timeout.EXPORTER.parent))


class ExportTimeoutTests(unittest.TestCase):
    def setUp(self):
        temp=TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root=Path(temp.name)/'runs'/timeout.RUN
        self.task='instance-repo-'+'a'*40
        suffix=hashlib.sha256(self.task.encode()).hexdigest()[:16]
        self.matrix=self.root/'tasks'/suffix/(timeout.RUN+'-'+suffix)
        self.matrix.mkdir(parents=True)
        self.image='sha256:'+'b'*64
        def plan(run):
            return generate_plan(dict(run_id=run,products=['kiana','codex','claude-code'],suites=[dict(
                    suite='swe-pro-v2-formal',tasks=[self.task],conditions=['workbuddy/deepseek-v4.1-flash','workbuddy/glm-5.3-flash'],
                    repeats=1)]))
        master_path=self.root/'protocol.json'
        master_path.write_text(json.dumps({'plan':plan(timeout.RUN),'effort':'high'}))
        patcher=patch.object(timeout,'SUITE_SHA',timeout.file_sha256(master_path))
        patcher.start()
        self.addCleanup(patcher.stop)
        self.protocol={'plan':plan(self.matrix.name),'actors_image':self.image,'effort':'high',
                       'task_tree':'tree','official_image':'official'}
        protocol_path=self.matrix/'protocol.json'
        protocol_path.write_text(json.dumps(self.protocol))
        self.row=self.protocol['plan']['trials'][1]
        self.folder=self.matrix/self.row['trial_id']
        self.base=self.matrix/'seed'
        self.work=self.folder/'actor/workspace'
        self.work.mkdir(parents=True)
        self.base.mkdir()
        (self.work.parent/'turn-001.stdout').write_text('{"type":"thread.started","thread_id":"fixture"}\n{"type":"turn.completed"}\n')
        (self.work.parent/'turn-001.stderr').write_bytes(b'')
        self.part=self.folder/'candidate.patch'
        self.ref=timeout.stable_file(protocol_path)
        self.ledger=dict(local_trial_id=self.folder.name,task=self.task,model=self.row['condition'],product=self.row['product'],
                         run=str(self.root),status='unverified',artifacts={'local_protocol':self.ref})

    def caught(self):
        def run(command, **kwargs):
            self.assertEqual(kwargs['cwd'],self.base)
            self.assertEqual(kwargs['timeout'],120)
            kwargs['stdout'].write(b'partial')
            raise subprocess.TimeoutExpired(command,119.99999)
        with patch.object(subprocess,'run',side_effect=run),patch.object(timeout.time,'monotonic',side_effect=[100,220.001]):
            return timeout.export_original(docker_git_diff,self.folder,self.row,self.image,'completed')

    def test_original_exporter_exception_closes_only_original_identity_and_preserves_bytes(self):
        self.assertFalse(self.caught())
        receipt=self.folder/'receipt.json'
        raw=json.loads(receipt.read_bytes())
        self.assertEqual((raw['attempt'],raw['status'],raw['reason'],raw['reward'],raw['cost_usd']),
                         (1,'unclassified_error','interrupted_before_submission',None,None))
        self.assertNotIn('wiretap_tag',raw)
        self.assertFalse((self.folder/'submitted.json').exists())
        self.assertFalse((self.folder/'grade').exists())
        self.assertEqual(self.part.read_bytes(),b'partial')
        self.assertEqual(raw['partial_export']['sha256'],timeout.file_sha256(self.part))
        self.ledger['artifacts']['receipt']=timeout.stable_file(receipt)
        c=swe_results.initial_cell(self.ledger,{})
        swe_results.inspect_cell(c,self.ledger,dict(task_tree='tree'),'official',self.protocol,self.matrix,{},None,{}, {})
        self.assertIsNone(c['patch'])
        self.assertIsNone(c['grade'])
        self.assertIsNone(c['primary_on_time'])
        self.assertIsNone(c['actor_status'])
        self.assertEqual(c['original_interruption']['partial_export']['native_status'],'completed')
        self.assertEqual(swe_results.compact(c),'导出超时（缺原评分）')
        self.assertIn('7 |', '\n'.join(swe_results.interrupted_exports_md([{'trials':[c]}],('Kiana','Codex','Claude Code'))))
        saved=receipt.read_bytes()
        with self.assertRaises(FileExistsError):
            self.caught()
        self.assertEqual(receipt.read_bytes(),saved)

    def test_generic_errors_wrong_command_and_short_timeout_do_not_issue_receipt(self):
        def raising(err):
            def export(*unused):
                raise err
            return export
        argv=timeout.expected_command(self.image,self.base,self.work)
        cases=[(subprocess.CalledProcessError(2,argv),subprocess.CalledProcessError),
               (subprocess.TimeoutExpired(['another','operation'],120),ValueError),
               (subprocess.TimeoutExpired(argv,130),ValueError)]
        for error,expected in cases:
            with self.subTest(error=error),self.assertRaises(expected):
                timeout.export_original(raising(error),self.folder,self.row,self.image,'completed')
            self.assertFalse((self.folder/'receipt.json').exists())
        with self.assertRaisesRegex(ValueError,'unrecognized'):
            timeout.export_original(raising(subprocess.TimeoutExpired(argv,120)),self.folder,self.row,self.image,'completed')
        self.assertFalse((self.folder/'receipt.json').exists())
        calls=[]
        def success(*args):
            calls.append(args)
            self.part.write_bytes(b'complete')
        self.assertTrue(timeout.export_original(success,self.folder,self.row,self.image,'completed'))
        self.assertEqual(calls,[(self.image,self.base,self.work,self.part)])
        self.assertFalse((self.folder/'receipt.json').exists())

    def test_partial_and_native_log_tampering_cannot_qualify_disposition(self):
        self.caught()
        receipt=json.loads((self.folder/'receipt.json').read_bytes())
        self.part.write_bytes(b'different')
        with self.assertRaisesRegex(ValueError,'bytes/digest'):
            timeout.verify_receipt(self.folder,self.protocol,self.ledger,receipt)
        self.part.write_bytes(b'partial')
        (self.work.parent/'turn-001.stdout').write_bytes(b'different')
        with self.assertRaisesRegex(ValueError,'diagnostic log'):
            timeout.verify_receipt(self.folder,self.protocol,self.ledger,receipt)
        with self.assertRaisesRegex(ValueError,'contradictory|invalid original'):
            timeout.verify_receipt(self.folder,self.protocol,self.ledger,{**receipt,'reward':1})
        with self.assertRaisesRegex(ValueError,'unbound partial'):
            timeout.verify_receipt(self.folder,self.protocol,self.ledger,{k:v for k,v in receipt.items() if k!='partial_export'})
        self.part.unlink()
        old={k:v for k,v in receipt.items() if k!='partial_export'}
        self.assertEqual(timeout.verify_receipt(self.folder,self.protocol,self.ledger,old)['partial_export'],None)

    def test_posthoc_provenance_binds_incident_to_original_files_and_time_window(self):
        self.caught()
        record=json.loads((self.folder/'receipt.json').read_bytes())
        detail=record['partial_export']
        detail['source']='posthoc_adjudication'
        detail.pop('native_logs')
        reports=self.root.parent.parent/'reports'
        reports.mkdir()
        incident_file=reports/'incident.json'
        incident=dict(original_trial_id=self.folder.name,task=self.task,matrix=str(self.matrix),
            product=self.row['product'],model=self.row['condition'],partial_patch={
                'source':timeout.stable_file(self.part),'stat_before_and_after_streaming_identical':True},
            local_protocol=self.ref,master_protocol={'sha256':timeout.SUITE_SHA},
            candidate_observer={'actor_exit_code':0},native_cli={'event_type_counts':{'thread.started':1,'turn.completed':1},
                **{k:timeout.stable_file(self.work.parent/('turn-001.'+k)) for k in ('stdout','stderr')}},
            timing={'actor_native_terminal_before_patch_open':True,'fourth_worker_started_after_patch_open_seconds':120.01,
                    'exporter_die_after_fourth_worker_start_seconds':10},
            exporter={'image':self.image,'container_lifetime_seconds':130,'helper_config':{
                'source':{'sha256':timeout.EXPORTER_SHA},'function':'docker_git_diff','host_docker_cli_timeout_seconds':120,
                'network':'none','configured_both_bind_mounts_readonly':True,'rootfs_readonly':True,
                'source_paths':{'/base':str(self.base),'/workspace':str(self.work)}}})
        incident_file.write_text(json.dumps(incident))
        verdict=reports/'adjudication.json'
        verdict.write_text(json.dumps({'incident':timeout.stable_file(incident_file)}))
        detail['provenance']=timeout.stable_file(verdict)
        self.assertEqual(timeout.verify_receipt(self.folder,self.protocol,self.ledger,record)['partial_export']['source'],
                         'posthoc_adjudication')
        incident['original_trial_id']='f'*64
        incident_file.write_text(json.dumps(incident))
        with self.assertRaisesRegex(ValueError,'digest mismatch'):
            timeout.verify_receipt(self.folder,self.protocol,self.ledger,record)
        detail['provenance']=timeout.stable_file(incident_file)
        with self.assertRaisesRegex(ValueError,'original seat disagree'):
            timeout.verify_receipt(self.folder,self.protocol,self.ledger,record)
