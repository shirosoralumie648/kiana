"""Checks for fixed denominators, immutable evidence, pending admission and complete pairing."""
import hashlib
from itertools import product
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).resolve().parent))
from eval_manifest import generate_plan
import formal_report as report


def write(path,obj):
    path.parent.mkdir(exist_ok=True,parents=True)
    body=json.dumps(obj).encode()
    path.write_bytes(body)
    return hashlib.sha256(body).hexdigest()


def ledger(name,suites):
    return generate_plan(dict(run_id=name,products=list(report.PRODUCTS),suites=suites))


def snapshot(root):
    swe=[f'issue-{i}' for i in range(60)]
    switches=[f'switch-{i}' for i in range(12)]
    plan=ledger('swe',[dict(suite='swe-pro-v2-formal',tasks=swe,conditions=list(report.MODELS),repeats=1)])
    write(root/'swe'/'protocol.json',dict(effort='high',plan=plan,images={s:'sha256:test' for s in swe},external_matrices={}))
    suites=[dict(suite='ws/'+m,tasks=switches,conditions=['serial','switch'],repeats=3) for m in report.MODELS]
    write(root/'switch'/'trial_plan.json',ledger('switch',suites))
    blocks=[dict(task=t,model=m,repeat=r,id=f'{t}-{i}-{r}') for t in switches
            for i,m in enumerate(report.MODELS) for r in range(1,4)]
    write(root/'switch'/'plan.json',dict(suite='ws',reasoning_effort='high',image='sha256:test',timeout_seconds=60,
                                         tasks=[dict(task=t,sha256='input') for t in switches],blocks=blocks))
    held=['a','b','c','d']
    write(root/'held'/'plan.json',dict(reasoning_effort='high',ledger=ledger('held',[
        dict(suite='engineering-heldout',tasks=held,conditions=list(report.MODELS),repeats=3)])))
    controls=[]
    for passed in (True,False):
        path=root/f'control-{passed}.json'
        controls.append(dict(report=str(path),resolved=passed,sha256=write(path,{report.DVC:{'resolved':passed}})))
    jobs=[dict(repeat=r,model=m,product=p,trial_id=f'{i}-{r}-{p}') for i,m in enumerate(report.MODELS)
          for r,p in product(range(1,4),report.PRODUCTS)]
    write(root/'dvc'/'plan.json',dict(stage='formal',instance=report.DVC,effort='high',controls=controls,jobs=jobs))
    return blocks


