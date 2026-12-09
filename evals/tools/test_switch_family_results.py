import unittest

from eval_manifest import generate_plan
from switch_family_results import MODELS, ORDER, PRODUCTS, SUITE, index_outcomes, summarize_cell


class WorkFamilyTests(unittest.TestCase):
    def test_keeps_independent_task_reliability_and_failed_return_stage(self):
        lookup = {}
        tasks = ['first', 'second', 'third']
        for i, task in enumerate(tasks):
            for repeat in range(1, 4):
                for condition in ORDER:
                    passed = (i < 2) if condition == 'serial' else (repeat < 3)
                    before = not passed and task == 'first' and condition == 'switch'
                    failure = None if passed else ('b-done' if before else 'a-done')
                    row = {'status': 'passed' if passed else 'failed', 'first_failure': failure,
                           'recovery': {'return_to_a': 'withheld' if before else 'verified'}}
                    lookup[task, MODELS[0], PRODUCTS[0], condition, repeat] = row

        cell = summarize_cell(lookup, tasks, MODELS[0], PRODUCTS[0])
        self.assertEqual((cell['serial'], cell['switch'], cell['serial_minus_switch']), (6, 6, 0))
        self.assertEqual((cell['serial_all_three'], cell['switch_all_three']), (2, 0))
        self.assertEqual(cell['failed_before_return'], 1)
        self.assertEqual([t['switch'] for t in cell['tasks']], [2, 2, 2])

        lookup['first', MODELS[0], PRODUCTS[0], 'switch', 3]['recovery']['return_to_a'] = 'verified'
        with self.assertRaisesRegex(ValueError, 'handoff'):
            summarize_cell(lookup, tasks, MODELS[0], PRODUCTS[0])

    def test_requires_exact_original_arm_and_decided_observation(self):
        tasks = [f'case-{i}' for i in range(12)]
        spec = {'run_id': 'test-families', 'products': list(PRODUCTS),
                'suites': [dict(suite=f'{SUITE}/{m}', tasks=tasks, conditions=list(ORDER), repeats=3)
                           for m in MODELS]}
        ledger = generate_plan(spec)
        rows = [{**t, 'model': t['suite'].removeprefix(SUITE+'/'), 'status': 'passed'} for t in ledger['trials']]
        self.assertEqual(len(index_outcomes(rows, ledger, tasks)), 432)
        for changed in (rows[1:], [rows[0], *rows[:-1]], [{**rows[0], 'repeat': 2}, *rows[1:]],
                        [{**rows[0], 'status': 'unverified'}, *rows[1:]]):
            with self.subTest(size=len(changed)), self.assertRaises(ValueError):
                index_outcomes(changed, ledger, tasks)
