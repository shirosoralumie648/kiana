"""Exact public engineering comparisons use only the matched reported labels and bound patches."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import engineering_overlap as overlap


class MatchedEngineeringTests(unittest.TestCase):
    def test_replay_counts_only_exact_first_attempt_bound_to_review_receipt(self):
        with TemporaryDirectory() as tmp:
            root=Path(tmp)
            tag="test-trial"
            proof={"path":str(root/"result.json"),"sha256":"b"*64}
            row={"trial_id":tag,"grade_disposition":"same_patch_official_scored","evidence":{"grading_review_result":proof}}
            plan={"jobs":[{"trial_id":tag}]}
            reviewed={"disposition":"same_patch_official_scored","scored":{"patch_sha256":"c"*64},
                      "refs":{"grading_review_result":dict(proof)}}
            with patch("evo_grade_review.read_review",return_value=reviewed) as replay:
                scored,stage,refs=overlap.candidate_score(root,plan,row,{"status":"submitted"})
                self.assertEqual(stage,root/"grading-reviews"/tag/"attempt-001/official")
                self.assertEqual(scored,reviewed["scored"])
                self.assertEqual(refs["grading_review_result"],proof)
                replay.assert_called_once_with(root,plan,plan["jobs"][0],{"status":"submitted"})
                proof["sha256"]="d"*64
                with self.assertRaisesRegex(ValueError,"changed"):
                    overlap.candidate_score(root,plan,row,{})

    def test_same_total_can_hide_different_named_tests_and_partial_group_is_unknown(self):
        target, regression = overlap.GROUPS
        labels = {target: {"a", "b", "c"}, regression: {"r"}}
        keys = overlap.PRODUCTS
        groups = {p:{target:vals, regression:{"r"}} for p, vals in zip(keys, ({"a"}, {"b"}, {"b"}))}
        b = overlap.block_scores({}, groups, labels)["by_group"]
        self.assertEqual({k:v["count"] for k,v in b[target].items()}, {"100":1, "011":1, "000":1})
        self.assertEqual(b[target]["100"]["differing_labels"], ["a"])
        self.assertEqual(b[regression]["111"]["count"], 1)
        groups[keys[0]][regression] = None
        self.assertIsNone(overlap.block_scores({}, groups, labels)["by_group"][regression])
        self.assertEqual(overlap.reductions({"a","b"},{"a","c"},labels[target]),
                         {"credited":2, "retained_from_noop":1,"new_from_noop":1,"lost_from_noop":1,"not_credited":1})

    def test_incomplete_or_duplicate_labels_never_count_as_known_failure(self):
        target, regression = overlap.GROUPS
        doc = {"tests_status":{target:{"success":["a"],"failure":[]},regression:{"success":[],"failure":["r"]}}}
        labels = {target:{"a","b"},regression:{"r"}}
        y = overlap.outcomes(doc,labels)
        self.assertIsNone(y[target])
        self.assertEqual(y[regression],set())
        doc["tests_status"][target]["failure"] = ["a"]
        with self.assertRaisesRegex(ValueError,"duplicate"):
            overlap.outcomes(doc,labels)
        doc["tests_status"][target]["failure"] = ["unknown"]
        with self.assertRaisesRegex(ValueError,"unexpected"):
            overlap.outcomes(doc,labels)

    def test_medians_require_all_three_distinct_fully_observed_repeats(self):
        t, r = overlap.GROUPS
        def cell(repeat, value):
            return dict(repeat=repeat, product="codex", model="p", patch_bytes=value*10,
                        groups={t:{"new_from_noop":value}, r:{"retained_from_noop":value+1}})
        rows = [cell(1,4),cell(2,8),cell(3,1)]
        self.assertEqual(overlap.medians(rows,"p","codex")["patch_bytes"],40)
        rows[1]["groups"][r] = None
        self.assertEqual(overlap.medians(rows,"p","codex")["complete_groups"],2)
        self.assertIsNone(overlap.medians(rows,"p","codex")["target_new"])
        rows[1] = cell(1,8)
        self.assertIsNone(overlap.medians(rows,"p","codex")["regression_retained"])

    def test_verifier_receives_identical_prediction_test_patch_and_script(self):
        with TemporaryDirectory() as tmp:
            root=Path(tmp)
            inst="project-v1"
            report=root/"logs/run_evaluation/candidate-x/candidate-x"/inst/"report.json"
            report.parent.mkdir(parents=True)
            spec={"test_patch":"official-test\n"}
            patch="candidate-change\n"
            def save(p,v):
                p.parent.mkdir(parents=True,exist_ok=True)
                p.write_text(json.dumps(v))
            pred=root/"candidate-x/preds.json"
            save(pred,{inst:{"model_patch":patch}})
            save(root/"output_final"/(inst+".json"),spec)
            save(report,{inst:{}})
            eval_file=report.with_name("eval.sh")
            eval_file.write_text("frozen command")
            applied=report.with_name("patch.diff")
            applied.write_text(spec["test_patch"]+patch)
            refs=overlap.bind_grader(root,inst,report,spec,patch)
            self.assertEqual(refs["test_script"]["sha256"],overlap.sha(eval_file.read_bytes()))
            with self.assertRaisesRegex(ValueError,"command"):
                overlap.bind_grader(root,inst,report,spec,patch,"0"*64)
            applied.write_text(patch+spec["test_patch"])
            with self.assertRaisesRegex(ValueError,"patch bytes"):
                overlap.bind_grader(root,inst,report,spec,patch)
            applied.write_text(spec["test_patch"]+patch)
            save(pred,{inst:{"model_patch":"same size bogus!"}})
            with self.assertRaisesRegex(ValueError,"prediction"):
                overlap.bind_grader(root,inst,report,spec,patch)


if __name__ == "__main__":
    unittest.main()