class FormalReportTests(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name)
        self.block=snapshot(self.root)[0]

    def build(self):
        return report.build(self.root,'swe','switch','held','dvc',None)

    def switch_receipt(self,prod,passed=True):
        b=self.block
        out=self.root/'switch'/b['id']
        write(out/'plan.json',dict(suite_sha256='input',model=b['model'],reasoning_effort='high'))
        record=dict(task=b['task'],product=prod,condition='switch',model=b['model'],image='sha256:test',
                    status='completed',reward=int(passed),final={'passed':passed,'checks':[{'passed':passed}]})
        path=out/prod/'switch'/'receipt.json'
        write(path,record)
        return path

    def test_blank_ledger_keeps_all_900_without_estimated_spend(self):
        result=self.build()
        self.assertEqual(result['total']['planned'],900)
        self.assertEqual(result['total']['missing'],882)
        self.assertEqual(result['total']['unbound'],18)
        self.assertEqual(result['total']['terminal'],0)
        self.assertEqual([r['planned'] for r in result['tracks'].values()],[360,432,108])
        self.assertEqual(len(result['comparisons']),300)
        self.assertFalse(any(x['observed'] for x in result['comparisons']))
        self.assertIsNone(result['total']['actual_cost_usd'])

    def test_control_block_preserves_six_places_and_exposes_grader_evidence(self):
        task='issue-0'
        short=hashlib.sha256(task.encode()).hexdigest()[:16]
        controls=self.root/'swe'/'tasks'/short/'controls'/'attempt-001'
        write(self.root/'swe'/'queue.json',{task:dict(status='control_mismatch',evidence=str(controls))})
        write(controls/'nop'/'result.json',dict(task=task,image=report.REGISTRY+'@sha256:test',control='nop',
                                               verified=False,required=3,passed=3,reward='1',exit_code=0))
        result=self.build()
        six=[r for r in result['trials'] if r['task']==task]
        self.assertEqual([r['status'] for r in six],['control_invalid']*6)
        self.assertTrue(all('nop' in r['artifacts'] for r in six))
        self.assertEqual(result['total']['terminal'],0)
        self.assertEqual(result['total']['planned'],900)
        self.assertEqual(result['total']['missing'],876)
        self.assertIn('control_mismatch',report.markdown(result,self.root/'report.json'))
        self.assertFalse(any(x['observed'] for x in result['comparisons']))
        (controls/'nop'/'result.json').unlink()
        self.assertEqual(self.build()['swe_control_blocks'][0]['status'],'control_review')

    def test_waiting_for_disk_preserves_last_invalid_control_until_rechecked(self):
        task = 'issue-0'
        short = hashlib.sha256(task.encode()).hexdigest()[:16]
        controls = self.root/'swe'/'tasks'/short/'controls'
        write(self.root/'swe'/'queue.json', {task: {'status': 'awaiting_disk'}})
        oracle = dict(task=task, image=report.REGISTRY+'@sha256:test', control='oracle',
                      verified=False, required=2, passed=0, reward='0', exit_code=1)
        write(controls/'attempt-001'/'oracle'/'result.json', oracle)
        block = self.build()['swe_control_blocks'][0]
        self.assertEqual((block['status'], block['queue_status']), ('control_invalid', 'awaiting_disk'))
        write(controls/'attempt-002'/'oracle'/'result.json',
              dict(oracle, verified=True, reward='1', passed=2, exit_code=0))
        self.assertEqual(self.build()['swe_control_blocks'][0]['status'],'control_invalid')
        write(controls/'attempt-002'/'nop'/'result.json',dict(oracle,control='nop',verified=True))
        self.assertEqual(self.build()['swe_control_blocks'], [])

    def test_registered_public_pair_alone_clears_stale_queue_and_keeps_original(self):
        task = 'issue-0'
        image = report.REGISTRY+'@sha256:test'
        root = self.root/'swe'
        work = root/'tasks'/hashlib.sha256(task.encode()).hexdigest()[:16]
        original = work/'controls/attempt-001'
        replacement = work/'controls/attempt-002'
        old = dict(task=task,image=image,control='oracle',verified=False,required=2,passed=0,
                   reward='0',exit_code=1,verifier_protocol={'version':2,'shell':['/bin/bash','-c'],'network':'none'})
        old_hash = write(original/'oracle/result.json',old)
        write(root/'queue.json',{task:dict(status='running_controls_or_matrix')})
        write(work/'upstream-verifier-registration.json',{'probe':'verified'})
        # Neither an exploratory public bridge probe nor a second offline pair releases the prior failure.
        write(replacement/'oracle/result.json',dict(old,verified=True,passed=2,reward='1',exit_code=0))
        write(replacement/'nop/result.json',dict(old,control='nop',verified=True))
        self.assertEqual(self.build()['swe_control_blocks'][0]['status'],'control_invalid')
        source = self.root/'upstream'/task
        local = work/(root.name+'-'+work.name)
        native = ledger(local.name,[dict(suite='swe-pro-v2-formal',tasks=[task],
                                         conditions=list(report.MODELS),repeats=1)])
        ids = [trial['trial_id'] for trial in native['trials']]
        registration_sha = write(work/'verifier-registration.json',
                                 dict(task=task,task_toml=str(source/'task.toml'),matrix=str(local),native_trial_ids=ids))
        # The production validator rejects an invalid task, matrix, digest, or incomplete/wrong-profile pair.
        self.assertEqual(self.build()['swe_control_blocks'][0]['status'],'control_invalid')
        records = [dict(old,control=k,verified=True,reward=str(n),passed=n*2,exit_code=1-n,
                        verifier_protocol=report.PUBLIC_VERIFIER,verifier_registration_sha256=registration_sha)
                   for k,n in (('oracle',1),('nop',0))]
        for record in records:
            write(replacement/record['control']/'result.json',record)
        def pair(actual_work,actual_task,actual_image):
            self.assertEqual((actual_work,actual_task,actual_image),(work,task,image))
            return replacement,records,registration_sha
        with patch.object(report,'validated_pair',side_effect=pair):
            result = self.build()
        self.assertFalse(result['swe_control_blocks'])
        audit = result['swe_control_rechecks'][0]
        self.assertEqual(audit['earlier_failures'][0]['controls']['oracle']['sha256'],old_hash)
        cells = [r for r in result['trials'] if r['task']==task]
        self.assertEqual(len(cells),6)
        self.assertTrue(all(r['status']=='missing' and r['control_recheck']['registration']['sha256']==registration_sha
                            for r in cells))
        write(local/'protocol.json',dict(effort='high',plan=native,official_image=image,controls=records,
                                         verifier_registration_sha256=registration_sha))
        candidate = local/ids[0]
        write(source/'tests/config.json',dict(fail_to_pass=['F'],pass_to_pass=['P']))
        candidate.mkdir(parents=True)
        change = candidate/'candidate.patch'
        change.write_bytes(b'submitted change')
        write(candidate/'receipt.json',dict(trial_id=ids[0],status='completed',reward=1,profile_observed=True,
                                            patch_sha256=hashlib.sha256(change.read_bytes()).hexdigest()))
        grade = candidate/'grade'
        invocation = dict(verifier_protocol=report.PUBLIC_VERIFIER,task=task,image=image,kind='patch',
                          verifier_registration_sha256=registration_sha,
                          argv=report.verifier_command(source,image,'patch',change,report.PUBLIC_VERIFIER))
        write(grade/'invocation.json',invocation)
        for name in report.PUBLIC_RAW:
            (grade/name).write_text('1\n' if name=='reward.txt' else 'raw\n')
        write(grade/'output.json',dict(tests=[dict(name=n,status='PASSED') for n in ('F','P')]))
        hashes = {n:report.digest_file(grade/n) for n in report.PUBLIC_RAW}
        verdict = dict(reward=1,exit_code=0,required=2,passed=2,consistent=True,artifacts_sha256=hashes,
                       verifier_protocol=report.PUBLIC_VERIFIER,verifier_registration_sha256=registration_sha)
        write(grade/'result.json',verdict)
        def status():
            with patch.object(report,'validated_pair',side_effect=pair):
                return next(r['status'] for r in self.build()['trials'] if r.get('local_trial_id')==ids[0])
        self.assertEqual(status(),'passed')
        write(grade/'invocation.json',dict(invocation,verifier_registration_sha256='another-registration'))
        self.assertEqual(status(),'stale')
        write(grade/'invocation.json',invocation)
        write(grade/'output.json',dict(tests=[dict(name='F',status='PASSED')]))
        self.assertEqual(status(),'stale')
        write(grade/'result.json',dict(verdict,artifacts_sha256={**hashes,'output.json':report.digest_file(grade/'output.json')}))
        self.assertEqual(status(),'stale')

    def test_requires_complete_triplet_and_matching_version(self):
        self.switch_receipt('kiana')
        self.switch_receipt('codex',False)
        result=self.build()
        self.assertFalse(any(x['observed'] for x in result['comparisons']))
        last=self.switch_receipt('claude-code')
        paired=[x for x in self.build()['comparisons'] if x['observed']]
        self.assertEqual(len(paired),1)
        self.assertEqual(paired[0]['paired_outcomes'],{
            'kiana / codex':'win','kiana / claude-code':'tie','codex / claude-code':'loss'})
        wrong=json.loads(last.read_bytes())
        wrong['model']='different-version'
        write(last,wrong)
        mismatch=self.build()
        self.assertEqual(mismatch['total']['stale'],1)
        self.assertFalse(any(x['observed'] for x in mismatch['comparisons']))

    def test_placeholder_cannot_bind_to_unverified_public_control(self):
        p=self.root/'dvc'/'plan.json'
        plan=json.loads(p.read_text())
        plan['instance']=report.DASK
        write(self.root/'new'/'plan.json',plan)
        rows=list(report.public_rows(self.root/'new',report.Snapshot(),{},0,reserved=True))
        self.assertEqual(len(rows),18)
        self.assertTrue(all(x['status']=='unbound' for x in rows))

    def test_running_past_deadline_is_not_claimed_as_a_confirmed_timeout(self):
        row={}
        report.in_progress(row,10,5,20)
        self.assertEqual(row['status'],'overdue')
        self.assertEqual(report.classify('agent_timeout',None),'timeout')

    def test_public_matrix_final_grade_error_preserves_unknown_artifact_score(self):
        root=self.root/'dvc'
        plan=json.loads((root/'plan.json').read_bytes())
        job=plan['jobs'][0]
        directory=root/job['trial_id']
        directory.mkdir()
        (directory/'candidate.patch').write_bytes(b'patch retained')
        def read(raw):
            row={'artifacts':{}}
            report.public_unscored(row,{'status':raw},job,plan,root,report.Snapshot())
            return row
        self.assertEqual(read('submitted')['status'],'awaiting_grade')
        finals=[{**j,'status':'infra_review','resolved':None,'on_time_pass':None,'error_type':'RuntimeError'}
                for j in plan['jobs']]
        write(root/'report.json',dict(planned=len(finals),rows=finals))
        for raw,expected in [('submitted','infra_error'),('agent_timeout','timeout')]:
            row=read(raw)
            self.assertEqual((row['status'],row['raw_status'],row['grade_disposition']),
                             (expected, raw, 'official_score_unavailable'))
            self.assertEqual(set(row['artifacts']),{'matrix_final','unscored_patch'})
        finals[0]['model']='mismatched'
        write(root/'report.json',dict(planned=len(finals),rows=finals))
        with self.assertRaisesRegex(ValueError,'conflicts'):
            read('submitted')

    def test_swe_timeout_precedes_patch_grade_and_unscored_submission_is_pending(self):
        swe=self.root/'swe'
        frozen=json.loads((swe/'protocol.json').read_text())
        cell=frozen['plan']['trials'][0]
        key=cell['task']
        digest=hashlib.sha256(key.encode()).hexdigest()[:16]
        matrix=swe/'tasks'/digest/(swe.name+'-'+digest)
        write(matrix/'protocol.json',dict(effort='high',official_image='official@sha256:test',plan={'trials':[cell]}))
        out=matrix/cell['trial_id']
        write(out/'submitted.json',dict(status='agent_timeout',patch_sha256='patch'))
        def result():
            return next(r for r in self.build()['trials'] if r['trial_id']==cell['trial_id'])
        self.assertEqual(result()['status'],'awaiting_grade')
        write(out/'receipt.json',dict(trial_id=cell['trial_id'],status='agent_timeout',actor_status='agent_timeout',
                                      reward=1,profile_observed=True,patch_sha256='patch'))
        self.assertEqual(result()['status'],'timeout')
        write(out/'receipt.json',dict(trial_id=cell['trial_id'],status='unclassified_error',actor_status='agent_timeout',
                                      reward=1,profile_observed=False,patch_sha256='patch'))
        self.assertEqual(result()['status'],'unverified')
        legacy=dict(trial_id=cell['trial_id'],status='product_error',reward=1,profile_observed=True,patch_sha256='patch')
        write(out/'receipt.json',legacy)
        self.assertEqual(result()['status'],'unverified')
        native={'schema':1,'kind':'successful_terminal_invalid_session','exit_code':0}
        write(out/'submitted.json',dict(status='unclassified_error',native_error=native,patch_sha256='patch'))
        transport=dict(schema=1,valid_identity_and_profile=True,requests=1,successful_responses=1,
                       upstream_unavailable_responses=0)
        request=dict(turn='turn-0001',model=cell['condition'],returned_model=cell['condition'],http_status=200,effort='high')
        wire={'turns':[dict(turn=1,status_code=200,usage_status='complete',stop_reason='completed')]}
        proof=dict(trial_id=cell['trial_id'],status='product_error',product=cell['product'],model=cell['condition'],
                   native=native,transport=transport,request_profile_sha256=write(out/'request_profile.json',[request]),
                   wiretap_summary_sha256=write(out/'wiretap_summary.json',wire))
        write(out/'receipt.json',{**legacy,'attribution_sha256':write(out/'attribution.json',proof)})
        self.assertEqual(result()['status'],'product_error')
        write(out/'request_profile.json',[])
        self.assertEqual(result()['status'],'stale')


if __name__=='__main__':
    unittest.main()
