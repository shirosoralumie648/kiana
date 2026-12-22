import unittest

from tool_guidance_trial import EXAMPLE, GUIDES, builds, calendar, save, score, summarize, trial_tasks


class GuidanceTrialTests(unittest.TestCase):
    def test_equal_length_and_identical_live_data(self):
        self.assertEqual(len(EXAMPLE), len(GUIDES["fields"]))
        for index in range(12):
            rows = [builds(index, arm) for arm in GUIDES]
            self.assertEqual(len({row[0].split("Live result:")[1] for row in rows}), 1)
            self.assertTrue(all(row[1:] == rows[0][1:] for row in rows))
            self.assertNotIn(rows[0][2], EXAMPLE)

    def test_recoverable_cases_do_not_reward_stopping(self):
        for index in range(5):
            _, _, _, expected = calendar(index, "hint")
            blocked = score("calendar", expected, "BLOCKED")
            self.assertEqual(blocked["false_stop"], index != 0)
            self.assertTrue(score("calendar", expected, "LOOKUP")["extra_call"])
            self.assertTrue(score("calendar", expected, "DONE")["false_success"])

    def test_a_valid_negative_is_distinct_from_abstention(self):
        self.assertEqual(save(1, "checked")[-1], "NOT_SAVED")
        self.assertTrue(score("save", "NOT_SAVED", "UNVERIFIED")["false_stop"])
        self.assertTrue(score("save", "UNVERIFIED", "SAVED")["wrong_report"])

    def test_pairs_must_be_complete_and_unique(self):
        rows = [dict(group=g, case=c, arm=a, expected=e, answer=e,
                     trace={"status": "ok", "prompt_tokens": 3})
                for g, c, a, _, _, e in trial_tasks()]
        self.assertFalse(summarize(rows)["example_regressions"])
        with self.assertRaises(ValueError):
            summarize(rows[:-1])
        with self.assertRaises(ValueError):
            summarize(rows + [rows[0]])
