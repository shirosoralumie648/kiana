"""SWE artifact and paired-control reconciliation with local evidence only."""
import hashlib
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import swe_results as swe


class ScoreTests(unittest.TestCase):
    def setUp(self):
        d=TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.folder=Path(d.name)
        self.image="frozen@sha256:"+"a"*64
        self.groups=swe.required_groups({"fail_to_pass":"['repair','shared']","pass_to_pass":["legacy","shared"]})

    def setup_grade(self, kind, names):
        path=self.folder/kind
        path.mkdir()
        accepted=set(names)&set.union(*self.groups.values())
        full=len(accepted)==3
        files={"reward.txt":str(int(full))+"\n","runtime-paths.txt":"fixture","run-script-stdout.txt":"", "run-script-stderr.txt":"",
               "output.json":json.dumps({"tests":[{"name":n,"status":"PASSED"} for n in names]})}
        for f,body in files.items():
            (path/f).write_text(body)
        (path/"verifier.log").write_text(f"Required tests: 3\nRequired tests that passed: {len(accepted)}\n")
        invocation=dict(kind=kind,task="task",image=self.image,verifier_protocol=swe.CURRENT_VERIFIER,
                        argv=["type=bind,src=/fixture/candidate.patch,dst=/tmp/submission.patch,readonly"])
        (path/"invocation.json").write_text(json.dumps(invocation))
        record=dict(verifier_protocol=swe.CURRENT_VERIFIER,consistent=True,reward=int(full),required=3,passed=len(accepted),
                    exit_code=int(not full),artifacts_sha256={f:hashlib.sha256(b.encode()).hexdigest() for f,b in files.items()})
        if kind!="patch":
            record.update(task="task",image=self.image,control=kind,verified=(full==(kind=="oracle")),reward=str(int(full)))
        (path/"result.json").write_text(json.dumps(record))
        return path

    def test_raw_labels_deduplicated_union_and_baseline_gain(self):
        all_labels=["legacy","shared","repair","unrequired","unrequired"]
        gold=self.setup_grade("oracle",all_labels)
        noop=self.setup_grade("nop",["legacy","shared","irrelevant"])
        patch=self.setup_grade("patch",all_labels)
        _,g,gs=swe.verifier(gold,"task",self.image,"oracle",self.groups)
        _,n,ns=swe.verifier(noop,"task",self.image,"nop",self.groups)
        _,p,ps=swe.verifier(patch,"task",self.image,"patch",self.groups,patch=Path("/fixture/candidate.patch"))
        self.assertEqual((g["passed"],n["passed"],p["passed"],len(ps-ns),len(ns-ps)),(3,2,3,1,0))
        self.assertEqual(gs,ps)
        self.assertEqual(n["passed_by_group"],{"fail_to_pass":1,"pass_to_pass":2})
        with self.assertRaisesRegex(ValueError,"wrong replayed patch"):
            swe.verifier(patch,"task",self.image,"patch",self.groups,patch=Path("/wrong"))

    def test_official_named_observations_preserve_conflicting_and_missing_states(self):
        folder=self.setup_grade("patch",["shared"])
        output=folder/"output.json"
        rows=[{"name":"shared","status":s} for s in ("FAILED","PASSED","PASSED")]
        rows.extend([{"name":"legacy","status":"SKIPPED"},{"name":"legacy"},{"name":"extra","status":"ERROR"}])
        output.write_text(json.dumps({"tests":rows}))
        path=folder/"result.json"
        record=json.loads(path.read_bytes())
        record["artifacts_sha256"]["output.json"]=hashlib.sha256(output.read_bytes()).hexdigest()
        path.write_text(json.dumps(record))
        result=swe.verifier(folder,"task",self.image,"patch",self.groups,patch=Path("/fixture/candidate.patch"))[1]
        self.assertEqual(result["passed"],1)
        self.assertEqual(result["named_observations"],{"parsed_rows":6,"observed":2,"unobserved":1,
                         "by_status":{"PASSED":1,"FAILED":1,"SKIPPED":1},
                         "conflicting_statuses":{"shared":["FAILED","PASSED"]},"missing_status_names":["legacy"]})
        accepted,empty=swe.named_observations([],{"one","two"})
        self.assertEqual((accepted,empty["observed"],empty["unobserved"]),(set(),0,2))
        # The original numeric verdict is still reportable under the older protocol without a named output.
        (folder/"invocation.json").unlink()
        output.unlink()
        for key in ("verifier_protocol","artifacts_sha256","consistent"):
            record.pop(key)
        path.write_text(json.dumps(record))
        legacy=swe.verifier(folder,"task",self.image,"patch",self.groups)[1]
        self.assertIsNone(legacy["named_observations"])
        self.assertEqual(legacy["passed"],1)
        task="repo-"+"a"*40
        cells=[dict(task=task,model=swe.MODELS[0],product=swe.PRODUCTS[0],grade=x) for x in
               (result,legacy,{**result,"passed":0,"required":2,"named_observations":empty})]
        text="\n".join(swe.named_observations_md([{"trials":cells}],swe.PRODUCTS))
        self.assertIn("1 份只列出部分，1 份没有列出任何必验名称，1 份缺少可核的具名观测",text)
        self.assertIn("FAILED 1、PASSED 1、SKIPPED 1 | 1 / 1",text)

    def test_patch_reference_streams_and_checks_digest_length_and_identity(self):
        path=self.folder/"candidate.patch"
        content=b"line\n"*(410*1024)
        path.write_bytes(content)
        expected={"path":str(path),"sha256":hashlib.sha256(content).hexdigest(),"bytes":len(content)}
        with patch.object(Path,"read_bytes",side_effect=AssertionError("whole patch read")):
            self.assertEqual(swe.patch_reference(path,expected),expected)
        for changed in ({"sha256":"0"*64},{"bytes":10},{"path":str(self.folder/"different.patch")}):
            with self.assertRaisesRegex(ValueError,"changed or misbound"):
                swe.patch_reference(path,{**expected,**changed})
        def changed_while_reading(p):
            p.write_bytes(b"changed")
            return expected["sha256"]
        with patch.object(swe,"file_sha256",side_effect=changed_while_reading), self.assertRaisesRegex(ValueError,"during hashing"):
            swe.patch_reference(path,None)

    def test_required_coverage_counts_intersection_and_reused_names_per_task(self):
        groups=swe.required_groups({"fail_to_pass":["repair","shared","repair"],"pass_to_pass":"['shared','legacy','legacy']"})
        self.assertEqual(groups, self.groups)
        one={k:len(names) for k,names in groups.items()}
        one["required_unique"]=len(set.union(*groups.values()))
        tasks=[{"project":"repo","official_tests":one},{"project":"repo","official_tests":one},
               {"project":"other","official_tests":{"fail_to_pass":1,"pass_to_pass":0,"required_unique":1}}]
        coverage=swe.required_label_coverage(tasks)
        self.assertEqual(coverage["total"],dict(tasks=3,tasks_with_targets=3,tasks_without_regressions=1,
                         fail_to_pass=5,pass_to_pass=4,shared=2,required_unique=7))
        self.assertEqual(coverage["by_project"]["repo"]["shared"],2)
        self.assertEqual(coverage["by_project"]["other"]["tasks_without_regressions"],1)
        with self.assertRaisesRegex(ValueError,"inconsistent frozen"):
            swe.required_label_coverage([{"project":"repo","official_tests":{**one,"required_unique":5}}])
        with self.assertRaises(KeyError):
            swe.required_label_coverage([{"project":"repo","official_tests":{"fail_to_pass":1,"required_unique":1}}])

    def test_empty_control_groups_shared_names_and_legacy_totals(self):
        labels={"fail_to_pass":2,"pass_to_pass":2,"required_unique":3}
        grade={"required":3,"passed":2,"passed_by_group":{"fail_to_pass":1,"pass_to_pass":2},
               "named_observations":{"observed":3}}
        task={"official_tests":labels,"controls":{"state":"admitted","nop":grade}}
        self.assertEqual(swe.noop_label_cell(task),"2/3<br>目标 1/2 · 回归 2/2 · 共有 1/1")
        legacy={**task,"controls":{"state":"admitted","nop":{**grade,"passed_by_group":None,"named_observations":None}}}
        self.assertIn("目标 未知/2 · 回归 未知/2 · 共有 未知/1<br>缺具名分组证据",swe.noop_label_cell(legacy))
        invalid={**task,"controls":{"state":"invalid","nop":grade}}
        self.assertIn("金空对照无效",swe.noop_label_cell(invalid))
        pending={**task,"controls":{"state":"pending","nop":None}}
        self.assertEqual(swe.noop_label_cell(pending),"尚无空补丁成绩")
        self.assertEqual(swe.noop_label_cell({**pending,"evidence_issue":"bad"}),"证据待核")
        no_reg={"official_tests":{"fail_to_pass":2,"pass_to_pass":0,"required_unique":2},"controls":{"state":"admitted",
                "nop":{"required":2,"passed":0,"passed_by_group":{"fail_to_pass":0,"pass_to_pass":0},"named_observations":{"observed":0}}}}
        self.assertEqual(swe.noop_label_cell(no_reg),"0/2<br>目标 0/2 · 回归未登记<br>具名 0/2")
        partial={**task,"controls":{"state":"admitted","nop":{**grade,"named_observations":{"observed":2}}}}
        self.assertIn("具名 2/3",swe.noop_label_cell(partial))
        stats=swe.noop_baseline([task,legacy,invalid,pending,no_reg,partial])
        self.assertEqual((stats["admitted"],stats["planned"],stats["group_credit_known"]),(4,6,3))
        self.assertEqual(stats["groups"],{"fail_to_pass":{"passed":2,"registered":6},"pass_to_pass":{"passed":4,"registered":4}})
        self.assertEqual((stats["named_full"],stats["named_empty"],stats["named_partial"]),(1,1,1))
        with self.assertRaisesRegex(ValueError,"union disagree"):
            swe.noop_label_cell({**task,"controls":{"state":"admitted","nop":{**grade,"passed":1}}})

    def test_image_clock_groups_attempts_without_summing_them_or_guessing_missing_times(self):
        def event(method, status, seconds):
            return dict(method=method, status=status, seconds=seconds, evidence={"path":"/evidence"})
        attempts=[event("registry_pull","succeeded",1.0),event("registry_pull","succeeded",2.0),
                  event("registry_pull","timeout",None),event("cache_import","not_ready",0.0005)]
        tasks=[dict(task="repo-"+"a"*40,project="repo",image_clock=dict(events=attempts,issues=[])),
               dict(task="repo-"+"b"*40,project="repo",image_clock=dict(events=[],issues=[]))]
        text="\n".join(swe.image_clock_md(tasks))
        self.assertIn("2 道正式题中，1 道有可核的镜像取得成功时钟，1 道暂缺",text)
        self.assertIn("[1.00](</evidence>)、[2.00](</evidence>)",text)
        self.assertIn("[超时（缺完整时钟）]",text)
        self.assertIn("[未命中（<0.01）]",text)
        self.assertIn("这份快照缺少按题绑定的镜像取得时钟","\n".join(swe.image_clock_md([{}])))

    def test_reject_swapped_sha_inconsistent_counts_and_wrong_control(self):
        p=self.setup_grade("oracle",["legacy","shared"])
        with self.assertRaisesRegex(ValueError,"control identity"):
            swe.verifier(p,"other",self.image,"oracle",self.groups)
        _,g,_=swe.verifier(p,"task",self.image,"oracle",self.groups)
        self.assertFalse(g["full"])
        (p/"run-script-stderr.txt").write_text("changed")
        with self.assertRaisesRegex(ValueError,"hash changed"):
            swe.verifier(p,"task",self.image,"oracle",self.groups)
        (p/"run-script-stderr.txt").write_text("")
        r=json.loads((p/"result.json").read_bytes())
        r["passed"]=1
        (p/"result.json").write_text(json.dumps(r))
        (p/"verifier.log").write_text("Required tests: 3\nRequired tests that passed: 1\n")
        with self.assertRaisesRegex(ValueError,"raw test labels"):
            swe.verifier(p,"task",self.image,"oracle",self.groups)

    def test_timeout_grade_independent_from_delivery_and_missing(self):
        waiting=swe.initial_cell({"status":"missing"},{})
        late={**waiting,"on_time":False,"primary_on_time":False,"actor_status":"agent_timeout","patch":{"sha256":"x","bytes":12},
              "grade":{"full":True},"status":"timeout"}
        result=swe.counts([waiting,late])
        self.assertEqual((result["planned"],result["artifact_full"],result["artifact_graded"]),(2,1,1))
        self.assertEqual((result["on_time_pass"],result["on_time_decided"],result["on_time_unknown"]),(0,1,1))
        self.assertEqual((result["timeout_artifact_full"],result["timeout_with_patch"],result["no_dispatch_evidence"]),(1,1,1))

    def test_timeout_archives_distinguish_empty_missing_and_ungraded_patches(self):
        original = swe.initial_cell({"status":"timeout"}, {})
        nonempty = {**original, "actor_status":"agent_timeout", "patch":{"bytes":7},
                    "grade":{"full":True, "passed":2, "required":2}}
        empty = {**original, "patch":{"bytes":0}, "grade":{"full":False, "passed":1, "required":2}}
        ungraded = {**nonempty, "status":"awaiting_grade", "grade":None}
        result = swe.counts([nonempty, empty, ungraded, original, swe.initial_cell({"status":"missing"}, {})])
        self.assertEqual((result["timeouts"], result["timeout_with_patch"], result["timeout_missing_patch"]), (4, 3, 1))
        self.assertEqual((result["timeout_nonempty_patch"], result["timeout_nonempty_full"],
                          result["timeout_nonempty_graded"]), (2, 1, 1))
        self.assertEqual((result["timeout_empty_patch"], result["timeout_empty_full"], result["timeout_empty_graded"]),
                         (1, 0, 1))
        self.assertEqual(result["timeout_artifact_full"], 1)
        self.assertEqual(swe.compact(empty), "1/2†（零字节）")
        self.assertEqual(swe.compact(nonempty), "2/2†")

    def test_closed_repository_waits_for_sixty_and_keeps_separate_denominators(self):
        tasks = []
        for i in range(10):
            cells = []
            for model in swe.MODELS:
                for product in swe.PRODUCTS:
                    cell = swe.initial_cell(dict(task=f"task-{i}", model=model, product=product, status="passed"), {})
                    cell.update(on_time=True, grade={"full":True})
                    cells.append(cell)
            tasks.append(dict(project="repo", task=f"task-{i}", trials=cells))

        tasks[0]["trials"][0].update(status="unverified", primary_on_time=None)
        tasks[1]["trials"][0].update(status="timeout", primary_on_time=False, on_time=False, actor_status="agent_timeout")
        tasks[2]["trials"][0].update(status="failed", primary_on_time=False, on_time=None, grade={"full":False})
        tasks[3]["trials"][0].update(status="unverified", primary_on_time=None, on_time=None, grade=None)
        pending = tasks[-1]["trials"][-1]
        pending["status"] = "started_unconfirmed"

        def rendered():
            groups = [dict(axis="project", value="repo", model=model, product=product,
                           **swe.counts([c for t in tasks for c in t["trials"]
                                         if (c["model"], c["product"]) == (model, product)]))
                      for model in swe.MODELS for product in swe.PRODUCTS]
            report = dict(tasks=tasks, groups=groups, retained_workspaces={"cells":[{"grade":{"full":True}}]})
            return swe.closed_projects_md(report, ("Kiana", "Codex", "Claude Code"))

        self.assertEqual(rendered(), [])
        pending["status"] = "passed"
        rows = [line for line in rendered() if line.startswith("| repo |")]
        self.assertEqual(len(rows), 6)
        self.assertEqual(rows[0], "| repo | deepseek-v4.1-flash | Kiana | 6 / 8 / 10 | 7 / 8 / 10 | 8 / 9 / 10 |")
        self.assertTrue(all(line.endswith("| 10 / 10 / 10 | 10 / 10 / 10 | 10 / 10 / 10 |") for line in rows[1:]))

    def test_retained_review_tracks_only_later_artifact_and_verifies_raw_v3_labels(self):
        r=swe.retained
        # Synthetic authoritative roots and valid original receipt, with a copy
        # of the real isolated v3 contract. No native CLI or Docker is invoked.
        work=self.folder/"source";work.mkdir()
        matrix=work/"matrix";matrix.mkdir()
        out=self.folder/"review";out.mkdir()
        task=self.folder/r.TASK;(task/"tests").mkdir(parents=True)
        (task/"tests/config.json").write_text(json.dumps({"fail_to_pass":["one","two"],"pass_to_pass":[]}))
        (work/swe.public_verifier.NAME).write_text("{}")
        tr="a"*64
        origin=matrix/tr
        folder=out/tr
        origin.mkdir();folder.mkdir()
        original=origin/"receipt.json"
        original.write_text(json.dumps({"status":"unclassified_error","reason":"interrupted_before_submission","reward":None}))
        original_ref={"path":str(original),"sha256":r.digest(original)}
        patch_file=folder/"retained.patch";patch_file.write_bytes(b"later")
        patch_sha=r.digest(patch_file)
        cells={"kiana":(tr,original_ref["sha256"],patch_sha)}
        manifest={"review_protocol_sha256":swe.RETAINED_REVIEW_SHA,"matrix_sha256":r.MATRIX_SHA,
                  "verifier_registration_sha256":r.REG_SHA,"v3_controls":{},"original":r.ORIGINAL,"cell_ids":[tr],
                  "task":r.TASK,"official_image":r.IMAGE,"matrix":str(matrix),"seed_commit":r.SEED_HEAD}
        (out/"manifest.json").write_text(json.dumps(manifest))
        snap={"trial_id":tr,"product":"kiana","task":r.TASK,"model":swe.MODELS[1],"original":r.ORIGINAL,
              "original_receipt":original_ref,"disposition":"later_retained_workspace","model_attempts_added":0,
              "seed_commit":r.SEED_HEAD,"workspace":str(origin/"actor/workspace"),"retained_patch_sha256":patch_sha,"bytes":5,
              "captured_unix":1}
        (folder/"snapshot.json").write_text(json.dumps(snap))
        formal=swe.trial_id(r.ROOT.name,{"suite":"swe-pro-v2-formal","task":r.TASK,"product":"kiana",
                                        "condition":swe.MODELS[1],"repeat":1})
        row={"trial_id":formal,"task":r.TASK,"product":"kiana","model":swe.MODELS[1],"local_trial_id":tr,
             "artifacts":{"receipt":original_ref}}
        with (patch.object(r,"sources",return_value=(task,{})),patch.object(r,"MATRIX",matrix),
              patch.object(r,"WORK",work),patch.object(r,"CELLS",cells)):
            section=lambda:swe.retained_artifacts([row],out)
            result=section()
            self.assertIs(result["included_in_primary"],False)
            self.assertEqual(result["cells"][0]["state"],"awaiting_official_grade")
            self.assertEqual(result["cells"][0]["patch"]["bytes"],5)
            dest=folder/"official-retained-review";dest.mkdir()
            self.assertEqual(section()["cells"][0]["state"],"awaiting_official_result")
            inv={"trial_id":tr,"kind":"retained_workspace_grade","image":r.IMAGE,"original":r.ORIGINAL,
                 "verifier_registration_sha256":r.REG_SHA,"verifier_protocol":swe.public_verifier.PUBLIC_VERIFIER,
                 "argv":r.controls.verifier_command(task,r.IMAGE,'patch',patch_file,swe.public_verifier.PUBLIC_VERIFIER),
                 "retained_patch_sha256":patch_sha,"snapshot_sha256":r.digest(folder/"snapshot.json"),"timeout_seconds":3000,
                 "model_attempts_added":0}
            for name in swe.public_verifier.RAW:(dest/name).write_text("")
            (dest/'reward.txt').write_text("0")
            (dest/'verifier.log').write_text("Required tests: 2\nRequired tests that passed: 1\n")
            (dest/'output.json').write_text(json.dumps({"tests":[{"name":"one","status":"PASSED"}]}))
            score=r.outcome(dest,task,1,{n:r.digest(dest/n) for n in swe.public_verifier.RAW})
            (dest/'invocation.json').write_text(json.dumps(inv))
            verdict=dict(trial_id=tr,disposition="official_retained_workspace_scored",original=r.ORIGINAL,model_attempts_added=0,
                         verifier_registration_sha256=r.REG_SHA,invocation_sha256=r.digest(dest/'invocation.json'),
                         retained_patch_sha256=patch_sha,snapshot_sha256=r.digest(folder/'snapshot.json'),finished_unix=2,exit_code=1,artifact=score)
            (dest/'result.json').write_text(json.dumps(verdict))
            verified=section()["cells"][0]
            self.assertEqual(verified["state"],"verified")
            self.assertEqual(verified["grade"]["labels"],[{"name":"one","credited":True,"reported_statuses":["PASSED"]},
                                                        {"name":"two","credited":False,"reported_statuses":[]}])
            self.assertIsNone(verified["original_on_time"])
            # Self-consistent hashes still cannot make a different official image valid.
            (dest/'invocation.json').write_text(json.dumps({**inv,"image":"another"}))
            (dest/'result.json').write_text(json.dumps({**verdict,"invocation_sha256":r.digest(dest/'invocation.json')}))
            self.assertEqual(section()["cells"][0]["state"],"evidence_issue")
            (out/"manifest.json").write_text(json.dumps({**manifest,"verifier_registration_sha256":"another"}))
            self.assertIsNone(section()["cells"][0]["patch"])

    def test_live_original_360_if_available(self):
        ledger=swe.REPORTS/"formal-900-live.json"
        if not ledger.is_file() or not swe.SOURCE.is_dir():
            self.skipTest("external frozen ledgers unavailable")
        r=swe.build(ledger,cache_file=swe.REPORTS/"formal-inference-cache.json")
        self.assertEqual((len(r["tasks"]),r["total"]["planned"]),(60,360))
        coverage=r["required_label_coverage"]
        self.assertEqual(coverage["total"],dict(tasks=60,tasks_with_targets=60,tasks_without_regressions=23,
                         fail_to_pass=470,pass_to_pass=4244,shared=0,required_unique=4714))
        self.assertEqual({k:v["tasks_without_regressions"] for k,v in coverage["by_project"].items()},
                         {"NodeBB/NodeBB":1,"element-hq/element-web":0,"flipt-io/flipt":10,"internetarchive/openlibrary":2,
                          "navidrome/navidrome":10,"qutebrowser/qutebrowser":0})
        rendered=swe.md(r)
        self.assertIn("| flipt-io/flipt | 10 | 10 | 10 | 51 | 0 | 0 | 51 |",rendered)
        self.assertIn(f"](<{r['tasks'][0]['frozen_config']['path']}>)",rendered)
        previous={k:v for k,v in r.items() if k!="required_label_coverage"}
        self.assertEqual(swe.md(previous),rendered)
        with self.assertRaisesRegex(ValueError,"reported coverage differs"):
            swe.md({**r,"required_label_coverage":{}})
        node=next(t for t in r["tasks"] if "NodeBB-f083cd55" in t["task"])
        self.assertEqual((node["controls"]["oracle"]["passed"],node["controls"]["nop"]["passed"]),(273,271))
        for c in node["trials"]:
            if c["grade"]:
                self.assertEqual(c["grade"]["newly_passing_vs_noop"],2)
                self.assertEqual(len(c["patch"]["sha256"]),64)
        self.assertEqual(sum(g["planned"] for g in r["groups"] if g["axis"]=="hard51" and g["value"]),18)


if __name__=="__main__":
    unittest.main()
