"""Temporary receipts exercise the registered comparison without Docker, network, or a model."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import analyze as a
import register
from arms import DELEGATE, PLAIN, WORK


def save(p, data):
    p.parent.mkdir(parents=True,exist_ok=True)
    p.write_text(json.dumps(data))
    return a.blob(p)[1]["sha256"]


class AnalysisTests(unittest.TestCase):
    def setUp(self):
        tmp=TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root=Path(tmp.name)
        self.reg=register.read(register.HERE/"registration.json")
        self.trials=self.reg["ledger"]["trials"]
        self.proto={"ref":{"sha256":"1"*64}}
        self.trace=self.root/"wiretap"
        self.trace.mkdir()

    def chosen(self,track, arm):
        return next(r for r in self.trials if r["track"]==track and r["arm"]==arm and
                    (track!="switch" or r["condition"]=="switch"))

    def claim(self,c):
        d=self.root/c["result_dir"]
        tag="kiana__"+c["trial_id"]
        h=save(d/"dispatch.json",{**c,"registration_sha256":a.PIN,"execution_protocol_sha256":self.proto["ref"]["sha256"],
                                  "wiretap_tag":tag,"started_unix":100})
        r={**c,"execution_protocol_sha256":self.proto["ref"]["sha256"],"dispatch_sha256":h,"wiretap_tag":tag,
           "attempt":1,"requested_effort":"high","protocol_status":"unverified","profile_reviewed_on_time_full":None,
           "finished_unix":112,"actual_cost_usd":None}
        obs={"schema_version":1,"trial_id":c["trial_id"],"arm":c["arm"],"protocol_status":"unverified",
             "wiretap":{"artifacts":[],"tag":tag,"requests":[]},"unknowns":["wiretap_missing_or_unsafe"]}
        r["observation_sha256"]=save(d/"evidence.json",obs)
        return d,r

    def engineering(self,c,timeout=False):
        d,r=self.claim(c)
        status="agent_timeout" if timeout else "completed"
        ident={"sha256":self.reg["fixtures"]["engineering"][c["task"]]["identity_sha256"],"path":"seed identity"}
        turn={"product":"kiana","channel":"main","resumed":False,"session_id":"aff22284-0b74-441d-993b-199e1de66bb6",
              "work_id":None if c["arm"]==PLAIN else 1}
        actor={"turn":None if timeout else turn,"actor_status":status,"status":status,"actor_seconds":40,"actor_finished_unix":110,
               "project_identity":ident}
        save(d/"actor-outcome.json",actor)
        checks=[{"id":k,"passed":True} for k in a.DIMENSIONS[c["task"]]]
        grade={"passed":True,"checks":checks}
        h=save(d/"external_grade.json",grade)
        r.update(**actor,reward=1,on_time_full=not timeout,grade_sha256=h,raw_result_sha256=h,
                 evidence=str(d/"external_grade.json"),checks_passed=len(checks),checks_total=len(checks))
        save(d/"receipt.json",r)
        return d,r

    def inspect(self,c):
        return a.inspect(c,self.root,self.reg,self.proto,self.trace)

    def test_undispatched_orphan_pending_and_changed_marker_stay_in_plan(self):
        c=self.chosen("engineering",PLAIN)
        self.assertEqual(self.inspect(c)["state"],"not_dispatched")
        (self.trace/("kiana__"+c["trial_id"])).mkdir()
        self.assertEqual(self.inspect(c)["state"],"gateway_without_dispatch")
        d,r=self.claim(c)
        self.assertEqual(self.inspect(c)["state"],"dispatch_without_terminal")
        p=d/"dispatch.json";v=json.loads(p.read_bytes());v["registration_sha256"]="wrong";save(p,v)
        result=self.inspect(c)
        self.assertIsNone(result["on_time_full"])
        self.assertFalse(result["claimed"])
        self.assertEqual(result["state"],"identity_unverified")

    def test_timeout_engineering_can_pass_all_checks_while_profile_remains_unknown(self):
        c=self.chosen("engineering",DELEGATE)
        d,r=self.engineering(c,True)
        got=self.inspect(c)
        self.assertIs(got["artifact_full"],True)
        self.assertIs(got["on_time_full"],False)
        self.assertIsNone(got["profile_reviewed_on_time_full"])
        self.assertIsNone(got["actual_billed_usd"])
        self.assertIsNone(got["worker_peak"])
        self.assertEqual(a.engineering_checks([got])[0]["timeout_artifact"],dict(yes=1,no=0,unknown=0))
        (d/"evidence.json").write_text("{}")
        got=self.inspect(c)
        self.assertTrue(got["artifact_full"])
        self.assertIn("observation/evidence_digest_differs",got["issues"])
        (d/"external_grade.json").write_text("{}")
        got=self.inspect(c)
        self.assertIsNone(got["artifact_full"])
        self.assertIsNone(got["on_time_full"])
        self.assertIsNone(got["checks"])

    def test_verified_model_zero_delegation_remains_in_available_arm(self):
        c=self.chosen("engineering",DELEGATE)
        d,r=self.engineering(c)
        tag=r["wiretap_tag"]
        req=self.trace/tag/"turn-0001.req.json"
        h=save(req,{"model":c["model"],"output_config":{"effort":"high"}})
        meta=req.with_name("turn-0001.meta.json")
        mh=save(meta,{"method":"POST","path":"/v1/messages","turn":1,"trial_id":tag,"response_summary":{"model":c["model"]}})
        sid=r["turn"]["session_id"]
        transcript=d/"actor/home/.kiana/agent/sessions/ws"/(sid+".jsonl")
        th=save(transcript,{"type":"session","id":sid})
        sh=a.hashlib.sha256(transcript.relative_to(d).as_posix().encode()).hexdigest()
        v={"trial_id":c["trial_id"],"arm":c["arm"],"protocol_status":"verified",
           "session_artifacts":[{"session_id":sid,"relative_path_sha256":sh,"sha256":th}],
           "observed_child_count":0,"observed_compaction_count":0,"worker_peak":0,
           "wiretap":{"tag":tag,"artifacts":[{"name":req.name,"sha256":h,"bytes":req.stat().st_size},
                                             {"name":meta.name,"sha256":mh,"bytes":meta.stat().st_size}],
             "requests":[{"kind":"generation","session_role":"main","turn":"turn-0001","session_id":sid,
                          "effort":"high","request_model":c["model"],
                          "returned_model":c["model"],"called_tools":[]}]}}
        r.update(protocol_status="verified",profile_reviewed_on_time_full=True,observation_sha256=save(d/"evidence.json",v))
        save(d/"receipt.json",r)
        got=self.inspect(c)
        self.assertEqual((got["arm"],got["observed_task_calls"],got["profile_reviewed_on_time_full"]),(DELEGATE,0,True))
        req.write_text("changed")
        got=self.inspect(c)
        self.assertIs(got["on_time_full"],True)
        self.assertIsNone(got["profile_reviewed_on_time_full"])
        self.assertEqual(got["protocol_status"],"unverified")

    def test_early_switch_checkpoint_failure_has_no_independent_terminal_artifact(self):
        c=self.chosen("switch",WORK);d,r=self.claim(c)
        sid="b79bd747-1659-49e9-b757-d4c3506b2927"
        turns=[{"event":"a-start","work":"A","channel":"main","product":"kiana","work_id":1,"session_id":sid,
                "resumed":False,"checkpoint":{"passed":False}}]
        raw={k:c[k] for k in ("condition","task","model","product")}
        raw.update(wiretap_tag=r["wiretap_tag"],image=self.reg["image_id"],timeout_seconds=900,
                   status="checkpoint_failed",reward=0,turns=turns)
        hp=save(d/"strict-receipt.json",raw)
        row={"kind":"attempt","trial_id":c["trial_id"],"arm":c["arm"],"wiretap_tag":r["wiretap_tag"]}
        journal=d/"switch-events.jsonl";journal.write_text(json.dumps(row)+"\n")
        r.update(strict_status="checkpoint_failed",status="checkpoint_failed",reward=0,on_time_full=False,
                 raw_result_sha256=hp,strict_receipt_sha256=hp,evidence=str(d/"strict-receipt.json"),
                 events_evidence=str(journal),events_sha256=a.blob(journal)[1]["sha256"],turns=turns,a_resume_verified=None)
        save(d/"receipt.json",r)
        got=self.inspect(c)
        self.assertEqual(got["issues"],[])
        self.assertFalse(got["on_time_full"])
        self.assertIsNone(got["artifact_full"])
        self.assertEqual(got["stages"],{"a-start":False,"b-done":None,"final":None})
        self.assertIsNone(got["a_resume_verified"])
        self.assertFalse(got["b_acknowledged"])

    def test_cluster_contrasts_and_did_require_each_registered_repeat(self):
        rows=[{**t, **{k:None for k in a.ENDPOINTS}} for t in self.trials]
        model=register.MODELS[0]; tasks=list(self.reg["fixtures"]["switch"])[:2]
        for r in rows:
            if r["model"]==model and r["task"] in tasks and r["track"]=="switch":
                r["on_time_full"]=r["arm"]==WORK and r["condition"]=="serial"
        results=a.effects(rows,self.reg,draws=50)
        def find(kind,arm=None):
            return next(x for x in results if x["kind"]==kind and x["model"]==model and
                        x["endpoint"]=="on_time_full" and (not arm or x["arm"]==arm))
        did=find("switch_loss_work_minus_plain")
        self.assertEqual((did["mean_difference"],did["complete_tasks"],did["paired_bootstrap_95"]),(1,2,[1,1]))
        self.assertEqual(did["included_repeat_wins_ties_losses"],{"wins":6,"ties":0,"losses":0})
        self.assertEqual(find("serial_minus_switch",WORK)["mean_difference"],1)
        self.assertEqual(find("serial_minus_switch",PLAIN)["mean_difference"],0)
        next(r for r in rows if r["task"]==tasks[0] and r["model"]==model and r["track"]=="switch" and
             r["condition"]=="switch" and r["arm"]==WORK and r["repeat"]==3)["on_time_full"]=None
        results=a.effects(rows,self.reg,draws=50)
        did=find("switch_loss_work_minus_plain")
        self.assertEqual(did["complete_tasks"],1)
        self.assertEqual(did["observed_repeat_pairs"],5)
        self.assertIsNone(did["paired_bootstrap_95"])

    def test_completed_switch_checks_original_a_session_and_actual_final_deadline(self):
        c=self.chosen("switch",WORK);d,r=self.claim(c)
        sid="75eb8871-5bc4-4d44-9c10-89559ec4bb4a"
        order=self.reg["wall_clock"]["switch"]["orders"]["switch"]
        turns=[{"event":event,"work":"B" if event=="b-done" else "A","channel":"main","product":"kiana",
                "work_id":2 if event=="b-done" else 1,"session_id":sid,"resumed":i>0,
                "checkpoint":{"passed":True}} for i,event in enumerate(order)]
        raw={k:c[k] for k in ("condition","task","model","product")}
        raw.update(wiretap_tag=r["wiretap_tag"],image=self.reg["image_id"],timeout_seconds=900,
                   status="completed",reward=1,turns=turns,final={"passed":True})
        hp=save(d/"strict-receipt.json",raw)
        events=[{"kind":"attempt","trial_id":c["trial_id"],"arm":WORK,"wiretap_tag":r["wiretap_tag"]},
                {"kind":"grader","phase":"final","state":"returned","result":{"passed":True},"within_deadline":False}]
        journal=d/"switch-events.jsonl";journal.write_text("".join(json.dumps(e)+"\n" for e in events))
        r.update(strict_status="completed",status="completed",reward=1,on_time_full=False,turns=turns,a_resume_verified=True,
                 raw_result_sha256=hp,strict_receipt_sha256=hp,evidence=str(d/"strict-receipt.json"),
                 events_evidence=str(journal),events_sha256=a.blob(journal)[1]["sha256"])
        save(d/"receipt.json",r)
        got=self.inspect(c)
        self.assertTrue(got["artifact_full"])
        self.assertFalse(got["on_time_full"])
        self.assertTrue(got["a_resume_verified"])
        self.assertTrue(got["b_acknowledged"])

    def test_execution_freeze_binds_archived_helpers_runtime_and_parent_ids(self):
        records={}
        for c in self.trials:
            key=c["primary_trial_id"]
            records[key]={k:c[k] for k in ("track","task","model","product","repeat","condition")}
            records[key].update(trial_id=key,condition=c["condition"] if c["track"]=="switch" else "project")
        for n in range(900-len(records)):
            records[str(n)]={"trial_id":str(n)}
        old=self.root/"ledger.json"
        ledger={"total":{"planned":900},"trials":list(records.values())}
        h=save(old,ledger)
        copies={}
        for name in ("execute.py","switch_runner.py","engineering_runner.py","observation.py","arms.py"):
            rel="suites/engineering/heldout/ablation/"+name
            p=self.root/"execution-code"/rel;p.parent.mkdir(parents=True,exist_ok=True)
            p.write_bytes((register.HERE/name).read_bytes())
            copies[rel]=a.blob(p)[1]["sha256"]
        ep={"run_id":self.reg["ledger"]["run_id"],"registration_sha256":a.PIN,"runtime_sources":copies,
            "runtime":{"image":self.reg["image_id"],"binary_version":self.reg["actor_cli"]["expected_version"],
            "binary_sha256":self.reg["actor_cli"]["expected_sha256"],"internal_network":self.reg["network"]},
            "wiretap_root":str(self.trace),"primary":{"cells":900,"seal_sha256":"c"*64,"ledger_sha256":h,
            "dispositions":{"passed":900},"ledger_path":str(old)}}
        save(self.root/"execution-protocol.json",ep)
        self.assertEqual(a.protocol(self.root,self.reg,self.trace)["sealed_primary"]["sha256"],h)
        next(iter(records.values()))["task"]="wrong-project"
        ep["primary"]["ledger_sha256"]=save(old,ledger)
        save(self.root/"execution-protocol.json",ep)
        with self.assertRaisesRegex(ValueError,"different_primary_matched_cell"):
            a.protocol(self.root,self.reg,self.trace)
        p.write_text("changed")
        with self.assertRaisesRegex(ValueError,"evidence_digest_differs"):
            a.protocol(self.root,self.reg,self.trace)

    def test_zero_sample_cli_does_not_write_report(self):
        with patch.object(a,"build",return_value={"claimed":0,"terminal_receipts":0,"trace_root":str(self.trace)}), \
             patch("sys.argv",["analyze","--data-root",str(self.root),"--json",str(self.root/"out.json"),
                               "--markdown",str(self.root/"out.md")]):
            a.main()
        self.assertFalse((self.root/"out.json").exists())
        self.assertFalse((self.root/"out.md").exists())


if __name__=="__main__":
    unittest.main()
