"""Offline public regrading proof, including original delivery deadlines and document tampering."""
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import engineering_results as er
import evo_grade_review as replay
import formal_report as formal
import seal_formal


def save(path,value):
    path.parent.mkdir(parents=True,exist_ok=True)
    path.write_text(json.dumps(value) if not isinstance(value,str) else value)
    return replay.ref(path)


def dask_setup_tls_trace():
    commit = replay.DASK_ENV_SPEC["environment_setup_commit"]
    return "\n".join((
        "Traceback (most recent call last):",
        '  File "/official/SWE-bench/evaluate_instance.py", line 53, in pull_and_retag_instance_images',
        '  File "/official/SWE-bench/swebench/harness/test_spec/test_spec.py", line 216, in make_test_spec',
        '  File "/official/SWE-bench/swebench/harness/test_spec/python.py", line 34, in get_environment_yml_by_commit',
        "requests.exceptions.SSLError: HTTPSConnectionPool(host='raw.githubusercontent.com', port=443): "
        f"Max retries exceeded with url: /dask/dask/{commit}/continuous_integration/environment-3.10.yaml "
        "(Caused by SSLError(SSLEOFError(8, '[SSL: UNEXPECTED_EOF_WHILE_READING] EOF occurred in violation of protocol (_ssl.c:1007)')))",
    ))


