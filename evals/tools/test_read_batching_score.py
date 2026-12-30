import copy
import unittest

from read_batching_score import score


def records():
    base = {
        "scenario": "known",
        "repeat": 0,
        "cache": "cold",
        "model": "m",
        "config": "c",
        "cli_revision": "r",
        "fixture_sha256": "h",
        "success": True,
        "evidence": "trial-1",
        "model_requests": 3,
        "read_replies": {"incident.txt": 1, "settings.txt": 1, "test.txt": 1},
        "answer_reply": 2,
        "tool_calls": 3,
        "invalid_reads": 0,
        "failed_retries": 0,
        "elapsed_ms": 20,
        "usage": {"input": 10, "cache_write": None, "cache_hit": 2, "output": 3},
        "billed_usd": "0.1",
    }
    other = {**base, "arm": "addition", "evidence": "trial-2", "success": False, "billed_usd": "0.2"}
    return {"version": 1, "trials": [{**base, "arm": "baseline"}, other]}


class ScoreTests(unittest.TestCase):
    def test_failure_and_unknown_are_not_discarded(self):
        report = score(records())["cache_groups"]["cold"]
        self.assertEqual(report["addition"]["billed_usd"], "0.2")
        self.assertIsNone(report["addition"]["billed_usd_per_success"])
        self.assertIsNone(report["baseline"]["usage"]["cache_write"])
        data = records()
        data["trials"][0]["billed_usd"] = None
        self.assertIsNone(score(data)["cache_groups"]["cold"]["baseline"]["billed_usd"])

    def test_numeric_and_boolean_money_rejected(self):
        for amount in (0.1, True, "NaN", "1e1000000", "-1", "1_2", "Infinity"):
            data = records()
            data["trials"][0]["billed_usd"] = amount
            with self.assertRaises(ValueError):
                score(data)

    def test_delivery_needs_distinct_valid_reads_before_answer(self):
        for changes in (
            {"model_requests": 1},
            {"invalid_reads": 1},
            {"invalid_reads": 3, "model_requests": 1},
            {"read_replies": {}},
            {"answer_reply": 1},
        ):
            data = records()
            data["trials"][0].update(changes)
            with self.assertRaises(ValueError):
                score(data)
        data = records()
        data["trials"][0]["read_replies"]["test.txt"] = 2
        with self.assertRaises(ValueError):
            score(data)

    def test_search_needs_an_earlier_result_and_four_valid_calls(self):
        data = records()
        for row in data["trials"]:
            row.update(
                scenario="search",
                tool_calls=4,
                answer_reply=3,
                discovery_reply=1,
                read_replies={"archive/a.txt": 2, "settings.txt": 1, "test.txt": 1},
            )
        self.assertEqual(score(data)["pairs"], 1)
        for changes in ({"discovery_reply": 2}, {"tool_calls": 3}, {"invalid_reads": 1}, {"model_requests": 2}):
            broken = copy.deepcopy(data)
            broken["trials"][0].update(changes)
            with self.assertRaises(ValueError):
                score(broken)

    def test_injection_requires_timing_evidence(self):
        for scenario in ("denied", "changed"):
            data = records()
            for row in data["trials"]:
                row["scenario"] = scenario
            with self.assertRaises(ValueError):
                score(data)
            for row in data["trials"]:
                row["injection_evidence"] = row["evidence"] + "/timeline"
            self.assertEqual(score(data)["pairs"], 1)

    def test_failed_cost_per_success_and_cache_boundaries(self):
        data = records()
        for repeat, cache in enumerate(("warm", "cold"), 1):
            for row in data["trials"][:2]:
                data["trials"].append(
                    {
                        **row,
                        "repeat": repeat,
                        "cache": cache,
                        "success": False,
                        "evidence": row["evidence"] + str(repeat),
                    }
                )
        groups = score(data)["cache_groups"]
        self.assertEqual(groups["cold"]["baseline"]["billed_usd_per_success"], "0.2")
        self.assertEqual(groups["cold"]["baseline"]["success_rate"], 0.5)
        self.assertIsNone(groups["warm"]["baseline"]["billed_usd_per_success"])
        data["trials"][-2]["billed_usd"] = None
        self.assertIsNone(score(data)["cache_groups"]["cold"]["baseline"]["billed_usd_per_success"])

    def test_incomplete_duplicate_and_mismatched_pairs_rejected(self):
        data = records()
        for rows in (data["trials"][:1], data["trials"] + data["trials"][:1]):
            with self.assertRaises(ValueError):
                score({"version": 1, "trials": rows})
        broken = copy.deepcopy(data)
        broken["trials"][1]["config"] = "different"
        with self.assertRaises(ValueError):
            score(broken)


if __name__ == "__main__":
    unittest.main()
