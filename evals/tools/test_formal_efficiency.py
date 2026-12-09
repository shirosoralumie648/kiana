import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import formal_efficiency as ef
from test_compare_formal import cohort


class EfficiencyTests(unittest.TestCase):
    def setUp(self):
        self.source=cohort()
        for i,row in enumerate(self.source["trials"]):
            row["trial_id"]=f"test-{i}"
        self.usage={"trials":[]}
        self.model=ef.formal_report.MODELS[0]
        self.lookup={(r["task"],r["repeat"],r["condition"],r["product"]):r for r in self.source["trials"] if r["model"]==self.model}

    def cell(self,task,repeat,cli,state="passed",s=None,t=None,m=None,condition="serial",**other):
        row=self.lookup[(task,repeat,condition,cli)]
        row["status"]=state
        self.usage["trials"].append({**row,"native_actor_seconds":s,"logical_tokens_complete":t,"complete_tariff_usd":m,**other})

    def result(self,l="kiana",r="codex",condition="serial"):
        result=ef.analyze(self.source,self.usage,draws=100,seed=20261201)
        return next(s for s in result["strata"] if (s["track"],s["model"],s["condition"],s["left"],s["right"])==
                    ("switch",self.model,condition,l,r))

    def test_task_weighting_zero_and_missing_values_and_paired_source_ids(self):
        for i in (1,2,3):
            self.cell("switch-0",i,"kiana",s=0,t=0,m="0")
            self.cell("switch-0",i,"codex",s=6,t=None if i==3 else 0,m="0.02")
        self.cell("switch-1",1,"kiana",s=12,t=50,m=None,tariff_lower_bound_usd="0.01")
        self.cell("switch-1",1,"codex",s=0,t=10,m="0.21")
        self.cell("switch-1",2,"kiana",s=400,t=500,m="8")
        self.cell("switch-1",2,"codex","timeout",s=1,t=100,m="2")
        p=self.result()
        self.assertEqual((p["joint_success_pairs"],p["planned_repeat_pairs"],p["joint_success_tasks"],p["planned_tasks"]),(4,36,2,12))
        self.assertEqual(p["passed"],{"kiana":5,"codex":4})
        m=p["metrics"]
        self.assertEqual((m["native_actor_seconds"]["mean_difference"],m["native_actor_seconds"]["complete_pairs"]),(3,4))
        self.assertEqual(m["native_actor_seconds"]["paired_bootstrap_95"],[-6.0,12.0])
        self.assertEqual((m["logical_tokens_complete"]["mean_difference"],m["logical_tokens_complete"]["complete_pairs"]),(20,3))
        self.assertEqual((m["complete_tariff_usd"]["mean_difference"],m["complete_tariff_usd"]["independent_tasks"]),(-0.02,1))
        self.assertIsNone(m["complete_tariff_usd"]["paired_bootstrap_95"])
        self.assertIsNotNone(p["joint_success_rows"][0]["left_trial_id"])
        self.source["trials"].reverse()
        self.usage["trials"].reverse()
        self.assertEqual(p,self.result())

    def test_different_product_pairs_conditions_and_wrong_actual_profile(self):
        self.cell("switch-0",1,"kiana",s=1)
        self.cell("switch-0",1,"codex",s=2,trace_profile_issue="request model differs")
        self.cell("switch-1",1,"kiana",s=3)
        self.cell("switch-1",1,"claude-code",s=4)
        self.cell("switch-1",1,"codex",s=500,condition="switch")
        p=self.result()
        self.assertEqual((p["joint_success_pairs"],p["metrics"]["native_actor_seconds"]["complete_pairs"]),(1,0))
        self.assertIsNone(p["metrics"]["native_actor_seconds"]["mean_difference"])
        other=self.result(r="claude-code")
        self.assertEqual((other["joint_success_rows"][0]["task"],other["metrics"]["native_actor_seconds"]["mean_difference"]),("switch-1",-1))
        self.assertEqual(self.result(condition="switch")["joint_success_pairs"],0)

    def test_wrong_duplicate_or_absent_source_measurement_rejected(self):
        self.cell("switch-0",1,"kiana",s=0)
        row=self.usage["trials"][0]
        self.usage["trials"].append(row)
        with self.assertRaisesRegex(ValueError,"duplicate"):
            self.result()
        self.usage["trials"]=[{**row,"trial_id":"another"}]
        with self.assertRaisesRegex(ValueError,"unbound"):
            self.result()
        self.usage["trials"]=[]
        with self.assertRaisesRegex(ValueError,"does not cover"):
            self.result()

    def test_malformed_complete_cost_and_wrong_snapshot_are_rejected(self):
        self.cell("switch-0",1,"kiana",m="NaN")
        self.cell("switch-0",1,"codex",m="0")
        with self.assertRaisesRegex(ValueError,"nonfinite"):
            self.result()
        with TemporaryDirectory() as temp:
            root=Path(temp)
            (root/"ledger").write_text(json.dumps(self.source))
            (root/"usage").write_text(json.dumps({**self.usage,"source_report_sha256":"wrong"}))
            with patch("sys.argv",["formal_efficiency","--report",str(root/"ledger"),"--usage",str(root/"usage"),
                    "--json",str(root/"out"),"--markdown",str(root/"md")]), self.assertRaises(SystemExit):
                ef.main()
            self.assertFalse((root/"out").exists())


if __name__=="__main__":
    unittest.main()