class GradingReviewTests(unittest.TestCase):
    def setup_case(self,conflict=False,timeout=False,continuation=False,tls_replay=None):
        tmp=TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        data=Path(tmp.name)
        tls = tls_replay is not None
        continuation = continuation or tls
        dask = conflict or tls
        task=formal.DASK if dask else formal.DVC
        project="dask" if dask else "dvc"
        root=data/"runs"/("evo-"+project+"-high-formal-dec01-a")
        model=formal.MODELS[int(dask)]
        product="codex" if continuation else "claude-code" if conflict else "kiana"
        repeat=2 if continuation or not conflict else 1
        if tls:
            repeat = 3
        tid=root.name+"__"+model.split("/")[-1]+"__"+product+"__r"+str(repeat)
        job=dict(trial_id=tid,product=product,model=model,repeat=repeat)
        receipt=dict(task=task,wiretap_tag=tid,status="agent_timeout" if timeout else "submitted",model=model,
                     product=product,base_commit="base",image="actor",requested_effort="high",effective_effort="high",
                     timeout=5400,prompt_sha256="prompt",profile_sha256="profile")
        if tls:
            receipt.update(status="product_error", base_commit=replay.DASK_ENV_SPEC["base_commit"])
        original=root/tid
        actor_ref=save(original/"receipt.json",receipt)
        change="candidate\n"
        patch_ref=save(original/"candidate.patch",change)
        revision="1234567"+"a"*33
        checkout=data/"datasets"/("swe-evo-"+revision[:7])
        upstream=save(checkout/"SWE-bench/evaluate_instance.py","upstream")
        dataset=data/"datasets/engineering-public-reserve-b"
        spec=dict(instance_id=task,image="team/image",base_commit="base",test_patch="test\n")
        if tls:
            spec.update(replay.DASK_ENV_SPEC)
        package=save(dataset/"verifier"/task/"task.json",spec)
        grader=Path(replay.__file__).resolve().parents[1]/"suites/engineering/swe-evo/verify.py"
        gold=data/"gold"/"report.json"
        labels={"FAIL_TO_PASS":{"feature"},"PASS_TO_PASS":{"regression"}}
        def scores(passed):
            return {"resolved":passed,"tests_status":{
                k:{"success":list(ids) if passed else [],"failure":[] if passed else list(ids)} for k,ids in labels.items()}}
        yes=save(gold,{task:scores(True)})
        no=save(data/"noop"/"report.json",{task:scores(False)})
        goldlog=save(gold.with_name("run_instance.log"),f"Environment image sweb.env.py.test:latest found for {task}")
        gold_script=save(gold.with_name("eval.sh"),"pytest")
        controls=[dict(report=z["path"],sha256=z["sha256"],resolved=value) for z,value in ((yes,True),(no,False))]
        plan=dict(stage="formal",jobs=[job],instance=task,effort="high",image="actor",prompt_sha256="prompt",
                  timeout_seconds=5400,revision=revision,controls=controls,files={"gateway_models.json":"profile"})
        if continuation:
            plan["jobs"]=[dict(trial_id=f"{root.name}__{m.split('/')[-1]}__{p}__r{r}",model=m,product=p,repeat=r)
                          for r in (1,2,3) for m in formal.MODELS for p in formal.PRODUCTS]
        planref=save(root/"plan.json",plan)
        final={**job,"status":"infra_review","error_type":"RuntimeError","resolved":None,"on_time_pass":None}
        if not continuation:
            save(root/"report.json",{"planned":1,"rows":[final]})
        inp={"gold":{"official_grade":yes,"test_script":gold_script}}
        mock_project=patch.object(replay,"project_files",return_value=(spec,labels,{},inp))
        self.addCleanup(mock_project.stop)
        mock_project.start()
        git=patch.object(replay,"checkout_matches")
        self.addCleanup(git.stop)
        git.start()
        orig=replay.grading_paths(root/("grade-"+tid),task)
        attempt=root/"grading-reviews"/tid/"attempt-001"
        out=attempt/"official";after=replay.grading_paths(out,task)
        def inputs(files,merge,log):
            result={"task":save(files["task"],spec),"preds":save(files["preds"],{task:{"model_patch":change}}),
                    "upstream_log":save(files["upstream_log"],log)}
            if merge:
                result.update(merged_patch=save(files["merged_patch"],spec["test_patch"]+change),
                              run_log=save(files["run_log"],"Failed to apply patch to container:\n>>>>> Patch Apply Failed:" if conflict or tls_replay == "patch_conflict" else "stepped"))
            return result
        f="patch_apply_failed" if conflict else "registry_500"
        log=">>>>> Patch Apply Failed:" if conflict else "500 Server Error: Internal Server Error for url: /images/create?"
        if continuation:
            log+="\nAll instances run."
        if tls:
            f = replay.DASK_ENV_TLS
            log = dask_setup_tls_trace()
        oldart=inputs(orig,conflict,log)
        if tls:
            fingerprint = patch.object(replay, "DASK_ENV_LOG_SHA", oldart["upstream_log"]["sha256"])
            fingerprint.start()
            self.addCleanup(fingerprint.stop)
        argv=[str(data/"venvs/swe-evo-official/bin/python"),"-B",str(grader),"--checkout",str(checkout),
              "--dataset",str(dataset),"--instance",task,"--patch",patch_ref["path"],"--output",str(out)]
        reg=dict(schema=1,**job,instance=task,actor_status=receipt["status"],plan=planref,receipt=actor_ref,
                 patch=patch_ref,grader=replay.ref(grader),test_package=package,original_log=oldart["upstream_log"],
                 actor_image="actor",verifier_image=dict(image_id=replay.IMAGES[task],source_ref="team/image:latest",
                     repo_digests=["team/image@sha256:"+"e"*64],env_ref="sweb.env.py.test:latest",
                     instance_ref="sweb.eval.x86_64."+task+":latest",gold_log=goldlog,rootfs_layers=["sha256:"+"b"*64],
                     instance_alias_initial_id=None),original_failure=f,original_artifacts=oldart,invocation=argv,
                 source_revision=revision,upstream_entrypoint=upstream,candidate_attempts_added=0,registered_unix=1)
        if continuation:
            reg["registered_unix"]=100
        self.regpath=attempt/"registration.json"
        regref=save(self.regpath,reg)
        replay_status = "patch_apply_failed" if conflict else "graded"
        replay_log = log if conflict else "success"
        if tls_replay == "patch_conflict":
            replay_status = "patch_apply_failed"
            replay_log = ">>>>> Patch Apply Failed:\nAll instances run."
        elif tls_replay in ("tls", "unknown"):
            replay_status = "review_error"
            replay_log = log if tls_replay == "tls" else "requests.exceptions.ConnectionError: network unavailable"
        art=inputs(after,replay_status != "review_error",replay_log)
        grade=None
        if replay_status == "graded":
            doc=scores(True)
            saved=save(after["report"],{task:doc})
            grade=dict(report=saved["path"],sha256=saved["sha256"],resolved=True,
                       tests={k:{n:len(items) for n,items in v.items()} for k,v in doc["tests_status"].items()})
            save(after["script"],"pytest")
        self.resultpath=attempt/"result.json"
        self.result=dict(schema=1,trial_id=tid,registration_sha256=regref["sha256"],status=replay_status,
                         exit_code=int(replay_status != "graded"),candidate_attempts_added=0,official_grade=grade,artifacts=art,finished_unix=2)
        if continuation:
            self.result["finished_unix"]=110
        save(self.resultpath,self.result)
        save(attempt/"verifier-exit.json",{"exit_code":int(replay_status != "graded")})
        self.root,self.plan,self.job,self.rec,self.labels,self.after=root,plan,job,receipt,labels,after
        if continuation:
            later=[j["trial_id"] for j in plan["jobs"] if j["repeat"]==3 or j==job]
            if tls:
                later.append(next(j["trial_id"] for j in plan["jobs"] if j["repeat"]==2))
            self.admission=data/"jobs/dask-native-continuation-dec01/admission.json"
            saved=save(self.admission,{"registered_at":"1970-01-01T00:01:00+00:00","original_run":str(root),
                       "plan_sha256":planref["sha256"],"untouched":later,
                       "prior_entered":[j["trial_id"] for j in plan["jobs"] if j["trial_id"] not in later]})
            pin=patch.dict(replay.dask_orphan.PINS,admission=saved["sha256"])
            pin.start();self.addCleanup(pin.stop)
            for file,at in ((original/"receipt.json",70),(original/"candidate.patch",80),(orig["upstream_log"],90),
                            (self.regpath,100),(after["task"],101),(after["preds"],101),
                            (attempt/"verifier-exit.json",109),(self.resultpath,110)):
                os.utime(file,(at,at))

    def formal_row(self):
        return next(row for row in formal.public_rows(self.root,formal.Snapshot(),{},0,reserved=self.plan["instance"]==formal.DASK)
                    if row["trial_id"]==self.job["trial_id"])

    def review(self):
        return replay.read_review(self.root,self.plan,self.job,self.rec)

    def test_same_patch_official_result_uses_original_delivery_and_records_initial_failure(self):
        self.setup_case(timeout=True)
        row=self.formal_row()
        self.assertEqual((row["status"],row["raw_status"],row["grade_disposition"]),("timeout","agent_timeout","same_patch_official_scored"))
        art=er.inspect_row(row,self.plan,self.labels)
        self.assertEqual((art["artifact_full"],art["on_time_full"]),(True,False))
        self.assertEqual(art["original_grader_classification"],"registry_500")
        self.assertIn("grading_review_result",art["evidence"])
        (self.root/"report.json").unlink()
        self.assertEqual(self.formal_row()["grade_disposition"],"same_patch_official_scored")

    def test_unscorable_reproduced_conflict_has_no_artifact_or_product_score(self):
        self.setup_case(conflict=True)
        row=self.formal_row()
        self.assertEqual((row["status"],row["raw_status"],row["grade_disposition"]),("unverified","submitted","same_patch_conflict_reproduced"))
        art=er.inspect_row(row,self.plan,self.labels)
        self.assertIsNone(art["artifact_full"])
        self.assertIsNone(art["on_time_full"])
        self.assertEqual(art["original_grader_classification"],"patch_apply_failed")
        self.assertIsNone(self.review()["scored"])

    def test_continuation_consumes_one_registered_replay_without_changing_the_candidate_score(self):
        self.setup_case(conflict=True,continuation=True)
        result=self.review()
        self.assertEqual(result["disposition"],"same_patch_conflict_reproduced")
        self.assertEqual(result["refs"]["review_continuation_admission"],replay.ref(self.admission))
        self.assertIsNone(result["scored"])
        row=next(row for row in formal.public_rows(self.root,formal.Snapshot(),{},0,reserved=True)
                 if row["trial_id"]==self.job["trial_id"])
        self.assertEqual((row["status"],row["raw_status"],row["grade_disposition"]),
                         ("unverified","submitted","same_patch_conflict_reproduced"))
        self.assertNotIn("official_grade",row["artifacts"])
        self.resultpath.unlink()
        self.assertEqual(self.review()["disposition"],"same_patch_review_pending")

    def test_tls_original_and_pending_replay_have_no_publishable_score(self):
        self.setup_case(tls_replay="graded")
        work = self.regpath.parent.parent
        saved = work.with_name("not-published-yet")
        work.rename(saved)
        original = self.formal_row()
        self.assertEqual(original["status"], "product_error")
        self.assertNotIn("official_grade", original["artifacts"])
        self.assertFalse(seal_formal.reviewed_public_cell(original, self.root / "report.json"))
        saved.rename(work)
        self.resultpath.unlink()
        pending = self.formal_row()
        self.assertEqual(pending["grade_disposition"], "same_patch_review_pending")
        self.assertNotIn("official_grade", pending["artifacts"])
        self.assertFalse(seal_formal.reviewed_public_cell(pending, self.root / "report.json"))

    def test_tls_replay_official_success_keeps_original_product_error(self):
        self.setup_case(tls_replay="graded")
        row = self.formal_row()
        self.assertEqual((row["status"], row["raw_status"]), ("product_error", "product_error"))
        reviewed = self.review()
        self.assertEqual(reviewed["disposition"], "same_patch_official_scored")
        self.assertTrue(reviewed["scored"]["resolved"])
        self.assertFalse(reviewed["scored"]["on_time_pass"])
        self.assertIn("official_grade", row["artifacts"])
        self.assertTrue(seal_formal.reviewed_public_cell(row, self.root / "report.json"))
        with self.assertRaisesRegex(ValueError, "delivery status"):
            seal_formal.reviewed_public_cell({**row, "status": "passed"}, self.root / "report.json")

    def test_tls_repeated_setup_failure_and_new_patch_conflict_close_with_unknown_score(self):
        for outcome, disposition in (("tls", "same_patch_setup_tls_reproduced"),
                                     ("patch_conflict", "same_patch_replay_patch_conflict"),
                                     ("unknown", "same_patch_review_inconclusive")):
            with self.subTest(outcome=outcome):
                self.setup_case(tls_replay=outcome)
                row = self.formal_row()
                self.assertEqual((row["status"], row["raw_status"]), ("product_error", "product_error"))
                self.assertEqual(row["grade_disposition"], disposition)
                self.assertIsNone(self.review()["scored"])
                self.assertNotIn("official_grade", row["artifacts"])
                self.assertEqual(seal_formal.reviewed_public_cell(row, self.root / "report.json"), outcome != "unknown")

    def test_changed_continuation_admission_or_job_outside_the_seven_cannot_authorize_a_review(self):
        self.setup_case(conflict=True,continuation=True)
        admission=replay.read(self.admission)
        tid=self.job["trial_id"]
        before=admission["prior_entered"]
        after=admission["untouched"]
        i=after.index(tid)
        after[i],before[0]=before[0],after[i]
        saved=save(self.admission,admission)
        with self.assertRaisesRegex(ValueError,"admission changed"):
            self.review()
        with patch.dict(replay.dask_orphan.PINS,admission=saved["sha256"]):
            with self.assertRaisesRegex(ValueError,"seven unissued"):
                self.review()

    def test_post_execution_registration_and_unfinished_original_exception_fail_closed(self):
        self.setup_case(conflict=True,continuation=True)
        os.utime(self.regpath,(102,102))
        with self.assertRaisesRegex(ValueError,"registration follows"):
            self.review()
        os.utime(self.regpath,(100,100))
        os.utime(self.regpath.parent/"verifier-exit.json",(120,120))
        with self.assertRaisesRegex(ValueError,"completion precedes"):
            self.review()
        reg=replay.read(self.regpath)
        log=Path(reg["original_log"]["path"])
        incomplete=save(log,">>>>> Patch Apply Failed:")
        reg["original_artifacts"]["upstream_log"]=reg["original_log"]=incomplete
        self.result["registration_sha256"]=save(self.regpath,reg)["sha256"]
        save(self.resultpath,self.result)
        os.utime(log,(90,90))
        os.utime(self.regpath,(100,100))
        with self.assertRaisesRegex(ValueError,"incomplete or ambiguous"):
            self.review()

    def test_mutated_same_patch_or_official_test_population_is_rejected_even_with_updated_hash(self):
        self.setup_case()
        for key,bad,reason in (("preds",{self.plan["instance"]:{"model_patch":"changed"}},"prediction"),
                               ("merged_patch","modified","merged patch")):
            file=self.after[key];before=file.read_bytes()
            original=self.result["artifacts"][key]
            self.result["artifacts"][key]=save(file,bad)
            save(self.resultpath,self.result)
            with self.assertRaisesRegex(ValueError,reason):
                self.review()
            file.write_bytes(before)
            self.result["artifacts"][key]=original
        doc=replay.read(self.after["report"])
        doc[self.plan["instance"]]["tests_status"]["FAIL_TO_PASS"]["success"]=["another test"]
        self.result["official_grade"]["sha256"]=save(self.after["report"],doc)["sha256"]
        save(self.resultpath,self.result)
        with self.assertRaisesRegex(ValueError,"unexpected official label"):
            self.review()
        row=self.formal_row()
        self.assertEqual(row["grading_review_state"],"unverified_evidence")
        self.assertNotIn("official_grade",row["artifacts"])

    def test_exit_code_changed_or_another_candidate_attempt_invalidates_review(self):
        self.setup_case()
        self.result["candidate_attempts_added"]=1
        save(self.resultpath,self.result)
        with self.assertRaisesRegex(ValueError,"original candidate"):
            self.review()
        self.result["candidate_attempts_added"]=0
        save(self.resultpath,self.result)
        save(self.resultpath.with_name("verifier-exit.json"),{"exit_code":12})
        with self.assertRaisesRegex(ValueError,"exit differs"):
            self.review()

    def test_original_scored_receipt_wins_even_if_replay_has_different_verdict(self):
        self.setup_case()
        task=self.plan["instance"]
        tid=self.job["trial_id"]
        file=self.root/("grade-"+tid)/"logs"/"report.json"
        saved=save(file,{task:{"resolved":False}})
        save(self.root/tid/"scored.json",{**self.job,"status":self.rec["status"],"resolved":False,"patch_sha256":
             replay.ref(self.root/tid/"candidate.patch")["sha256"],"grade":{"report":str(file),"sha256":saved["sha256"],"resolved":False}})
        row=self.formal_row()
        self.assertEqual(row["status"],"failed")
        self.assertEqual(row["artifacts"]["official_grade"],saved)
        self.assertNotIn("grading_review_registration",row["artifacts"])


if __name__=="__main__":
    unittest.main()
