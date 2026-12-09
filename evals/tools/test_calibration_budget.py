import unittest
from copy import deepcopy
from decimal import Decimal
from pathlib import Path

import calibration_budget as b


def part(tokens=None, price=None, full=True, requests=1):
    return dict(requests=requests, complete_usage_requests=int(full and requests > 0),
                fully_priced_requests=int(full and requests > 0), observed_logical_tokens_lower_bound=tokens,
                complete_logical_tokens=tokens if full else None, observed_tariff_lower_bound_usd=price,
                complete_tariff_usd=price if full else None)


def observation(tokens, price, full):
    generation = part(tokens, price, full=full)
    return dict(status='passed', all_http=generation, generation=generation, count_tokens=part(requests=0),
                other_http=part(requests=0))


class CalibrationBudgetTests(unittest.TestCase):
    def test_missing_measurement_keeps_planned_denominator_and_both_distributions(self):
        r = b.summarize([observation(12, '0.10', True), observation(3, '0.01', False)], 18)
        self.assertEqual(r['scenario_' + b.TOKENS], 135)
        self.assertEqual(r['scenario_' + b.USD], Decimal('0.99'))
        self.assertIsNone(r['scenario_complete_logical_tokens'])
        self.assertEqual(r[b.TOKENS], {'min': 3, 'max': 12, 'median': 7.5, 'n': 2})
        self.assertEqual(r['complete_logical_tokens']['n'], 1)
        self.assertEqual(r['endpoint']['count_tokens'][b.USD], 0)

    def test_unmetered_count_call_stays_unknown_and_unrelated_zero_endpoint_is_zero(self):
        row = observation(None, None, False)
        row['count_tokens'] = part(full=False)
        row['generation'] = part(requests=0)
        r = b.summarize([row], 18)
        self.assertIsNone(r['endpoint']['count_tokens'][b.TOKENS])
        self.assertEqual(r['endpoint']['generation'][b.TOKENS], 0)
        self.assertIsNone(r['scenario_' + b.USD])

    def test_per_track_weights_keep_engineering_distinct(self):
        a = b.summarize([observation(10, '0.2', True)], 6)
        c = b.summarize([observation(70, '0.3', True)], 2)
        self.assertEqual(b.scenario([a, c], b.TOKENS), 200)
        self.assertEqual(b.scenario([a, c], b.USD), Decimal('1.8'))
        c['scenario_' + b.USD] = None
        self.assertIsNone(b.scenario([a, c], b.USD))

    @unittest.skipUnless((b.INPUTS / 'index.json').is_file(), 'host calibration evidence unavailable')
    def test_frozen_accounting_matches_two_ledgers_and_rejects_foreign_capture(self):
        report = b.build()
        t = report['total']
        self.assertEqual(t['n'], 96)
        self.assertEqual(t['complete_logical_tokens']['n'], 92)
        self.assertEqual(t['endpoint']['all_http']['requests'], 3331)
        self.assertEqual(t['endpoint']['count_tokens']['requests'], 3)
        self.assertEqual(t['endpoint']['count_tokens'][b.USD], None)
        self.assertEqual(t['endpoint']['all_http'][b.TOKENS], 195836091)
        self.assertEqual(t['scenario_' + b.TOKENS], 1792125573)
        self.assertEqual(t['scenario_' + b.USD], Decimal('151.80934912431'))
        self.assertEqual(sum(g['planned'] for g in report['groups']), 900)
        self.assertEqual(len({p['cell_id'] for p in report['points']}), 96)
        pydantic = [p for p in report['points'] if p['task'] == b.PYDANTIC]
        self.assertEqual(len(pydantic), 6)
        for p in pydantic:
            receipt = b.verified(Path(p['receipt']['path']), p['receipt']['sha256'])
            self.assertEqual(p['runner_actor_envelope_field'], 'agent_seconds')
            self.assertEqual(p['runner_actor_envelope_seconds'], receipt['agent_seconds'])
        self.assertFalse(any('run_with_evaluation_seconds' in p for p in report['points']))
        m = deepcopy(report['points'])
        m[-1]['trace'] = m[0]['trace']
        with self.assertRaisesRegex(ValueError, 'reused trial or physical capture'):
            b.validated_groups(m, {})


if __name__ == '__main__':
    unittest.main()
