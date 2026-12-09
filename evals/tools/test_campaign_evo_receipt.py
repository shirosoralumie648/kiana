"""Bind a later SWE-EVO actor receipt to the exact bytes seen by the formal ledger."""
import copy
import hashlib
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import campaign_usage as campaign
from harbor_receipts import write_json


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def ref(path):
    return {'path':str(path),'sha256':sha(path)}


class PublicActorReceiptTests(unittest.TestCase):
    def setUp(self):
        temp=TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.data=Path(temp.name)
        self.run=self.data/'runs/evo-dask-high-formal-dec01-a'
        self.instance='dask__dask_2023.6.0_2023.6.1'
        self.run.mkdir(parents=True)
        task_dir=self.data/'datasets/engineering-public-reserve-b/actor'/self.instance
        task_dir.mkdir(parents=True)
        self.commit='853a6b0db11c17c6b36a54057fbd9b240b747919'
        public={'repo':'dask/dask','base_commit':self.commit,'problem_statement':'Implement the fixture release.'}
        write_json(task_dir/'task.json',public)
        products=('kiana','codex','claude-code')
        jobs=[]
        for repeat in range(1,4):
            for index,model in enumerate(campaign.formal.MODELS):
                for j in range(3):
                    product=products[(j+repeat-1+index)%3]
                    tid=f"{self.run.name}__{model.split('/')[-1]}__{product}__r{repeat}"
                    jobs.append(dict(trial_id=tid,repeat=repeat,product=product,model=model))
        self.planfile=self.run/'plan.json'
        self.plan=dict(instance=self.instance,stage='formal',jobs=jobs,effort='high',timeout_seconds=5400,
                       image='sha256:'+'1'*64,network='kiana-eval-actors',gateway='http://172.23.0.1:3437',
                       public_sha256=sha(task_dir/'task.json'),prompt_sha256='2'*64,source_sha256='3'*64,
                       revision='9b83d5af943ba7a17567336f5b18239f73960219',files={
                           'run_candidate.py':'44389c9faa78dad9f5896ca97348c52433d08bc807c5c872af6f5a3fdbfa5040',
                           'gateway_models.json':'88ca200ff44d97584608ab4c209ac7e6cc071d958f8637da45224702909fdbcd'})
        write_json(self.planfile,self.plan)
        self.plans={str(self.planfile):sha(self.planfile)}
        self.select_job(jobs[0])

    def select_job(self,job):
        self.job=job
        self.worker=self.run/self.job['trial_id']
        self.worker.mkdir()
        self.path=self.worker/'receipt.json'
        self.wire=self.data/'wiretap/isolated-actors-dec01'/self.worker.name
        self.wire.mkdir(parents=True)
        self.record=dict(product=self.job['product'],model=self.job['model'],image=self.plan['image'],
                         base_commit=self.commit,task=self.instance,timeout=self.plan['timeout_seconds'],
                         wiretap_tag=self.job['trial_id'],status='preparing',reward=None,requested_effort='high',
                         profile_sha256=self.plan['files']['gateway_models.json'],prompt_sha256=self.plan['prompt_sha256'],
                         effective_effort='high')

    def row(self,old='running',status='running'):
        write_json(self.path,self.receipt(old))
        return dict(track='engineering',task=self.instance,model=self.job['model'],repeat=self.job['repeat'],
                    condition='project',product=self.job['product'],run=str(self.run),manifest=str(self.planfile),
                    trial_id=self.job['trial_id'],status=status,actual_cost_usd=None,artifacts={'receipt':ref(self.path)})

    def receipt(self,status):
        value={**self.record,'status':status}
        if status=='submitted':
            value['turn']=dict(product=self.job['product'],channel='main',session_id='c0ffee00-0000-4444-8888-000000000001',
                               resumed=False,work_id=1,usage={},elapsed_seconds=2.0)
        if status in ('submitted','agent_timeout','product_error'):
            value['agent_seconds']=5400.1 if status=='agent_timeout' else 3.0
        return value

    def read(self,row):
        return campaign.read_claim('formal',row,self.plans,self.data,campaign.Inputs())

    def captured(self):
        model=self.job['model']
        write_json(self.wire/'turn-0001.req.json',{'model':model})
        write_json(self.wire/'turn-0001.meta.json',{'turn':1,'trial_id':self.job['trial_id'],'method':'POST',
                   'status_code':200,'path':'/v1/messages','response_summary':{'model':model,
                   'reported_usage':{'input_tokens':3,'cache_read_input_tokens':2,'cache_creation_input_tokens':0,
                                     'output_tokens':1},'usage_status':'complete','logical_tokens_observed':6}})
        tariff=self.data/'tariff.json'
        write_json(tariff,{model:{'tariffUsdPerMillion':{'input':1,'cacheRead':0.1,'cacheWrite':0,'output':2}}})
        return tariff

    def grade(self,*,trial=None,patch_sha=None):
        patch=self.worker/'candidate.patch'
        patch.write_bytes(b'original candidate patch')
        scored=self.worker/'scored.json'
        write_json(scored,{**self.job,'trial_id':trial or self.job['trial_id'],'status':'submitted','resolved':False,
                           'on_time_pass':False,'patch_sha256':patch_sha or sha(patch)})
        return patch,scored

    def test_forward_reconstruction_keeps_original_status_and_only_binds_usage(self):
        for previous in ('preparing','running'):
            options=('running','submitted','agent_timeout','product_error') if previous=='preparing' else (
                'submitted','agent_timeout','product_error')
            for current in options:
                for reported in ('running','overdue'):
                    with self.subTest(previous=previous,current=current,reported=reported):
                        row=self.row(previous,reported)
                        original=copy.deepcopy(row)
                        write_json(self.path,self.receipt(current))
                        claim=self.read(row)
                        self.assertEqual(claim['trace'],str(self.wire))
                        self.assertEqual(claim['status'],reported)
                        self.assertNotIn('reward',claim)
                        self.assertNotIn('resolved',claim)
                        self.assertEqual(row,original)
                        self.assertNotEqual(sha(self.path),row['artifacts']['receipt']['sha256'])
                        self.assertIn(ref(self.path),claim['sources'])

    def test_old_digest_must_match_frozen_writer_bytes(self):
        for wrong in ('invented','different_serialization'):
            with self.subTest(wrong=wrong):
                row=self.row()
                old=self.receipt('running')
                wrong_bytes=json.dumps(old,separators=(',',':')).encode() if wrong=='different_serialization' else b'another receipt'
                row['artifacts']['receipt']['sha256']=hashlib.sha256(wrong_bytes).hexdigest()
                write_json(self.path,self.receipt('submitted'))
                self.assertIsNone(self.read(row)['trace'])

    def test_codex_transition_checks_the_original_native_provider_url(self):
        self.select_job(next(job for job in self.plan['jobs'] if job['model']=='workbuddy/glm-5.3-flash'
                             and job['product']=='codex' and job['repeat']==2))
        row=self.row('running','running')
        write_json(self.path,self.receipt('submitted'))
        cfg=self.worker/'actor/home/.codex/config.toml'
        cfg.parent.mkdir(parents=True)
        native=('model_provider = "eval"\n[model_providers.eval]\nname = "Evaluation Gateway"\n'
                'wire_api = "responses"\nenv_key = "OPENAI_API_KEY"\nbase_url = ')
        route=self.plan['gateway']+'/trial/'+self.job['trial_id']+'/v1'
        cfg.write_text(native+json.dumps(route)+'\n')
        item=self.read(row)
        self.assertEqual(item['trace'],str(self.wire))
        self.assertIn(ref(cfg),item['sources'])
        cfg.write_text(native+json.dumps(route.replace(self.job['trial_id'],self.plan['jobs'][0]['trial_id']))+'\n')
        self.assertIsNone(self.read(row)['trace'])

    def test_nonstatus_fields_must_match_the_registration_even_if_old_sha_reconstructs(self):
        for field,wrong in [('image','sha256:'+'f'*64),('timeout',100),('requested_effort','low'),
                            ('effective_effort','low'),('prompt_sha256','f'*64),('profile_sha256','f'*64),
                            ('base_commit','f'*40),
                            ('task','another-task'),('wiretap_tag','another-job'),('model','another-model'),
                            ('product','foreign-cli')]:
            with self.subTest(field=field):
                row=self.row()
                write_json(self.path,{**self.receipt('running'),field:wrong})
                row['artifacts']['receipt']=ref(self.path)
                write_json(self.path,{**self.receipt('submitted'),field:wrong})
                self.assertIsNone(self.read(row)['trace'])

    def test_different_runner_revision_cannot_use_the_known_transition(self):
        row=self.row()
        self.plan['files']['run_candidate.py']='0'*64
        write_json(self.planfile,self.plan)
        self.plans[str(self.planfile)]=sha(self.planfile)
        write_json(self.path,self.receipt('submitted'))
        self.assertIsNone(self.read(row)['trace'])

    def test_terminal_rewrite_and_backward_transition_are_rejected(self):
        for old,status in [('submitted','awaiting_grade'),('submitted','running'),('agent_timeout','timeout'),
                           ('product_error','product_error'),('running','overdue')]:
            with self.subTest(old=old,status=status):
                row=self.row(old,status)
                updated=self.receipt('preparing' if old=='running' else old)
                if old!='running':
                    updated['agent_seconds']+=1.0
                write_json(self.path,updated)
                self.assertIsNone(self.read(row)['trace'])

    def test_running_ledger_with_previous_patch_or_score_proof_is_contradictory(self):
        for artifact in ('patch','scored'):
            with self.subTest(artifact=artifact):
                row=self.row('preparing','running')
                path=self.worker/('candidate.patch' if artifact=='patch' else 'scored.json')
                if artifact=='patch':
                    path.write_bytes(b'a previous patch')
                else:
                    write_json(path,{**self.job,'status':'submitted','resolved':True,'on_time_pass':True})
                row['artifacts'][artifact]=ref(path)
                write_json(self.path,self.receipt('submitted'))
                self.assertIsNone(self.read(row)['trace'])
                path.unlink()

    def test_grader_completion_after_submission_preserves_actor_receipt_and_usage(self):
        row=self.row('submitted','awaiting_grade')
        self.grade()
        tariff=self.captured()
        original=copy.deepcopy(row)
        item=self.read(row)
        self.assertEqual(item['trace'],str(self.wire))
        self.assertEqual(item['status'],'awaiting_grade')
        self.assertEqual(item['receipt_sha256'],ref(self.path)['sha256'])
        self.assertNotIn('resolved',item)
        totals=campaign.collect(self.data,[item],tariff,{}, {})['total']
        self.assertEqual((totals['requests'],totals['observed_logical_tokens_lower_bound']),(1,6))
        self.assertEqual(row,original)
        self.assertEqual(row['artifacts']['receipt'],ref(self.path))

    def test_actor_and_grader_advancing_together_requires_matching_job_and_patch(self):
        for mismatch in ('foreign_job','foreign_patch',None):
            with self.subTest(mismatch=mismatch):
                row=self.row('running','running')
                write_json(self.path,self.receipt('submitted'))
                patch,scored=self.grade(trial='another-trial' if mismatch=='foreign_job' else None,
                                        patch_sha='0'*64 if mismatch=='foreign_patch' else None)
                item=self.read(row)
                if mismatch:
                    self.assertIsNone(item['trace'])
                else:
                    self.assertEqual(item['trace'],str(self.wire))
                    self.assertEqual(item['status'],'running')
                    self.assertIn(ref(patch),item['sources'])
                    self.assertIn(ref(scored),item['sources'])
                    self.assertNotIn('resolved',item)
                patch.unlink()
                scored.unlink()

    def test_previously_missing_cell_can_bind_new_actor_only_after_original_two_controls(self):
        controls=[]
        for label,resolved in [('gold',True),('noop',False)]:
            path=(self.run.parent/f'swe-evo-dask-{label}-control-a'/'logs/run_evaluation'/label/label/
                  self.instance/'report.json')
            path.parent.mkdir(parents=True)
            write_json(path,{self.instance:{'resolved':resolved}})
            controls.append({'report':str(path),'sha256':sha(path),'resolved':resolved})
        self.plan['controls']=controls
        write_json(self.planfile,self.plan)
        self.plans[str(self.planfile)]=sha(self.planfile)
        rows=campaign.formal.public_rows(self.run,campaign.formal.Snapshot(),{},0,reserved=True,
                                         expected_instance=self.instance)
        row=next(r for r in rows if r['trial_id']==self.job['trial_id'])
        self.assertEqual(row['status'],'missing')
        self.assertNotIn('receipt',row['artifacts'])
        original=copy.deepcopy(row)
        write_json(self.path,self.receipt('running'))
        tariff=self.captured()
        valid=self.read(row)
        self.assertEqual(valid['trace'],str(self.wire))
        self.assertEqual(valid['status'],'missing')
        self.assertEqual(campaign.collect(self.data,[valid],tariff,{}, {})['total']['observed_logical_tokens_lower_bound'],6)
        write_json(Path(controls[0]['report']),{self.instance:{'resolved':False}})
        self.assertIsNone(self.read(row)['trace'])
        self.assertEqual(row,original)


if __name__=='__main__':
    unittest.main()
