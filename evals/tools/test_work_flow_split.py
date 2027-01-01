"""Pure receipt data tests. No model or ticket command is executed."""

import hashlib
import json
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

TOOL = Path(__file__).resolve().parents[1] / "suites/work-flow"
sys.path.insert(0, str(TOOL))
try:
    import split
finally:
    sys.path.pop(0)


def ticket(key, objective, after=()):
    return {"id": key, "objective": objective, "after": list(after), "changes": [],
            "acceptanceCriteria": ["file:report exists"]}


class SplitTests(unittest.TestCase):
    def setUp(self):
        self.notes = {"requirements": {"a": [0, 2], "b": [3, 5], "c": [6, 8]},
                      "standard_tickets": 3, "before": [["a", "b"]], "mapping": {}}
        self.tickets = [ticket("X", "起草"), ticket("Y", "校对", ["X"]), ticket("Z", "配图")]
        self.receipt = {"tickets": self.tickets, "goal": "起草、校对、配图",
                        "attempts": [], "acceptance": [], "events": []}

    def score(self):
        return split.score(self.receipt, self.notes)

    def test_reference_and_other_partition(self):
        self.receipt["attempts"] = [{"ticketId": t["id"], "attempt": 1} for t in self.tickets]
        self.receipt["acceptance"] = [
            dict(a, criterion="file:report exists", family="file_exists", checked=True,
                 evidence=[], verdict="failed") for a in self.receipt["attempts"]]
        expected = {"omitted": 0, "extra": 0, "wrong_order": 0, "ticket_ratio": 1,
                    "missing_acceptance": 0}
        self.assertEqual(self.score()["counts"], expected)
        self.tickets[0]["objective"] = "拟好图文"
        self.tickets[2]["objective"] = "单独处理图注"
        self.notes["mapping"] = {"X": ["a", "c"], "Z": ["c"]}
        self.assertEqual(self.score()["counts"], expected)

    def test_removed_reversed_and_fragmented(self):
        baseline = self.score()["counts"]
        image = self.tickets.pop()
        self.assertEqual(self.score()["counts"], dict(baseline, omitted=1, ticket_ratio=2/3))
        self.tickets.append(image)
        self.tickets[0]["after"], self.tickets[1]["after"] = ["Y"], []
        self.assertEqual(self.score()["counts"], dict(baseline, wrong_order=1))
        self.tickets[0]["after"], self.tickets[1]["after"] = [], ["X"]
        self.tickets.extend(ticket(str(i), "配图") for i in range(4))
        self.assertEqual(self.score()["counts"], dict(baseline, ticket_ratio=7/3))

    def test_transitive_and_every_fragment(self):
        self.tickets[2]["after"] = ["X"]
        self.tickets[1]["after"] = ["Z"]
        self.assertEqual(self.score()["counts"]["wrong_order"], 0)
        self.tickets.append(ticket("extra", "起草"))
        self.assertEqual(self.score()["order_errors"], [["a", "b"]])
        self.tickets[1]["after"].append("extra")
        self.assertEqual(self.score()["order_errors"], [])

    def test_unresolved_not_extra_or_missing(self):
        self.tickets[-1]["objective"] = "整理"
        output = self.score()
        self.assertEqual(output["unmapped"], ["Z"])
        self.assertIsNone(output["counts"]["omitted"])
        self.assertIsNone(output["counts"]["extra"])
        self.notes["mapping"] = {"Z": []}
        self.assertEqual(self.score()["extra_tickets"], ["Z"])
        self.assertEqual(self.score()["counts"]["omitted"], 1)
        self.notes["mapping"] = {"X": ["a", "b"], "Y": ["c"], "Z": []}
        self.assertIsNone(self.score()["counts"]["wrong_order"])

    def test_ambiguous_quote(self):
        self.notes["requirements"]["c"] = [0, 2]
        self.assertEqual(self.score()["unmapped"], ["X", "Z"])

    def test_bad_references(self):
        for after in [["Y"], ["missing"], ["Z", "Z"]]:
            self.tickets[0]["after"] = after
            with self.assertRaises(ValueError):
                self.score()
        self.tickets[0]["after"] = []
        for changes in [{"mapping": {"X": ["d"]}}, {"mapping": {"missing": []}},
                        {"before": [["b", "a"], ["a", "b"]]}, {"requirements": {"a": [0, 20]}},
                        {"standard_tickets": True}]:
            with self.assertRaises(ValueError):
                split.score(self.receipt, dict(self.notes, **changes))

    def test_empty_and_unverified_criteria(self):
        self.tickets[0]["acceptanceCriteria"] = [" "]
        output = self.score()
        self.assertEqual(output["no_criteria"], ["X"])
        self.assertEqual(output["checkability_unknown"], ["Y", "Z"])
        self.assertIsNone(output["counts"]["missing_acceptance"])
        for t in self.tickets:
            t["acceptanceCriteria"] = []
        self.assertEqual(self.score()["counts"]["missing_acceptance"], 3)

    def test_only_confirmed_unrelated_reattempt(self):
        self.notes["revision"] = {"at_ms": 5, "kind": "amend", "affected": ["c"]}
        self.receipt["events"] = [{"atMs": 5, "kind": "amend", "affectedTickets": ["Z"]}]
        self.receipt["attempts"] = [
            {"ticketId": key, "attempt": n, "startedAtMs": start, "finishedAtMs": start+1}
            for key in "XYZ" for n, start in [(1, 1), (2, 6)]]
        self.receipt["attempts"][2]["finishedAtMs"] = 5
        self.tickets[1]["changes"] = [{"atMs": 7}]
        result = self.score()["revision"]
        self.assertEqual(result["unrelated_retried"], ["X"])
        self.assertEqual(result["unrelated_changed"], ["Y"])
        self.receipt["events"] *= 2
        with self.assertRaises(ValueError):
            self.score()

    def test_registered_wiki_data_and_stale_annotations(self):
        raw = (TOOL.parents[2] / "docs/wiki/reference/work-run.example.json").read_bytes()
        payload = json.loads(raw)["payload"]
        digest = hashlib.sha256(raw).hexdigest()
        goal = payload["goal"].encode()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            args = SimpleNamespace(manifest=root/"manifest", notes=root/"notes", task="demo")
            task = root/"demo"
            task.mkdir()
            (task/"goal").write_bytes(goal)
            for name in ["events", "user"]:
                (task/name).touch()
            (task/"starter").mkdir()
            (root/"receipt").write_bytes(raw)
            paths = {k: k for k in ["goal", "events", "user", "starter"]}
            args.manifest.write_text(json.dumps({"version": 1, "tasks": [
                dict(paths, id="demo", private_sha256="0"*64)]}))
            row = dict(task="demo", strategy="work", repeat=1, evidence="receipt", sha256=digest,
                       cost=0, seconds=1, questions=0, success=False, stages={"fixture": 1})
            (root/"runs").write_text(json.dumps({"version": 1, "runs": [row]}))
            batch = split.report.report(args.manifest, root/"runs", root)
            notes = dict(version=1, task="demo", evidence_sha256=digest,
                         goal_sha256=hashlib.sha256(goal).hexdigest(), requirements={"r": [0, 6]},
                         standard_tickets=2, before=[], mapping={"T-1": ["r"], "T-2": ["r"]})
            args.notes.write_text(json.dumps(notes))
            metadata = {"evidence": {"sha256": digest}}
            result = split.compare(args, batch, metadata, payload)
            self.assertEqual(result["counts"]["missing_acceptance"], 0)
            for field in ["evidence_sha256", "goal_sha256", "task"]:
                args.notes.write_text(json.dumps(dict(notes, **{field: "wrong"})))
                with self.assertRaises(ValueError):
                    split.compare(args, batch, metadata, payload)


if __name__ == "__main__":
    unittest.main()
