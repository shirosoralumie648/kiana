import hashlib
from itertools import product
import json
from pathlib import Path
import tempfile
import unittest

import campaign_sensitivity as campaign
from eval_manifest import generate_plan


def put(path, data):
    path.parent.mkdir(parents=True,exist_ok=True)
    raw=json.dumps(data).encode()
    path.write_bytes(raw)
    return hashlib.sha256(raw).hexdigest()


class ClaimsTests(unittest.TestCase):
    def setUp(self):
        temp=tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.data=Path(temp.name)
        self.run=self.data/'runs'/campaign.COHORT
        self.strict=self.data/'runs'/campaign.FORMAL/'plan.json'
        tasks=[dict(task='task-'+family,directory=directory,family=family,sha256='a'*64)
               for family,directory in campaign.DIRECTORIES.items()]
        blocks=[]
        for task,model in product(tasks,campaign.MODELS):
            suffix=f"{task['directory']}__m{campaign.MODELS.index(model)+1}__r1"
            blocks.append(dict(id=campaign.FORMAL+'__'+suffix,model=model,repeat=1,
                               task=task['task'],directory=task['directory'],products=list(campaign.PRODUCTS),
                               conditions=list(campaign.ORDERS)))
        config=dict(image='hash',model_profiles=list(campaign.MODELS),timeout_seconds=900,network='private',
                    base_url='http://fixture.local',total_token_cap=1,reasoning_effort='high')
        strict_plan=dict(suite='work-switch-formal-v1',tasks=tasks,blocks=blocks,planned_trials=432,**config)
        sha=put(self.strict,strict_plan)
        self.blocks=[{**b,'source_block':b['id'],'id':b['id'].replace(campaign.FORMAL,campaign.COHORT)} for b in blocks]
        self.plan=dict(suite=campaign.SUITE,checkpoint_policy='continue',source_formal_plan=str(self.strict),
                       source_formal_plan_sha256=sha,source_formal_denominator=432,planned_trials=48,tasks=tasks,
                       blocks=self.blocks,**config)
        put(self.run/'plan.json',self.plan)
        ledger=generate_plan(dict(run_id=campaign.COHORT,products=list(campaign.PRODUCTS),suites=[
            dict(suite=campaign.SUITE+'/'+m,tasks=[t['task'] for t in tasks],conditions=list(campaign.ORDERS),repeats=1)
            for m in campaign.MODELS]))
        self.trial=ledger['trials'][0]
        put(self.run/'trial_plan.json',ledger)
        b=self.blocks[0]
        local=dict(suite=campaign.SUITE,checkpoint_policy='continue',suite_sha256=tasks[0]['sha256'],model=b['model'],
                   task=b['task'],image='hash',reasoning_effort='high',timeout_seconds=900,network='private',
                   trials=[dict(product=p,condition=c) for p,c in product(campaign.PRODUCTS,campaign.ORDERS)])
        put(self.run/b['id']/'plan.json',local)
        self.tag=b['id']+'__kiana__serial'
        self.receipt=self.run/b['id']/'kiana/serial/receipt.json'
        self.raw=dict(task=b['task'],model=b['model'],product='kiana',condition='serial',checkpoint_policy='continue',
                      wiretap_tag=self.tag,image='hash',timeout_seconds=900,status='running')
        put(self.receipt,self.raw)
        self.trace=self.data/'wiretap/isolated-actors-dec01'/self.tag
        self.trace.mkdir(parents=True)

    def rows(self):
        return campaign.claims(self.data)

    def test_48_unique_budgets_and_current_identity(self):
        rows=self.rows();first=rows[0]
        self.assertEqual(len({r['cell_id'] for r in rows}),48)
        self.assertEqual(first['cell_id'],self.trial['trial_id'])
        self.assertEqual((first['trace'],first['status'],first['in_progress']),(str(self.trace),'running',True))
        self.assertEqual(len(first['sources']),5)
        self.assertTrue(all(r['trace'] is None for r in rows[1:]))
        self.assertTrue(all(r['group']=='switch_sensitivity' for r in rows))
        self.assertTrue(first['source_design_block'].startswith(campaign.FORMAL))

    def test_wrong_strict_source_or_tag_never_links_cost(self):
        put(self.receipt,dict(self.raw,wiretap_tag=self.tag.replace(campaign.COHORT,campaign.FORMAL)))
        self.assertEqual((self.rows()[0]['status'],self.rows()[0]['trace']),('unverified',None))
        put(self.strict,{'unexpected':'foreign plan'})
        with self.assertRaises((ValueError,KeyError)):
            self.rows()

    def test_orphan_and_symlinked_traces_do_not_duplicate_another_trial(self):
        self.receipt.unlink()
        self.assertIsNone(self.rows()[0]['trace'])
        put(self.receipt,self.raw)
        self.trace.rmdir()
        elsewhere=self.data/'wiretap/another-run';elsewhere.mkdir()
        self.trace.symlink_to(elsewhere,target_is_directory=True)
        self.assertEqual((self.rows()[0]['status'],self.rows()[0]['trace']),('unverified',None))


if __name__=='__main__':
    unittest.main()
