from itertools import product
from pathlib import Path
from tempfile import TemporaryDirectory
import json
import subprocess
import sys
import unittest

import compare_formal as cf


def cohort():
    rows = []
    for track, (n,k,conditions) in cf.DESIGN.items():
        for task,model,c,p,r in product(range(n),cf.MODELS,conditions,cf.PRODUCTS,range(1,k+1)):
            rows.append(dict(track=track,task=f"{track}-{task}",model=model,condition=c,product=p,repeat=r,status="missing"))
    return dict(schema_version=1,total=dict(planned=900),trials=rows,read_finished_utc="fixture")


class CompareTests(unittest.TestCase):
    def setUp(self):
        self.report = cohort()

    def set(self, task, cli, condition, values):
        for r in self.report["trials"]:
            if (r["task"],r["model"],r["product"],r["condition"]) == (task,cf.MODELS[0],cli,condition):
                r["status"] = values[r["repeat"]-1]

    def compare(self):
        return cf.compare(self.report, draws=400, seed=712)

    def find(self, result, track, condition, a="kiana", b="codex"):
        source = next(s for s in result["strata"] if (s["track"],s["condition"],s["model"])==(track,condition,cf.MODELS[0]))
        return next(p for p in source["comparisons"] if (p["left"],p["right"])==(a,b))

    def test_incomplete_repeats_excluded_and_third_product_independent(self):
        self.set("switch-0","kiana","serial",["passed","passed","failed"])
        self.set("switch-0","codex","serial",["passed","failed","product_error"])
        self.set("switch-1","kiana","serial",["passed","passed","passed"])
        self.set("switch-1","codex","serial",["passed","failed","infra_error"])
        self.set("switch-2","kiana","serial",["passed","running","failed"])
        self.set("switch-2","codex","serial",["failed","failed","failed"])
        r=self.compare()
        p=self.find(r,"switch","serial")
        self.assertEqual((p["complete_tasks"],p["planned_tasks"],p["included_repeat_pairs"]),(1,12,3))
        self.assertEqual((p["observed_repeat_pairs"],p["planned_repeat_pairs"]),(7,36))
        self.assertEqual(p["task_wins_ties_losses"],dict(wins=1,ties=0,losses=0))
        self.assertAlmostEqual(p["mean_difference"],1/3)
        self.assertIsNone(p["paired_bootstrap_95"])
        self.assertEqual(self.find(r,"switch","serial",b="claude-code")["complete_tasks"],0)
        g=r["all_products"]["codex"]
        self.assertEqual((g["planned"],g["terminal"],g["decidable"],g["passed"]),(300,9,8,2))
        self.assertEqual(g["success_rate_lower_bound"],2/300)
        self.assertIn("passed, passed, failed / passed, failed, product_error", cf.markdown(r))

    def test_task_cluster_averages_and_bootstrap_are_stable(self):
        self.set("engineering-0","kiana","project",["passed"]*3)
        self.set("engineering-0","codex","project",["timeout"]*3)
        self.set("engineering-1","kiana","project",["failed"]*3)
        self.set("engineering-1","codex","project",["passed"]*3)
        p=self.find(self.compare(),"engineering","project")
        self.assertEqual(p["mean_difference"],0)
        self.assertEqual(p["paired_bootstrap_95"],[-1.0,1.0])
        self.assertEqual(p["task_wins_ties_losses"],dict(wins=1,ties=0,losses=1))
        self.report["trials"].reverse()
        self.assertEqual(p,self.find(self.compare(),"engineering","project"))

    def test_three_run_delivery_uses_decidable_tasks_for_each_product_and_condition(self):
        self.set("engineering-0","kiana","project",["passed"]*3)
        self.set("engineering-1","kiana","project",["passed","timeout","passed"])
        self.set("engineering-2","kiana","project",["failed","passed","product_error"])
        self.set("engineering-3","kiana","project",["failed","timeout","budget_exhausted"])
        self.set("engineering-4","kiana","project",["passed","passed","unverified"])
        self.set("engineering-5","kiana","project",["running","infra_error","missing"])
        self.set("engineering-4","codex","project",["passed"]*3)
        self.set("switch-0","kiana","serial",["passed"]*3)
        self.set("switch-0","kiana","switch",["failed"]*3)
        result = self.compare()
        groups = {(s["track"],s["condition"]):s for s in result["strata"] if s["model"]==cf.MODELS[0]}
        engineering = groups["engineering","project"]["repeat_reliability"]
        self.assertEqual(engineering["kiana"], {
            "planned_tasks":6, "decidable_tasks":4, "all_passed_tasks":1, "tasks_by_pass_count":[1,1,1,1],
            "incomplete_tasks":{"engineering-4":["passed","passed","unverified"],
                                "engineering-5":["running","infra_error","missing"]}})
        self.assertEqual(engineering["codex"]["all_passed_tasks"],1)
        self.assertEqual(engineering["codex"]["decidable_tasks"],1)
        self.assertEqual(groups["switch","serial"]["repeat_reliability"]["kiana"]["tasks_by_pass_count"],[0,0,0,1])
        self.assertEqual(groups["switch","switch"]["repeat_reliability"]["kiana"]["tasks_by_pass_count"],[1,0,0,0])
        self.assertNotIn("repeat_reliability",groups["swe","single"])
        self.assertIn("| 1 / 4 / 6 | engineering-4、engineering-5 |",cf.markdown(result))

    def test_difference_in_differences_requires_both_conditions_and_both_products(self):
        self.set("switch-0","kiana","serial",["passed"]*3)
        self.set("switch-0","kiana","switch",["failed"]*3)
        self.set("switch-0","codex","serial",["failed"]*3)
        self.set("switch-0","codex","switch",["passed"]*3)
        self.set("switch-1","kiana","serial",["passed"]*3)
        self.set("switch-1","kiana","switch",["passed"]*3)
        self.set("switch-1","codex","serial",["failed"]*3)
        self.set("switch-1","codex","switch",["passed","passed","unverified"])
        p=self.compare()["switch_penalties"][0]["comparisons"][0]
        self.assertEqual((p["complete_tasks"],p["planned_tasks"],p["mean_difference"]),(1,12,2))
        self.assertEqual(p["observed_repeat_pairs"],5)
        self.assertEqual(p["penalty_directions"],dict(larger_left=1,equal=0,larger_right=0))
        self.assertIsNone(p["paired_bootstrap_95"])

    def test_invalid_matrix_rejected(self):
        self.report["trials"][1]=self.report["trials"][0].copy()
        with self.assertRaisesRegex(ValueError,"duplicate"): self.compare()
        self.report=cohort()
        self.report["trials"].pop()
        with self.assertRaisesRegex(ValueError,"900-cell"): self.compare()
        self.report=cohort()
        self.report["trials"][0]["repeat"]=2
        with self.assertRaisesRegex(ValueError,"repeat"): self.compare()

    def test_full_denominators_and_cli(self):
        with TemporaryDirectory() as tmp:
            base=Path(tmp)
            (base/"in.json").write_text(json.dumps(self.report))
            cmd=[sys.executable,"-B",cf.__file__,"--report",str(base/"in.json"),"--json",str(base/"out.json"),
                 "--markdown",str(base/"out.md"),"--bootstrap-draws","50"]
            subprocess.run(cmd,check=True,capture_output=True)
            r=json.loads((base/"out.json").read_text())
            self.assertEqual(r["planned"],900)
            self.assertEqual(len(r["strata"]),8)
            self.assertEqual([g["planned"] for g in r["all_products"].values()],[300]*3)
            self.assertEqual(len(r["source"]["sha256"]),64)
            self.assertIn("两产品切换损失的差之差",(base/"out.md").read_text())


if __name__=="__main__":
    unittest.main()
