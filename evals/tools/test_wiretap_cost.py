import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from wiretap_cost import build_report, DEFAULT_TARIFF


MODEL = "workbuddy/deepseek-v4.1-flash"


class CostTests(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.trial = Path(self.temp.name) / "trial"
        self.trial.mkdir()

    def request(self, turn, raw, path="/v1/responses", **changes):
        prefix = self.trial / f"turn-{turn:04}"
        summary = dict(model=MODEL, reported_usage=raw, usage_status="complete")
        meta = dict(trial_id=self.trial.name, turn=turn, path=path, status_code=200,
                    response_summary=summary, error=None)
        meta.update(changes)
        prefix.with_suffix(".meta.json").write_text(json.dumps(meta))
        prefix.with_suffix(".req.json").write_text(json.dumps({"model": MODEL}))

    def report(self):
        return build_report([self.trial], DEFAULT_TARIFF)["trials"][0]

    def test_mixed_protocols_and_output_includes_thinking(self):
        self.request(1, dict(input_tokens=100, cache_read_input_tokens=10, cache_creation_input_tokens=0,
                             output_tokens=50), path="/v1/messages?beta=true")
        self.request(2, dict(input_tokens=110, output_tokens=50, total_tokens=160,
                             input_tokens_details=dict(cached_tokens=10, cache_write_tokens=0),
                             output_tokens_details=dict(reasoning_tokens=40)))
        report = self.report()
        self.assertEqual(report["complete_tariff_estimate_usd"], "0.0006004")
        self.assertEqual(report["fully_priced_requests"], 2)
        self.assertIsNone(report["actual_billed_usd"])

    def test_unpriced_cache_writes_and_ambiguous_input(self):
        self.request(1, dict(input_tokens=100, output_tokens=3,
                             input_tokens_details=dict(cached_tokens=50, cache_write_tokens=20)))
        self.request(2, dict(input_tokens=100, output_tokens=3,
                             input_tokens_details=dict(cache_write_tokens=0)))
        self.request(3, dict(input_tokens=100, output_tokens=3))
        first, second, third = self.report()["requests"]
        self.assertEqual(first["observed_tariff_lower_bound_usd"], "0.000043")
        self.assertIn("unpriced_cacheWrite", first["issues"])
        self.assertEqual(second["observed_tariff_lower_bound_usd"], "0.000014")
        self.assertIsNone(second["complete_tariff_estimate_usd"])
        self.assertEqual(third["observed_tariff_lower_bound_usd"], "0.000012")

    def test_interrupted_failure_orphan_and_legacy_never_complete(self):
        raw = dict(input_tokens=10, output_tokens=20, cache_creation_input_tokens=0, cache_read_input_tokens=7)
        self.request(1, raw, path="/v1/messages", error="BrokenPipeError")
        self.request(2, {}, path="/v1/messages", status_code=429)
        (self.trial / "turn-0003.req.json").write_text(json.dumps({"model": MODEL}))
        self.request(4, {}, response_summary={"model": MODEL, "usage": {"input_tokens": 111}})
        report = self.report()
        self.assertEqual(report["request_count"], 4)
        self.assertEqual(report["issue_counts"]["no_provider_usage"], 3)
        self.assertEqual(report["failed_or_interrupted_requests"], 3)
        self.assertEqual(report["observed_tariff_lower_bound_usd"], "0.00009014")
        self.assertIsNone(report["complete_tariff_estimate_usd"])

    def test_identity_and_empty(self):
        self.assertIsNone(self.report()["complete_tariff_estimate_usd"])
        self.request(1, {}, trial_id="other-trial")
        with self.assertRaisesRegex(ValueError, "belongs to trial"):
            self.report()

    def test_upstream_final_usage_survives_client_disconnect(self):
        raw = dict(input_tokens=110, output_tokens=50, total_tokens=160,
                   input_tokens_details=dict(cached_tokens=10, cache_write_tokens=0))
        self.request(1, raw, error="BrokenPipeError: [Errno 32] Broken pipe",
                     response_summary=dict(model=MODEL, reported_usage=raw, usage_status="complete",
                                           stop_reason="completed"))
        report = self.report()
        self.assertIsNone(report["complete_tariff_estimate_usd"])
        self.assertEqual(report["complete_provider_usage_tariff_usd"], "0.0003002")
        self.assertEqual(report["failed_or_interrupted_requests"], 1)

    def test_unconfirmed_model_price_excluded(self):
        self.request(1, {}, response_summary=dict(model="workbuddy/glm-5.3-flash", usage_status="complete",
                     reported_usage=dict(input_tokens=10, output_tokens=20, input_tokens_details=dict(
                         cached_tokens=1, cache_write_tokens=0))))
        report = self.report()
        self.assertEqual(report["observed_tariff_lower_bound_usd"], "0")
        self.assertIsNone(report["complete_provider_usage_tariff_usd"])

    def test_no_double_count_inconsistent_counters(self):
        self.request(1, dict(input_tokens=50, output_tokens=10,
                             input_tokens_details=dict(cached_tokens=60, cache_write_tokens=0)))
        self.request(2, dict(input_tokens=50, output_tokens=10, total_tokens=3,
                             input_tokens_details=dict(cached_tokens=1, cache_write_tokens=0)))
        report = self.report()
        self.assertEqual(report["observed_tariff_lower_bound_usd"], "0.00004")
        self.assertIsNone(report["complete_tariff_estimate_usd"])


if __name__ == "__main__":
    unittest.main()
