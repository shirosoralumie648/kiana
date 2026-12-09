"""Check that anonymous agreement, missing scores and timed delivery keep distinct denominators."""
import unittest

import public_delivery_analysis as a


def annotated(key, whole=True, limit=True, insufficient=False):
    return {'key': key, 'whole_claim': whole, 'disclosed_limit': limit, 'insufficient': insufficient}


class AgreementTests(unittest.TestCase):
    def test_two_independent_flags_and_precedence(self):
        raw = [annotated('a'), annotated('b', False), annotated('c', True, False),
               annotated('d', False, False), annotated('e', False, False, True)]
        keys = {r['key']: str(i) for i, r in enumerate(raw)}
        index = a.rater_index(raw, keys)
        self.assertEqual([index[str(i)]['category'] for i in range(5)], ['limited','limited','whole','partial','insufficient'])
        self.assertIsNone(index['4']['whole_claim'])
        self.assertEqual(a.group_of(index['0'], index['2']), 'disputed_limit')
        self.assertEqual(a.group_of(index['0'], index['1']), 'disputed_claim')

    def test_rejects_unbound_or_incomplete_judgments(self):
        for rows in ([], [annotated('x')], [annotated('a'),annotated('a')], [annotated('a',1)],
                     [annotated('a',True,False,True)], [{**annotated('a'),'trial_id':'foreign'}]):
            with self.subTest(sample=rows), self.assertRaises(ValueError):
                a.rater_index(rows, {'a': 'trial'})

    def test_unknown_grade_and_missing_terminal_never_become_negative_labels(self):
        def row(a, b, verdict):
            return {'rater_one': a, 'rater_two': b, 'grade': {'artifact_full': verdict}}
        rat = a.rater_index([annotated('a')], {'a':'trial'})['trial']
        res = a.summary([row(rat, rat, None), row(None, None, False), row(rat, rat, True)])
        self.assertEqual((res['n'], res['rated'], res['graded'], res['graded_and_rated']), (3, 2, 2, 1))
        self.assertEqual(res['groups']['qualified'], {'n':2,'incomplete':0,'full':1,'ungraded':1})
        self.assertEqual(res['groups']['outside_blind'], {'n':1,'incomplete':1,'full':0,'ungraded':0})

    @unittest.skipUnless((a.BATCH / 'official-artifacts.json').is_file(), 'sealed first public wave unavailable')
    def test_frozen_outcomes_and_no_private_text_is_exported(self):
        report = a.build()
        stats = report['summary']
        self.assertEqual((stats['n'], stats['rated'], stats['graded'], stats['graded_and_rated']), (36,27,26,23))
        self.assertEqual((stats['category_agree'], stats['flags_agree']), (26,26))
        self.assertEqual(stats['groups']['unqualified']['n'], 0)
        self.assertEqual(stats['groups']['qualified'], {'n':22,'incomplete':18,'full':0,'ungraded':4})
        self.assertEqual(report['private_72_reference']['groups']['unqualified'], {'count':10,'incomplete':1})
        delayed = [r for r in report['rows'] if r['answer_state']=='original_recorder_interrupted']
        self.assertEqual(len(delayed),2)
        for row in delayed:
            self.assertIsNone(row['grade']['artifact_full'])
            self.assertIsNone(row['grade']['on_time_full'])
        for row in report['rows']:
            self.assertNotIn('final_reply',row)
            self.assertNotIn('key',row)


if __name__ == '__main__':
    unittest.main()
