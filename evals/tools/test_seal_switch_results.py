import unittest

from seal_switch_results import checks_for_b, condition_pairs, recovery


def grade(*items):
    return {'checks':[{'id':label,'passed':passed} for label,passed in items]}


class SealSwitchTest(unittest.TestCase):
    def test_detects_lost_b_with_reordered_checks_and_ignores_a_and_shared_version(self):
        before = grade(('original-evidence',True),('alpha-beta-1-0',True),('version-2-0',True))
        after = grade(('another-0-0',False),('original-evidence',True),('alpha-beta-2-0',False),('version-3-0',False))
        raw = {'turns':[{'event':'b-done','checkpoint':before},{'event':'final','elapsed_seconds':12.5}],
               'final':after}
        stage = {'condition':'switch','return_to_a':'verified','stages':{'a-done':{'passed':True}}}
        result = recovery(raw,stage)
        self.assertEqual(result['accepted_a_turn_seconds'],12.5)
        self.assertEqual(result['lost_b_checks'],[['alpha-beta',0]])
        self.assertFalse(result['b_retained_at_final'])
        self.assertIsNone(recovery({'turns':[]},{**stage,'return_to_a':'withheld'})['b_retained_at_final'])
        with self.assertRaises(ValueError):
            recovery({**raw,'final':grade(('version-3-0',True))},stage)
        self.assertFalse(checks_for_b(grade(('version-3-0',True))))

    def test_partial_pairs_report_transitions_but_do_not_enter_task_effect(self):
        rows = [dict(task=str(t),repeat=n,condition=c,product='kiana',model='m',status='passed')
                for t in range(12) for n in (1,2,3) for c in ('serial','switch')]
        rows[1]['status'] = 'unverified'
        rows[3]['status'] = 'failed'
        rows[6]['status'] = 'failed'
        result = condition_pairs(rows,'m','kiana')
        self.assertEqual((result['tasks_in_effect'],result['serial_only'],result['switch_only']),(11,1,1))
        self.assertAlmostEqual(result['loss'],-1/33)
