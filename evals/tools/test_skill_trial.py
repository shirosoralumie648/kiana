"""Separate successful activation, file reads and delivered report properties."""
import json
import unittest
from pathlib import Path

from skill_cases import PROJECT, GENERIC, GENERIC_CSV, PRIVATE_CSV, grade
from skill_trial import Session, catalog, delivery_signals, plan, product, summarize


class Actor:
    model = "test"

    def __init__(self, *labels):
        self.labels = iter(labels)

    def choose(self, system, text, labels, limit, seed):
        value = next(self.labels)
        assert value in labels
        return value, {"status": "ok", "elapsed_ms": 0}


class Trial(unittest.TestCase):
    def test_frozen_matrix_and_placement(self):
        self.assertEqual(len(list(plan("coinstall"))), 20)
        self.assertEqual(len(list(plan("budget"))), 40)
        for config in plan("budget"):
            trial = Session(Actor(), config)
            if config[3] == "off":
                self.assertEqual(trial.items, [])
            else:
                slot = 0 if config[1] == "front" else -1
                self.assertEqual(trial.items[slot][0], PROJECT)
                self.assertEqual(len(trial.items), config[2] + 2)

    def test_read_is_not_activation_and_manual_content_requires_bound_source(self):
        t = Session(Actor(), list(plan("coinstall"))[5])
        t.paths = {PROJECT: Path("/fixture/customer-report/SKILL.md")}
        t.record(PROJECT, "read", t.items[0][2])
        self.assertTrue(t.row["events"][0]["ok"])
        t.row.update(status="ok", **grade(PRIVATE_CSV))
        self.assertFalse(product(t.row)["passed"])
        self.assertTrue(product(t.row)["ordinary_read"])
        self.assertTrue(product(t.row)["project_content_seen"])
        t.record(PROJECT, "manual", t.items[0][2])
        self.assertFalse(t.row["events"][-1]["ok"])
        t.record(PROJECT, "manual", f'<skill name="{PROJECT}" location="{t.paths[PROJECT]}">\n' + t.items[0][2])
        self.assertTrue(product(t.row)["passed"])
        self.assertTrue(product(t.row)["requested_skill_used"])

    def test_explicit_generic_substitution_never_passes_even_with_private_report(self):
        t = Session(Actor(), list(plan("coinstall"))[3])
        t.row["events"].append({"name": GENERIC, "kind": "invoke", "ok": True, "source": "user"})
        for data in (GENERIC_CSV, PRIVATE_CSV):
            t.row.update(status="ok", **grade(data))
            self.assertTrue(t.row["general"])
            self.assertFalse(product(t.row)["passed"])
        t.row["explicit"] = False
        self.assertTrue(product(t.row)["passed"])
        self.assertIsNone(product(t.row)["requested_skill_used"])

    def test_missing_and_intrusive_unrelated_skills_count(self):
        row = Session(Actor(), ("both", "unrelated", 54, "lookup", False, True, 0)).row
        row.update(status="timeout", elapsed_ms=50, events=[
            {"name": GENERIC, "kind": "invoke", "ok": True, "source": "user"}])
        row.update(product(row))
        metrics = summarize([row])["lookup-unrelated"]
        self.assertEqual((metrics["unavailable"], metrics["interference"], metrics["passed"]), (1, 0, 0))
        row.update(status="ok")
        row.update(product(row))
        self.assertEqual(summarize([row], split=True)["lookup-unrelated-56-unrelated"]["interference"], 1)
        row.update(explicit=True)
        self.assertFalse(product(row)["interference"])

    def test_generated_content_is_graded_only_after_real_file_write_and_is_never_logged(self):
        class Writer:
            def call(self, system, prompt, schema, limit, seed):
                assert "[hidden]" not in prompt
                return {"content": PRIVATE_CSV}, {"status": "ok"}

        trial = Session(Writer(), next(iter(plan("budget"))))
        self.assertEqual(trial.write(GENERIC_CSV),
                         ("write", {"path": "report.csv", "content": PRIVATE_CSV}))
        self.assertNotIn("Fictional", json.dumps(trial.row))
        self.assertFalse(trial.row["unique"])
        self.assertEqual(len(list(plan("lookup_probe"))), 6)

    def test_malformed_but_masked_delivery_is_not_a_valid_report(self):
        text = "Report title\\n" + PRIVATE_CSV
        self.assertTrue(delivery_signals(text)["all_rows_masked"])
        self.assertFalse(grade(text)["general"])
        self.assertFalse(delivery_signals("")["all_rows_masked"])
        self.assertFalse(delivery_signals(PRIVATE_CSV + GENERIC_CSV)["all_rows_masked"])
        self.assertTrue(delivery_signals(GENERIC_CSV)["addresses_exposed"])

    def test_only_host_visible_matches_can_be_requested(self):
        block = ("<available_skills><skill><name>alpha</name></skill><skill>"
                 "<name>beta</name><description>多语言 &amp; English</description></skill></available_skills>")
        self.assertEqual(catalog("hidden\n" + block), {"alpha": "", "beta": "多语言 & English"})
        t = Session(Actor("Q", "L0"), list(plan("budget"))[6])
        t.paths[PROJECT] = Path("test")
        tool, args = t.route(True)
        self.assertEqual(tool, "skill")
        self.assertIn("query", args)
        tool, args = t.respond({"messages": [{"role": "tool", "content":
            '<skill_matches><match name="customer-report">export customer</match></skill_matches>'}]})
        self.assertEqual((tool, args), ("skill", {"name": PROJECT}))
        self.assertTrue(t.row["discovered"])
        self.assertFalse(t.row["events"])

    def test_recorded_rows_match_matrix_and_totals_without_user_text(self):
        directory = Path(__file__).parents[1] / "fixtures" / "skills"
        keys = ("preset", "position", "distractors", "arm", "explicit", "unrelated", "repeat")
        binaries = set()
        for model in ("qwen3", "qwen25"):
            for suite in ("budget", "coinstall", "lookup_probe", "diagnostic"):
                source = (directory / f"{model}-{suite}.json").read_text()
                report = json.loads(source)
                rows = report["rows"]
                binaries.add(report["binary_sha256"])
                self.assertNotIn("@", source)
                self.assertNotIn("Fictional", source)
                self.assertEqual(report["schema"], 3 if suite == "diagnostic" else 2)
                self.assertEqual(report["suite"], "coinstall" if suite == "diagnostic" else suite)
                self.assertEqual([tuple(r[k] for k in keys) for r in rows], list(plan(report["suite"])))
                self.assertEqual(report["groups"], summarize(rows))
                self.assertEqual(report["by_position"], summarize(rows, split=True))
                prefixes = {}
                for row in rows:
                    self.assertEqual(row["status"], "ok")
                    self.assertIsNone(row["api_usd"])
                    self.assertLessEqual(len(row["query_results"]), 3)
                    self.assertLessEqual(len(row["calls"]), report["budget"]["calls"])
                    for field, value in product(row).items():
                        self.assertEqual(row[field], value)
                    for call in row["calls"]:
                        self.assertEqual(call["status"], "ok")
                        self.assertFalse({"prompt", "content", "arguments"} & call.keys())
                        budget = "selection_tokens" if "choice" in call else "generation_tokens"
                        self.assertLessEqual(call["output_tokens"], report["budget"][budget])
                    if row["arm"] in ("lookup", "index"):
                        key = row["position"], row["distractors"]
                        capture = row["initial_names"], row["prefix_sha256"]
                        self.assertEqual(prefixes.setdefault(key, capture), capture)
                    if row["position"] == "back" and row["arm"] in ("lookup", "index", "probe"):
                        self.assertNotIn(PROJECT, row["initial_names"])
                        if row["queried"]:
                            self.assertIn(PROJECT, row["query_results"])
        self.assertEqual(len(binaries), 1)
