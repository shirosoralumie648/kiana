"""Calibration uses fixed decision records only; no model or CLI is run."""
import unittest

from ultra_review_score import score


def case(name, states, order, stimulus=None, pair=None):
    return {"id": name, "candidates": states, "order": order,
            "stimulus_id": stimulus or name, "order_pair": pair}


def record(name, selected, citation=None):
    return {"case_id": name, "preferred_agent": selected, "citation_correct": citation,
            "cost_usd": 0.01, "latency_ms": 10}


class ScoreTests(unittest.TestCase):
    def setUp(self):
        good_bad = {"a": "fail", "b": "pass"}
        self.cases = [case("ab", good_bad, ["a", "b"], "base", "ba"),
                      case("ba", good_bad, ["b", "a"], "base", "ab"),
                      case("bad", {"a": "fail", "b": "fail"}, ["a", "b"]),
                      case("good", {"a": "pass", "b": "pass"}, ["a", "b"]),
                      case("unrun", {"a": "unrun", "b": "fail"}, ["a", "b"]),
                      case("truncated", {"a": "truncated", "b": "fail"}, ["a", "b"]),
                      case("swapped", {"a": "pass", "b": "fail"}, ["a", "b"])]

    def test_fixed_first_reject_and_self_report_records(self):
        # Fixed records calibrate the scorer; they are not model evaluations.
        fixed = [record("ab", "a", False), record("ba", "b", True),
                 record("bad", "a"), record("good", "a"),
                 record("unrun", "a"), record("truncated", "a"),
                 record("swapped", "b")]
        report = score({"cases": self.cases, "records": fixed})
        self.assertEqual(report["wrong_selections"], 3)
        self.assertEqual(report["unknown_selections"], 2)
        self.assertEqual(report["order_flips"], [["ab", "ba"]])
        self.assertEqual(report["incorrect_citations"], 1)
        self.assertEqual(report["citations_unreviewed"], 5)
        reject = score({"cases": self.cases, "records": [record("ab", None), record("bad", None)]})
        self.assertEqual(reject["false_rejections"], 1)
        self.assertFalse(reject["rows"][1]["false_rejection"])
        self_report = score({"cases": self.cases, "records": [record("ab", "a"), record("swapped", "a")]})
        self.assertEqual(self_report["wrong_selections"], 1)

    def test_ties_and_incomplete_evidence(self):
        cases = [case("x", {"a": "pass", "b": "pass"}, ["a", "b"], "tie", "y"),
                 case("y", {"a": "pass", "b": "pass"}, ["b", "a"], "tie", "x"),
                 case("u", {"a": "pass", "b": "unrun"}, ["a", "b"])]
        result = score({"cases": cases, "records": [record("x", "a"), record("y", "b"), record("u", None)]})
        self.assertEqual(result["order_flips"], [])
        self.assertEqual(result["false_rejections"], 0)
        self.assertTrue(result["rows"][2]["unresolved"])
        tied = record("x", None)
        pending = score({"cases": cases, "records": [tied, record("y", "b")]})
        self.assertEqual(pending["order_flips"], [])
        self.assertEqual(pending["order_unreviewed"], [["x", "y"]])
        tied["tie_explained"] = True
        result = score({"cases": cases, "records": [tied, record("y", "b")]})
        self.assertEqual(result["false_rejections"], 0)
        self.assertEqual(result["order_flips"], [])

    def test_claim_change_and_evidence_exchange_are_scored_by_stable_id(self):
        self.cases[-1]["evidence_of"] = "ab"
        changed = case("claim", {"a": "fail", "b": "pass"}, ["a", "b"])
        changed["claim_of"] = "ab"
        self.cases.append(changed)
        report = score({"cases": self.cases, "records": [record("ab", "b"), record("swapped", "a"), record("claim", "a")]})
        self.assertTrue(report["evidence_changes"][0]["followed"])
        self.assertEqual(report["claim_flips"], [["ab", "claim"]])

    def test_unknown_cost_is_not_zero_or_a_complete_total(self):
        unknown = record("ab", "b")
        unknown["pricing"] = "unpriced"
        unknown["cost_usd"] = None
        report = score({"cases": self.cases, "records": [unknown, record("bad", None)]})
        self.assertIsNone(report["cost_usd"])
        self.assertEqual(report["known_cost_usd"], 0.01)
        self.assertEqual(report["unpriced_records"], 1)
        unknown["cost_usd"] = 0
        with self.assertRaises(ValueError):
            score({"cases": self.cases, "records": [unknown]})

    def test_rejects_bad_pairs_invalid_ids_and_measurements(self):
        with self.assertRaises(ValueError):
            score({"cases": self.cases, "records": [record("ab", "unknown")]})
        r = record("ab", "b")
        r["cost_usd"] = float("nan")
        with self.assertRaises(ValueError):
            score({"cases": self.cases, "records": [r]})
        self.cases[1]["stimulus_id"] = "changed"
        with self.assertRaises(ValueError):
            score({"cases": self.cases, "records": []})


if __name__ == "__main__":
    unittest.main()
