import unittest

from handoff_stats import summarize


def row(case, arm, passed=True, **overrides):
    value = {
        "case_id": case, "family": case, "split": "dev", "repeat": 0,
        "model": "m1", "arm": arm, "status": "ok", "passed": passed,
        "omitted": 0, "rework": 0, "elapsed_ms": 10, "cost_usd": 0.1,
        "delegated": True,
    }
    value.update(overrides)
    return value


class HandoffStatsTests(unittest.TestCase):
    def test_complete_quadruples_use_same_case_repeat_and_outcome(self):
        rows = [row("x", a, p) for a, p in zip("ABCD", (False, False, True, True))]
        rows += [row("y", a, p, repeat=2) for a, p in zip("ABCD", (True, False, False, True))]
        group = summarize(rows)["groups"][0]["ordinary"]["delegated"]
        pair = group["paired"]
        self.assertEqual(pair["complete_pairs"], 2)
        self.assertEqual(pair["mean_pass_differences"], {"D-B": 1, "D-C": 0.5, "D-B-C+A": 1})
        self.assertEqual(pair["unpaired"], [])
        self.assertEqual(group["arms"]["A"]["pass_rate"], 0.5)

    def test_reasons_for_timeout_missing_not_recorded_and_no_result(self):
        rows = [row("x", "A"), row("x", "B", None, status="timeout"),
                row("x", "C", None, status="missing"), row("y", "A", None),
                row("y", "B"), row("y", "C"), row("y", "D")]
        paired = summarize(rows)["groups"][0]["ordinary"]["delegated"]["paired"]
        self.assertEqual(paired["complete_pairs"], 0)
        self.assertTrue(all(v is None for v in paired["mean_pass_differences"].values()))
        self.assertEqual(paired["unpaired"][0]["reasons"], {"B": "timeout", "C": "missing", "D": "not_recorded"})
        self.assertEqual(paired["unpaired"][1]["reasons"], {"A": "no_result"})

    def test_delegation_is_a_hard_pairing_boundary(self):
        rows = [row("x", "A"), row("x", "B"), row("x", "C"), row("x", "D", delegated=False)]
        groups = summarize(rows)["groups"][0]["ordinary"]
        self.assertEqual(groups["delegated"]["paired"]["complete_pairs"], 0)
        self.assertEqual(groups["delegated"]["paired"]["unpaired"][0]["reasons"]["D"], "different_delegation")
        self.assertEqual(groups["not_delegated"]["paired"]["unpaired"][0]["reasons"]["A"], "different_delegation")

    def test_model_split_repair_and_solo_are_separate(self):
        rows = [row("x", a, p) for a, p in zip("ABCD", (False, False, False, True))]
        rows += [row("x", "repair", True), row("x", "polish", False), row("x", "solo", True, delegated=False)]
        rows += [row("z", a, False, family="test-family", split="test", model="m2") for a in "ABCD"]
        groups = summarize(rows)["groups"]
        self.assertEqual([(g["model"], g["split"]) for g in groups], [("m1", "dev"), ("m2", "test")])
        g = groups[0]
        self.assertEqual(g["contrast"]["delegated"]["paired"]["mean_pass_differences"]["repair-polish"], 1)
        self.assertEqual(g["contrast"]["delegated"]["paired"]["complete_pairs"], 1)
        self.assertEqual(g["solo"]["observed_results"], 1)
        self.assertEqual(g["solo"]["delegation_counts"], {"delegated": 0, "not_delegated": 1})
        self.assertEqual(g["ordinary"]["delegated"]["paired"]["complete_pairs"], 1)

    def test_cost_time_omissions_are_not_imputed(self):
        rows = [row("x", "A", cost_usd=0.0, omitted=None, elapsed_ms=None),
                row("y", "A", None, status="error", cost_usd=None, omitted=2, elapsed_ms=50, rework=1),
                row("z", "A", None, status="missing", cost_usd=None, elapsed_ms=None)]
        stats = summarize(rows)["groups"][0]["ordinary"]["delegated"]["arms"]["A"]
        self.assertEqual(stats["status_counts"], {"ok": 1, "error": 1, "timeout": 0, "missing": 1})
        self.assertEqual((stats["cost_usd_observed"], stats["cost_usd_unknown"]), (0.0, 2))
        self.assertEqual((stats["elapsed_ms_observed"], stats["elapsed_ms_unknown"]), (50, 2))
        self.assertEqual((stats["omitted_total"], stats["omitted_unknown"]), (2, 1))
        self.assertEqual(stats["rework_total"], 1)
        self.assertEqual(stats["observed_results"], 1)

    def test_duplicate_and_family_leakage_are_rejected(self):
        a = row("x", "A")
        with self.assertRaisesRegex(ValueError, "duplicate"):
            summarize([a, {**a, "delegated": False}])
        with self.assertRaisesRegex(ValueError, "family"):
            summarize([a, row("different", "A", split="test", family="x", model="other")])
        with self.assertRaisesRegex(ValueError, "identity"):
            summarize([a, row("x", "B", family="different")])

    def test_invalid_values_and_empty_input(self):
        self.assertEqual(summarize([]), {"groups": []})
        for changes in ({"repeat": True}, {"passed": 1}, {"delegated": 1},
                        {"cost_usd": float("nan")}, {"cost_usd": -1},
                        {"status": "unknown"}, {"omitted": -1}, {"arm": "X"}):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                summarize([{**row("x", "A"), **changes}])
        with self.assertRaises(ValueError):
            summarize([{"case_id": "x"}])


if __name__ == "__main__":
    unittest.main()
