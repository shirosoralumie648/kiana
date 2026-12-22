"""Dated wiki plan labels, ordinary language, and preserved historical pages."""

from datetime import date
from pathlib import Path
import tempfile
import unittest

import check_wiki_status as wiki


class WikiStatusTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.page = self.root / "work.md"
        self.today = date(2026, 5, 31)

    def result(self, source):
        self.page.write_text(source, encoding="utf-8")
        return wiki.report(wiki.scan(self.root), self.today)

    def test_only_a_marked_plan_needs_a_date(self):
        self.page.write_text("在计划中写出说明。\n\n尚未执行的会话\n\n未实现目标\n\n"
                             "~~~md\n**计划中**\n~~~\n\n```text\n计划中\n```\n", encoding="utf-8")
        archive = self.root / "reference/implementation"
        archive.mkdir(parents=True)
        (archive / "old.md").write_text("计划中", encoding="utf-8")
        rows = list(wiki.scan(self.root))
        self.assertEqual(len(rows), 5)
        self.assertEqual(sum(r.example for r in rows), 2)
        self.assertFalse(any(r.planned for r in rows))

    def test_missing_date_cannot_borrow_from_next_item_or_table_row(self):
        report, failed = self.result(
            "- **计划中** 一\n- 二（最后核对 2026-05-26）\n"
            "| 计划中 | 三 |\n| 四 | 最后核对 2026-05-30 |\n"
        )
        self.assertTrue(failed)
        self.assertEqual(report.count("缺少日期"), 2)
        self.assertIn("work.md#3", report)

    def test_thirty_days_is_current_and_thirty_one_is_advisory(self):
        report, failed = self.result(
            "- **计划中** 一\n  最后核对 2026-05-01\n"
            "- 计划中 二（最后核对日期 2026-04-30）\n"
        )
        self.assertFalse(failed)
        self.assertIn("距今 30 天", report)
        self.assertIn("需复核，已过 31 天", report)

    def test_work_in_progress_names_its_issue_and_goes_stale_after_a_week(self):
        report, failed = self.result("## 甲\n\n**在做**（#12，最后核对 2026-05-24）做完能看到乙。\n")
        self.assertFalse(failed)
        self.assertIn("已核对，距今 7 天", report)
        report, failed = self.result("**在做**（#12，最后核对 2026-05-23）\n")
        self.assertFalse(failed)
        self.assertIn("在做，但 8 天没更新", report)
        for source, said in (("**在做**（最后核对 2026-05-30）", "缺少 issue 编号"), ("**在做**（#12）", "缺少日期")):
            report, failed = self.result(source)
            self.assertTrue(failed)
            self.assertIn(said, report)
        self.assertEqual(self.result("现在在做的事\n\n~~~md\n**在做**（#编号）\n~~~\n")[1], False)

    def test_invalid_or_future_date_fails(self):
        for stamp in ("2026-02-30", "2026-06-01", "2026/05/30"):
            with self.subTest(date=stamp):
                report, failed = self.result("计划中 <script>| 最后核对 " + stamp)
                self.assertTrue(failed)
                self.assertNotIn("<script>", report)
                self.assertIn("&#124;", report)


if __name__ == "__main__":
    unittest.main()
