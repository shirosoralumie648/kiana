"""Check the prospective submission order against every frozen SWE-Pro selection row."""
import hashlib
import itertools
import json
from collections import Counter, defaultdict
from pathlib import Path
import unittest

from run_suite import MODELS, PRODUCTS
import run_matrix


class DispatchScheduleTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        raw = Path(__file__).with_name('selection.json').read_bytes()
        cls.selection = json.loads(raw)
        cls.selection_sha256 = hashlib.sha256(raw).hexdigest()

    def native_plan(self, task):
        return run_matrix.generate_plan({
            'run_id': 'offline-' + task['id'], 'products': PRODUCTS,
            'suites': [{'suite': 'swe-pro-v2-' + task['split'], 'tasks': [task['id']],
                        'conditions': MODELS, 'repeats': 1}],
        })

    def test_formal_submission_order_is_balanced_in_each_repository_and_overall(self):
        tasks = [task for task in self.selection['tasks'] if task['split'] == 'formal']
        self.assertEqual(len(tasks), 60)
        per_project = defaultdict(list)
        all_slots = [Counter() for _ in range(6)]
        model_order_pairs = Counter()
        for index, task in enumerate(tasks):
            plan = self.native_plan(task)
            canonical = [row['trial_id'] for row in plan['trials']]
            schedule = run_matrix.dispatch_schedule(self.selection, task, plan, self.selection_sha256, None)
            self.assertEqual(schedule['formal_index'], index)
            self.assertEqual(schedule['index_within_project'], len(per_project[task['project']]))
            self.assertEqual(schedule['selection_sha256'], self.selection_sha256)
            self.assertCountEqual(schedule['trial_ids'], canonical)
            self.assertEqual(len(set(canonical)), 6)
            ordered = run_matrix.submission_rows(plan, schedule)
            self.assertEqual([row['trial_id'] for row in ordered], schedule['trial_ids'])
            self.assertEqual([row['trial_id'] for row in plan['trials']], canonical)
            pairs = [(row['condition'], row['product']) for row in ordered]
            self.assertEqual(len({m for m, _ in pairs[:3]}), 1)
            self.assertEqual(len({m for m, _ in pairs[3:]}), 1)
            self.assertEqual(set(pairs), set(itertools.product(MODELS, PRODUCTS)))
            for position, candidate in enumerate(pairs):
                all_slots[position][candidate] += 1
            orders = tuple(tuple(p for m, p in pairs if m == model) for model in MODELS)
            model_order_pairs[orders] += 1
            per_project[task['project']].append((pairs, orders))
        self.assertEqual(len(per_project), 6)
        for slot in all_slots:
            self.assertEqual(sorted(slot.values()), [10] * 6)
        self.assertEqual(len(model_order_pairs), 36)
        self.assertEqual(Counter(model_order_pairs.values()), {1: 12, 2: 24})
        for project, rows in per_project.items():
            with self.subTest(project=project):
                self.assertEqual(Counter(pairs[0][0] for pairs, _ in rows), dict.fromkeys(MODELS, 5))
                for position in range(6):
                    counts = Counter(pairs[position] for pairs, _ in rows)
                    self.assertEqual(sorted(counts.values()), [1, 1, 2, 2, 2, 2])
                for model_index in range(2):
                    counts = Counter(orders[model_index] for _, orders in rows)
                    self.assertEqual(sorted(counts.values()), [1, 1, 2, 2, 2, 2])
                    for position in range(3):
                        products = Counter(orders[model_index][position] for _, orders in rows)
                        self.assertEqual(sorted(products.values()), [3, 3, 4])

    def test_existing_protocol_and_calibration_keep_canonical_order(self):
        for task in self.selection['tasks']:
            plan = self.native_plan(task)
            frozen = {'plan': plan}
            restored = run_matrix.dispatch_schedule(self.selection, task, plan, self.selection_sha256, frozen)
            self.assertIsNone(restored)
            self.assertEqual(run_matrix.submission_rows(plan, restored), plan['trials'])
            fresh = run_matrix.dispatch_schedule(self.selection, task, plan, self.selection_sha256, None)
            if task['split'] == 'calibration':
                self.assertIsNone(fresh)
            else:
                frozen['dispatch_schedule'] = json.loads(json.dumps(fresh))
                self.assertEqual(run_matrix.dispatch_schedule(
                    self.selection, task, plan, self.selection_sha256, frozen), fresh)


if __name__ == '__main__':
    unittest.main()
