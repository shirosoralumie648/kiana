from itertools import product
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import engineering_results as er


def save(path, data):
    content = json.dumps(data).encode()
    path.parent.mkdir(parents=True,exist_ok=True)
    path.write_bytes(content)
    return {"path":str(path),"sha256":er.digest(content)}


class EngineeringResultsTests(unittest.TestCase):
    def setUp(self):
        temp=TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root=Path(temp.name)
        self.task=er.DVC
        self.key="formal-test-trial"
        self.job=dict(trial_id=self.key, product="kiana",model=er.MODELS[0],repeat=1)
        self.plan={"jobs":[self.job]}
        self.row=dict(self.job,task=self.task,run=str(self.root),status="timeout",artifacts={})
        self.folder=self.root/self.key
        self.raw={**self.job,"task":self.task,"status":"agent_timeout","requested_effort":"high","wiretap_tag":self.key}
        self.row["artifacts"]["receipt"]=save(self.folder/"receipt.json",self.raw)
        patch=self.folder/"candidate.patch"
        patch.write_text("a patch")
        self.targets={"FAIL_TO_PASS":{"new1","new2"},"PASS_TO_PASS":{"old1"}}

    def test_timeout_patch_independently_resolved_not_ontime(self):
        art=self.row["artifacts"]
        details={"resolved":True,"tests_status":{g:{"success":sorted(names),"failure":[]} for g,names in self.targets.items()}}
        grade=self.root/("grade-"+self.key)/"logs/report.json"
        art["official_grade"]=save(grade,{self.task:details})
        art["patch"]={"path":str(self.folder/"candidate.patch"),"sha256":er.digest(b"a patch")}
        art["scored"]=save(self.folder/"scored.json",dict(self.job,status="agent_timeout",resolved=True,on_time_pass=False,
                                 grade={"sha256":art["official_grade"]["sha256"]},patch_sha256=art["patch"]["sha256"]))
        r=er.inspect_row(self.row,self.plan,self.targets)
        self.assertIs(r["on_time_full"],False)
        self.assertIs(r["artifact_full"],True)
        self.assertIsNone(r["log_statuses"])
        self.assertEqual(r["public_tests"]["FAIL_TO_PASS"]["credited"],2)
        self.assertEqual(er.summarize([r])["timeouts_with_nonempty_patch"],1)
        grade.write_text("{}")
        invalid=er.inspect_row(self.row,self.plan,self.targets)
        self.assertIsNone(invalid["artifact_full"])
        self.assertEqual(invalid["artifact_grade_state"],"unverified")

    def test_ungarded_timeout_patch_retains_unknown(self):
        r=er.inspect_row(self.row,self.plan,self.targets)
        self.assertTrue(r["patch"]["nonempty"])
        self.assertIsNone(r["public_tests"])
        self.assertIsNone(r["artifact_full"])
        self.assertFalse(r["on_time_full"])

    def test_official_case_omissions_and_log_coverage(self):
        g=er.official_dimensions({"tests_status":{"FAIL_TO_PASS":{"success":["new1"],"failure":[]}}},self.targets)
        self.assertEqual(g["FAIL_TO_PASS"]["unreported"],1)
        self.assertIsNone(g["PASS_TO_PASS"]["credited"])
        self.assertFalse(g["FAIL_TO_PASS"]["fully_reported"])
        log=b"FAILED new1\n>>>>> Start Test Output\nPASSED old1\nERROR new2 - detail\n>>>>> End Test Output"
        observed=er.explicit_log_statuses(log,self.targets)
        self.assertEqual(observed["FAIL_TO_PASS"]["without_explicit_status"],1)
        self.assertEqual(observed["PASS_TO_PASS"]["by_status"],{"PASSED":1})

    def test_profile_uncertain_artifact_is_visible_without_product_credit(self):
        task="click"; folder=self.root/"trials"/self.key
        held={**self.job,"condition":self.job["model"],"task":task,"suite":"engineering-heldout"}
        plan={"reasoning_effort":"high","ledger":{"run_id":self.root.name,"trials":[held]}}
        grade=folder/"external_grade.json"
        gr={"passed":True,"checks":[{"id":k,"passed":True} for k in er.DIMENSIONS[task]]}
        receipt={**held,"requested_effort":"high","reward":1,"wire_requests_match":False,
                 "status":"completed","evidence":str(grade)}
        row={**self.row,"task":task,"condition":"project","status":"unverified","artifacts":{
            "grade":save(grade,gr),"receipt":save(folder/"receipt.json",receipt)}}
        r=er.inspect_row(row,plan,None)
        self.assertTrue(r["artifact_full"])
        self.assertIsNone(r["on_time_full"])
        self.assertEqual(len(r["private_checks"]),4)
        gr["checks"].pop()
        row["artifacts"]["grade"]=save(grade,gr)
        incomplete=er.inspect_row(row,plan,None)
        self.assertIsNone(incomplete["artifact_full"])
        self.assertIn(None,incomplete["private_checks"].values())

    def test_forbid_calibration_and_duplicate_slots(self):
        rows=[dict(track="engineering",task=t,model=m,product=p,repeat=r,condition="project")
              for t,m,p,r in product([*er.DIMENSIONS,er.DVC,er.DASK],er.MODELS,er.PRODUCTS,(1,2,3))]
        ledger={"total":{"planned":900},"trials":[*rows,*[{"track":"other"}]*792]}
        self.assertEqual(len(er.formal_plan(ledger)),108)
        rows[0]["task"]="calibration-pydantic"
        with self.assertRaisesRegex(ValueError,"unexpected engineering projects"): er.formal_plan(ledger)
        rows[0].update(rows[1])
        with self.assertRaisesRegex(ValueError,"invalid engineering coverage"): er.formal_plan(ledger)

    def test_private_check_repeats_preserve_order_model_and_unknowns(self):
        rows = [
            dict(task=task, model=model, product=cli, repeat=repeat, private_checks=None)
            for task, model, cli, repeat in product(er.DIMENSIONS, er.MODELS, er.PRODUCTS, (3, 1, 2))
        ]
        for row in rows:
            if (row["task"], row["product"]) != ("click", "codex"):
                continue
            if row["model"] == er.MODELS[0]:
                row["private_checks"] = {1: {"validation": False}, 2: {}, 3: {"validation": True}}[row["repeat"]]
            else:
                row["private_checks"] = {"validation": True}
        dimensions = er.private_dimensions(rows)
        check = dimensions["click"]["validation"]
        self.assertEqual(sum(map(len, dimensions.values())), 24)
        self.assertEqual((check["passed"], check["failed"], check["unknown"]), (4, 1, 13))
        by_model = check["outcomes_by_model_product"]
        self.assertEqual(by_model[er.MODELS[0]]["codex"], [False, None, True])
        self.assertEqual(by_model[er.MODELS[1]]["codex"], [True, True, True])
        self.assertEqual(by_model[er.MODELS[0]]["kiana"], [None, None, None])
        self.assertEqual(dimensions["click"]["dispatch"]["unknown"], 18)


