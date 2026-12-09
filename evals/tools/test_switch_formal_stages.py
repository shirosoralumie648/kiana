"""Offline strict-controller accounting, including partial receipts and both delivery orders."""
import hashlib
from itertools import product
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from uuid import uuid4

from eval_manifest import generate_plan
import switch_formal_stages as report


def grade(stage, passed):
    return dict(phase=stage, passed=passed, checks=[dict(id='independent-test',passed=passed)])


def turn(stage, client, a, b):
    key='B' if stage=='b-done' else 'A'
    is_kiana=client=='kiana'
    return dict(event='final' if stage=='a-done' else stage,channel='main' if is_kiana else key,work=key,
                product=client,session_id=a if is_kiana or key=='A' else b,resumed=stage!='a-start' if is_kiana else stage=='a-done',
                work_id=(1 if key=='A' else 2) if is_kiana else None,checkpoint=grade(stage,True))


def make(condition,client,first=None):
    a,b=str(uuid4()),str(uuid4())
    turns=[]
    for stage in report.ORDER[condition]:
        turns.append(turn(stage,client,a,b))
        if stage==first:
            turns[-1]['checkpoint']=grade(stage,False)
            return dict(status='checkpoint_failed',turns=turns,reward=0)
    return dict(status='completed',turns=turns,reward=int(first!='final'),final=grade('final',first!='final'))


