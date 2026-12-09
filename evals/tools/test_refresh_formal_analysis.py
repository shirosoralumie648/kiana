import hashlib
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import refresh_formal_analysis as watcher
from test_compare_formal import cohort


class RefreshTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.args = watcher.arguments(["--report",str(self.root/"source.json"),"--usage-json",str(self.root/"usage.json"),
            "--usage-markdown",str(self.root/"usage.md"),"--paired-json",str(self.root/"paired.json"),
            "--paired-markdown",str(self.root/"paired.md"),"--cache",str(self.root/"cache.json"),
            "--wiretap-root",str(self.root/"wire"),"--bootstrap-draws","8","--interval","1"])
        self.report = cohort()
        self.report["total"]["terminal"] = 0
        for index,row in enumerate(self.report["trials"]):
            row["trial_id"]=f"cell-{index}"
            row["artifacts"] = {}
        self.source()

    def source(self):
        self.args.report.write_text(json.dumps(self.report))

    def assert_publication(self):
        expected = hashlib.sha256(self.args.report.read_bytes()).hexdigest()
        state = json.loads(self.args.state.read_bytes())
        self.assertEqual(state["source"]["ledger_sha256"],expected)
        for key in watcher.REPORT_KEYS:
            path = getattr(self.args,key)
            self.assertEqual(state["outputs"][str(path)],hashlib.sha256(path.read_bytes()).hexdigest())
            self.assertIn(expected,path.read_text())
        self.assertEqual(len(json.loads(self.args.usage_json.read_bytes())["conditional_efficiency"]["strata"]),24)
        self.assertIn("配对效率（事后分析）",self.args.usage_markdown.read_text())

    def test_once_unchanged_and_repair(self):
        self.assertEqual(watcher.refresh(self.args),(False,True))
        self.assert_publication()
        with patch.object(watcher.compare_formal,"compare",side_effect=AssertionError("recomputed")):
            self.assertEqual(watcher.refresh(self.args),(False,False))
        self.args.usage_markdown.unlink()
        self.args.cache.write_text("torn")
        self.assertEqual(watcher.refresh(self.args),(False,True))
        self.assert_publication()

    def test_failure_before_publication_leaves_prior_reports(self):
        watcher.refresh(self.args)
        originals = {k:getattr(self.args,k).read_bytes() for k in (*watcher.REPORT_KEYS,"state")}
        self.report["read_finished_utc"]="later"
        self.source()
        with patch.object(watcher.formal_usage,"build",side_effect=ValueError("evidence unreadable")):
            self.args.once=True
            self.assertEqual(watcher.run(self.args),1)
        for k,original in originals.items():
            self.assertEqual(getattr(self.args,k).read_bytes(),original)
        self.assertEqual(watcher.refresh(self.args),(False,True))
        self.assert_publication()

    def test_restart_after_interrupted_rename(self):
        watcher.refresh(self.args)
        baseline = self.args.state.read_bytes()
        self.report["read_finished_utc"]="next"
        self.source()
        real_replace = watcher.os.replace
        def fail(src,dst):
            if dst == self.args.usage_json:
                raise OSError("temporary IO failure")
            real_replace(src,dst)
        with patch.object(watcher.os,"replace",side_effect=fail):
            with self.assertRaises(OSError): watcher.refresh(self.args)
        self.assertEqual(baseline,self.args.state.read_bytes())
        self.assertEqual(watcher.refresh(self.args),(False,True))
        self.assert_publication()

    def test_daemon_recovers_and_exits_at_900_terminal(self):
        self.args.report.write_text("{")
        called=[]
        def recover(seconds):
            called.append(seconds)
            for row in self.report["trials"]:
                row["status"]="passed"
            self.report["total"]["terminal"]=900
            self.source()
        self.assertEqual(watcher.run(self.args,sleep=recover),0)
        self.assertEqual(called,[1.0])
        self.assertTrue(json.loads(self.args.state.read_bytes())["finished"])
        self.assert_publication()

    def test_bad_terminal_count_and_overlapping_paths_fail_before_writes(self):
        self.report["total"]["terminal"]=900
        self.source()
        with self.assertRaisesRegex(ValueError,"coverage"): watcher.refresh(self.args)
        self.args.paired_json=self.args.report
        with self.assertRaisesRegex(ValueError,"distinct"): watcher.refresh(self.args)
        self.assertFalse(self.args.state.exists())


if __name__ == "__main__":
    unittest.main()