class RetainedDaskTests(unittest.TestCase):
    def setUp(self):
        temp=TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root=Path(temp.name)
        self.run=self.root/"runs/evo-dask-high-formal-dec01-a"
        model="workbuddy/glm-5.3-flash"
        tid=self.run.name+"__glm-5.3-flash__kiana__r2"
        job=dict(trial_id=tid,repeat=2,model=model,product="kiana")
        jobs=[job,*[{"trial_id":f"other-{i}"} for i in range(17)]]
        self.folder=self.root/"jobs/wiretap-continuity-dec01-1957/frozen-actors"/tid
        self.spec={"instance_id":er.DASK,"test_patch":"official tests\n"}
        self.tests={"FAIL_TO_PASS":{"x"},"PASS_TO_PASS":{"y"}}
        task=save(self.root/"datasets/engineering-public-reserve-b/verifier"/er.DASK/"task.json",self.spec)
        self.gold=self.root/"gold/report.json"
        self.plan=dict(jobs=jobs,instance=er.DASK,image="image",effort="high",timeout_seconds=5400,prompt_sha256="prompt",
                       verifier_sha256=task["sha256"],controls=[{"report":str(self.gold)}],files={"run_candidate.py":"exporter",
                        "verify.py":er.digest((er.engineering_overlap.SCRIPTS/"verify.py").read_bytes())})
        self.planref=save(self.run/"plan.json",self.plan)
        admission=save(self.root/"jobs/dask-native-continuation-dec01/admission.json",dict(original_run=str(self.run),
                       plan_sha256=self.planref["sha256"],prior_entered=[j["trial_id"] for j in jobs[:11]],
                       untouched=[j["trial_id"] for j in jobs[11:]]))
        admission_pin=patch.object(er,"RETAINED_ADMISSION_SHA",admission["sha256"])
        admission_pin.start()
        self.addCleanup(admission_pin.stop)
        actor=self.run/tid
        receipt=save(actor/"receipt.json",dict(task=er.DASK,product="kiana",model=model,wiretap_tag=tid,
                     status="running",requested_effort="high",image="image",prompt_sha256="prompt",timeout=5400))
        self.row=dict(job,task=er.DASK,run=str(self.run),status="unverified",artifacts={"receipt":receipt})
        self.patch=self.folder/"retained-workspace.patch"
        self.patch.parent.mkdir(parents=True)
        self.patch.write_bytes(b"retained candidate\n")
        self.capture=dict(trial=tid,seed=str(actor/"tmpseed"),workspace=str(actor/"actor/workspace"),
                          native_image="image",exporter_sha256="exporter",original_receipt=receipt["path"],
                          original_receipt_sha256=receipt["sha256"],patch_sha256=er.digest(self.patch.read_bytes()),
                          patch_bytes=self.patch.stat().st_size,sampled_unix=1)
        self.capture_ref=save(self.folder/"capture.json",self.capture)
        self.grade=dict(trial=tid,capture_sha256=self.capture_ref["sha256"],patch_sha256=self.capture["patch_sha256"],
                        official_exit=1,official=None,scope="retained artifact only",timed_submission_proven=False,
                        finished_at="2026-12-01T12:00:00+00:00")
        self.grade_ref=save(self.folder/"retained-grade.json",self.grade)
        self.files=er.grading_paths(self.folder/"official",er.DASK)
        save(self.files["preds"],{er.DASK:{"model_patch":self.patch.read_text()}})
        save(self.files["task"],self.spec)
        self.files["run_log"].parent.mkdir(parents=True)
        self.files["run_log"].write_text("Failed to apply patch to container:\nPatch Apply Failed\n")
        self.files["upstream_log"].write_text("Patch Apply Failed\n")
        self.files["merged_patch"].write_text(self.spec["test_patch"]+self.patch.read_text())
        (self.folder/"official-wrapper.log").write_text("upstream exited 0, 0 report(s)")

    def result(self):
        return er.retained_dask(self.row,self.plan,self.planref,self.tests,(self.capture_ref["sha256"],self.grade_ref["sha256"]))

    def test_failed_apply_and_normal_grading_have_separate_denominators(self):
        result=self.result()
        self.assertEqual(result["grade_state"],"patch_apply_failed")
        self.assertEqual(result["patch"]["bytes"],19)
        self.assertIsNone(result["resolved"])
        self.assertIsNone(result["public_tests"])
        normal=er.inspect_row(self.row,self.plan,self.tests)
        self.assertIsNone(normal["patch"])
        self.assertEqual(er.summarize([normal])["graded_artifacts"],0)
        self.assertEqual(er.summarize([normal])["on_time_decided"],0)

    def test_swapped_actor_or_changed_capture_or_prediction_cannot_score(self):
        self.patch.write_text("changed")
        self.assertIsNone(self.result()["patch"])
        self.patch.write_text("retained candidate\n")
        save(self.files["preds"],{er.DASK:{"model_patch":"from a different actor"}})
        r=self.result()
        self.assertEqual(r["patch"]["sha256"],self.capture["patch_sha256"])
        self.assertIsNone(r["resolved"])
        self.assertEqual(r["grade_state"],"unverified")
        self.capture["workspace"]=str(self.run/"another-id/actor/workspace")
        self.capture_ref=save(self.folder/"capture.json",self.capture)
        self.assertIsNone(self.result()["patch"])

    def test_only_a_bound_complete_official_parse_can_supply_retained_test_counts(self):
        self.grade["official_exit"]=0
        self.grade["official"]={"resolved":True}
        self.grade_ref=save(self.folder/"retained-grade.json",self.grade)
        self.assertIsNone(self.result()["public_tests"])
        outcomes={g:{"success":sorted(names),"failure":[]} for g,names in self.tests.items()}
        report=save(self.files["report"],{er.DASK:{"resolved":True,"tests_status":outcomes}})
        self.grade["official"]={**report,"report":report["path"],"resolved":True,
                                 "tests":{g:{"success":len(names),"failure":0} for g,names in self.tests.items()}}
        self.files["script"].write_text("test")
        self.gold.parent.mkdir(parents=True)
        self.gold.with_name("eval.sh").write_text("test")
        self.grade_ref=save(self.folder/"retained-grade.json",self.grade)
        r=self.result()
        self.assertTrue(r["resolved"])
        self.assertEqual(r["public_tests"]["FAIL_TO_PASS"]["credited"],1)
        self.assertFalse(r["timed_submission_proven"])


if __name__=="__main__":
    unittest.main()