class StageTests(unittest.TestCase):
    def test_gated_off_and_unknown_have_distinct_denominators(self):
        r=report.analyze(make('switch','codex','a-start'),'switch','codex')
        self.assertEqual(r['return_to_a'],'withheld')
        self.assertEqual(r['first_failure'],'a-start')
        for later in ('b-done','a-done','final'):
            self.assertEqual(r['stages'][later],dict(delivery='withheld',passed=None,failed_checks=[]))
        raw={'status':'running','turns':[],'reward':None}
        other=report.analyze(raw,'switch','codex')
        summary=report.summarize([r,other])
        self.assertEqual(summary['stages']['b-done'],dict(confirmed=0,graded=0,failed=0,withheld=1,unknown=1))
        self.assertEqual(summary['failed'],1)

    def test_failure_at_return_and_final_count_separately(self):
        for c in report.PRODUCTS:
            for first in ('a-done','final'):
                with self.subTest(c=c,first=first):
                    raw=make('switch',c,first)
                    r=report.analyze(raw,'switch',c)
                    self.assertEqual(r['return_to_a'],'verified')
                    self.assertEqual(r['first_failure'],first)
                    self.assertEqual(r['stages']['final']['passed'],False if first=='final' else None)
                    raw['turns'][-1]['session_id']=str(uuid4())
                    self.assertEqual(report.analyze(raw,'switch',c)['return_to_a'],'unknown')
        serial=report.analyze(make('serial','kiana','a-done'),'serial','kiana')
        self.assertEqual(serial['stages']['b-done']['delivery'],'withheld')
        self.assertEqual(serial['return_to_a'],'serial')

    def test_timeouts_before_or_after_cli_confirmation_do_not_create_grader_failures(self):
        full=make('switch','codex')['turns']
        for turns,stage,operation in ((full[:1],'b-done','before_native_confirmation'),
                                     (full,'final','independent_grader')):
            raw={'status':'agent_timeout','turns':turns,'reward':None}
            r=report.analyze(raw,'switch','codex')
            self.assertEqual(r['timeout_boundary'],dict(stage=stage,operation=operation))
            self.assertEqual(report.summarize([r])['failed'],0)
            self.assertEqual(report.summarize([r])['timeouts'],1)
        del full[-1]['checkpoint']
        r=report.analyze({'status':'agent_timeout','turns':full,'reward':None},'switch','codex')
        self.assertEqual(r['timeout_boundary'],dict(stage='a-done',operation='checkpoint'))
        self.assertEqual(r['stages']['a-done']['delivery'],'confirmed')
        self.assertIsNone(r['stages']['a-done']['passed'])

    def test_rejects_continued_or_inconsistent_traces_and_masks_free_text(self):
        raw=make('serial','claude-code','final')
        raw['final']['checks'][0]['id']='text that could contain identifiers'
        self.assertTrue(report.analyze(raw,'serial','claude-code')['stages']['final']['failed_checks'][0].startswith('check-'))
        raw['turns'][0]['checkpoint']=grade('a-start',False)
        with self.assertRaisesRegex(ValueError,'advanced'):
            report.analyze(raw,'serial','claude-code')
        raw['checkpoint_policy']='continue'
        with self.assertRaisesRegex(ValueError,'policy'):
            report.analyze(raw,'serial','claude-code')

    def test_full_432_ledger_and_unobserved_cells_are_private_and_read_only(self):
        with TemporaryDirectory() as tmp:
            root=Path(tmp)
            def put(p,d):
                p.parent.mkdir(parents=True,exist_ok=True)
                p.write_text(json.dumps(d))
            tasks=[dict(task=f'{family}-{i}',family=family,directory=f'{family}-{i}',sha256='1'*64)
                   for family,i in product(report.FAMILIES,range(3))]
            blocks=[dict(id=f'b{i}',task=t['task'],directory=t['directory'],model=m,repeat=n,
                    products=report.PRODUCTS,conditions=list(report.ORDER))
                    for i,(t,m,n) in enumerate(product(tasks,report.MODELS,range(1,4)))]
            driver=root/'runner/tools/run_native_switch.py'
            driver.parent.mkdir(parents=True)
            driver.write_bytes(b'fixture controller')
            ledger=generate_plan(dict(run_id=root.name,products=list(report.PRODUCTS),suites=[dict(
                suite=report.SUITE+'/'+m,tasks=[t['task'] for t in tasks],conditions=list(report.ORDER),repeats=3)
                for m in report.MODELS]))
            plan=dict(suite=report.SUITE,planned_trials=432,reasoning_effort='high',model_profiles=report.MODELS,
                      image='sha',network='internal',timeout_seconds=100,runner={'tools/run_native_switch.py':
                      hashlib.sha256(driver.read_bytes()).hexdigest()},tasks=tasks,blocks=blocks)
            put(root/'plan.json',plan)
            put(root/'trial_plan.json',ledger)
            b=blocks[0]
            put(root/b['id']/'plan.json',dict(task=b['task'],model=b['model'],suite=report.SUITE,suite_sha256='1'*64,
                trials=[dict(product=c,condition=k) for c,k in product(report.PRODUCTS,report.ORDER)],
                **{k:plan[k] for k in ('reasoning_effort','image','network','timeout_seconds')}))
            raw=make('switch','kiana','b-done')
            path=root/b['id']/'kiana/switch/receipt.json'
            raw.update(task=b['task'],model=b['model'],product='kiana',condition='switch',image='sha',timeout_seconds=100,
                       wiretap_tag=b['id']+'__kiana__switch')
            put(path,raw)
            result=report.build(root)
            self.assertEqual(result['totals']['status'],{'unobserved':431,'checkpoint_failed':1})
            self.assertEqual(result['by_family']['routine']['first_failure']['b-done'],1)
            self.assertEqual([x['planned'] for x in result['by_product_model_condition']],[36]*12)
            self.assertEqual(len(result['example_trial_ids']),1)
            self.assertNotIn(raw['turns'][0]['session_id'],json.dumps(result))
            raw['image']='changed'
            put(path,raw)
            self.assertEqual(report.build(root)['totals']['status'],{'unobserved':431,'evidence_review':1})
            plan['suite']='work-switch-sensitivity-continue-v1'
            put(root/'plan.json',plan)
            with self.assertRaisesRegex(ValueError,'432-cell'):
                report.build(root)


if __name__=='__main__':
    unittest.main()
