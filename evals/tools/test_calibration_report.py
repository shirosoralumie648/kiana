"""Offline regression checks for calibration denominators and independent cost/grade evidence."""
import json
from pathlib import Path
import tempfile
import unittest

import calibration_report as report


def put(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value))


class CalibrationTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.runs = self.root/'runs'
        self.trace = self.root/'wiretap'
        self.model = report.MODELS[1]
        self.dispatch = self.runs/report.DISPATCH/'plan.json'

    def test_missing_is_not_planned_or_graded(self):
        result = report.build(self.runs, self.trace)
        self.assertEqual(result['high']['summary']['by_status'], {'missing': 96})
        self.assertEqual(result['durable_queue_efforts']['summary']['by_status'], {'missing': 18})
        self.assertEqual([x['cells'] for x in result['high']['by_track'].values()], [36,48,12])
        self.assertEqual(result['high']['summary']['dispatched'], 0)
        put(self.dispatch, {'jobs': [dict(id='switch-incident-glm-high-a', track='switch',
            task='incident-research', model=self.model, level='high', cells=6)], 'suite_hashes':{}})
        put(self.runs/'switch-incident-glm-high-a'/'plan.json', {'task':'work-switch-incident-research-v1'})
        self.assertEqual(report.build(self.runs,self.trace)['high']['summary']['by_status'], {'missing':96})

    def test_model_cli_table_keeps_all_six_rows_and_fixed_plan_denominators(self):
        data=report.build(self.runs,self.trace)
        cells=data['high']['cells']
        rows=report.high_comparison(cells)
        self.assertEqual(len(rows),6)
        self.assertTrue(all(r.endswith('| 0/6 | 0/8 | 0/2 | 0/16 | 16 |') for r in rows))
        self.assertEqual(len(set(r.split('|')[1].strip() for r in rows)),2)
        table=report.md(data,self.root/'snapshot.json',self.root/'preview.md')
        link=table.split('[逐生成请求的独立模型与推理档位复核](',1)[1].split(')',1)[0]
        self.assertEqual((self.root/link).resolve(),report.EVALS.parent/'target/kiana-eval-reports/three-way-calibration-inference-review.md')
        invalid=[dict(c) for c in cells]
        invalid[0]['track']='engineering'
        with self.assertRaisesRegex(ValueError,'allocation'):
            report.high_comparison(invalid)
        with self.assertRaisesRegex(ValueError,'distinct'):
            report.high_comparison([*cells[:-1],cells[0]])

    def test_unverified_is_closed_and_a_future_verdict_updates_only_its_own_group(self):
        cells=report.build(self.runs,self.trace)['high']['cells']
        group=[r for r in cells if (r['model'],r['product'])==(report.MODELS[0],'kiana')]
        for r in group:
            r['status']='passed'
        swe=[r for r in group if r['track']=='swe']
        swe[0]['status']='awaiting_grade'
        swe[1]['status']='unverified'
        eng=next(r for r in group if r['track']=='engineering')
        eng.update(status='timeout',independent_grade_passed=True)
        first=report.high_comparison(cells)
        self.assertTrue(first[0].endswith('| 4/6 | 8/8 | 1/2 | 13/16 | 1 |'))
        swe[0]['status']='passed'
        swe[1]['status']='failed'
        later=report.high_comparison(cells)
        self.assertTrue(later[0].endswith('| 5/6 | 8/8 | 1/2 | 14/16 | 0 |'))
        self.assertEqual(first[1:],later[1:])

    def test_timeout_grade_and_effort_cost(self):
        name = 'queue-glm-high-cal-a'
        root = self.runs/name
        put(self.dispatch, {'jobs': [dict(id=name, track='engineering', task='durable-queue',
            model=self.model, level='high', cells=3)], 'suite_hashes':{'durable-queue':'suite-digest'}})
        def rows():
            result = report.build(self.runs, self.trace)
            match = [r for r in result['durable_queue_efforts']['cells']
                     if r['model']==self.model and r['requested_effort']=='high']
            duplicate = [r for r in result['high']['cells'] if r['task']==report.QUEUE and r['model']==self.model]
            self.assertEqual(match, duplicate)
            return match
        self.assertEqual([r['status'] for r in rows()], ['planned']*3)
        trials = []
        for client in report.PRODUCTS:
            t = dict(suite='engineering-calibration', task=report.QUEUE, product=client,
                     condition='product-work', repeat=1)
            trials.append({**t,'trial_id':report.trial_id(name,t)})
        put(root/'manifest.json',dict(model=self.model,reasoning_effort='high',effective_effort='high',
            network='kiana-eval-actors',profile_sha256=report.digest_file(report.CATALOG),
            suite_sha256='suite-digest',plan=dict(run_id=name,trials=trials)))
        ident = trials[0]['trial_id']
        grade = root/ident/'external_grade.json'
        put(grade,dict(passed=True,checks=[dict(id='queue',passed=True)]))
        put(root/(ident+'.json'),dict(trial_id=ident,attempt=1,status='agent_timeout',
            reward=1,evidence=str(grade),cost_usd=9.99))
        trace = self.trace/('kiana__'+ident)
        put(trace/'turn-001.req.json',{'model':self.model,'reasoning':{'effort':'high'}})
        put(trace/'turn-001.meta.json',{'status_code':200,'response_summary':{'model':self.model}})
        wire = root/(ident+'.wiretap.json')
        put(wire,dict(trial_dir=str(trace),totals=dict(turns=1,input_tokens=1000,
            output_tokens=300,cache_read_tokens=4000,cache_write_tokens=0,unclassified_input_tokens=0,
            logical_tokens=5300),usage_coverage=dict(complete=1,requests=1)))
        r = rows()[0]
        self.assertEqual(r['status'],'timeout')
        self.assertIs(r['independent_grade_passed'],True)
        self.assertIsNone(r['actual_cost_usd'])
        self.assertAlmostEqual(r['estimate_usd'],(1000*.11952+4000*.03436+300*.41831)/1e6)
        put(trace/'turn-002.req.json',{'model':self.model,'reasoning':{'effort':'low'}})
        r = rows()[0]
        self.assertIsNone(r['estimate_usd'])
        self.assertEqual(r['status'],'stale')
        (trace/'turn-002.req.json').unlink()
        put(grade,dict(passed=False,checks=[dict(id='queue',passed=True)]))
        self.assertEqual(rows()[0]['status'],'stale')

    def test_corrupted_plan_is_separate_from_missing_and_planned(self):
        name = 'queue-glm-high-cal-a'
        put(self.dispatch, {'jobs':[dict(id=name,track='engineering',task='durable-queue',model=self.model,level='high',cells=3)],
                            'suite_hashes':{'durable-queue':'suite-digest'}})
        path = self.runs/name/'manifest.json'
        path.parent.mkdir()
        path.write_text('{')
        result = report.build(self.runs,self.trace)
        self.assertEqual(result['high']['summary']['by_status'],{'missing':93,'stale':3})


if __name__ == '__main__':
    unittest.main()
