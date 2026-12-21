#!/usr/bin/env python3
"""Real PTY, linked Git worktrees, no external model calls."""
import json
import re
import subprocess
import unittest
from pathlib import Path

import test_agent_tui as agent
import test_terminal_mouse as mouse

ESC = "\x1b"


class Local(agent.Model):
    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(req)
        messages = req["messages"]
        text = "\n".join(m["content"] if isinstance(m.get("content"), str)
                         else json.dumps(m.get("content"), ensure_ascii=False)
                         for m in messages if m["role"] == "user")
        used = any(m["role"] == "tool" for m in messages)
        tools = {item["function"]["name"] for item in req.get("tools", [])}
        if "BAD_WORKER" in text:
            self.send_error(400, "Test worker failed")
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            if "dispatch_project" in tools and "COMPARE_CARD" in text:
                if used:
                    self.chunk({"content": "请核对派工卡"}, "stop")
                else:
                    self.tool("dispatch_project", dict(project="gallery", objective="修复相册",
                        acceptance_criteria=["file:README.md exists"],
                        deliverable="修复补丁", out_of_scope=[]))
            elif "Cross-check the candidates" in text:
                ids = re.findall(r'"agent_id"\s*:\s*"([a-zA-Z0-9-]+)"', text.replace('\\"', '"'))
                response = dict(preferred_agent=ids[0] if ids else None,
                                rationale="独立评审依据 LOCAL_VERDICT", falsified_hypotheses=[])
                self.chunk({"content": json.dumps(response, ensure_ascii=False)}, "stop")
            else:
                index = 1 if "方案 1：" in text else 2
                if used:
                    self.chunk({"content": f"报告 {index} · 已写入 result.txt · 未运行测试"}, "stop")
                else:
                    if "HOLD_WORKERS" in text:
                        self.server.release.wait(30)
                    self.tool("write", dict(path="result.txt", content=f"candidate {index}\n"))
            self.wfile.write(b"data: [DONE]\n\n")
        except (ConnectionResetError, BrokenPipeError):
            pass


class Repository(mouse.Mouse):
    width = 122
    height = 32
    link = False

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.project, env=self.env, text=True).strip()

    def trees(self):
        return [line[9:] for line in self.git("worktree", "list", "--porcelain").splitlines()
                if line.startswith("worktree ")]

    def launch_agent(self):
        self.server.RequestHandlerClass = Local
        self.git("init", "-b", "main")
        self.git("add", "README.md")
        self.git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.org",
                 "commit", "-m", "seed")
        path = self.root / "agent" / "models.json"
        conf = json.loads(path.read_text())
        conf["providers"]["fixture"]["models"][0]["cost"] = dict(input=1, output=1, cacheRead=0, cacheWrite=0)
        path.write_text(json.dumps(conf))
        if self.link:
            subprocess.check_output([*self.cli, "link", "gallery"], env=self.env, cwd=self.project)
        super().launch_agent()

    def review(self, goal="修复相册"):
        self.send(f"/ultra {goal}", "候选草稿")
        self.key("\r", "确认启动比较")
        self.press("y")
        return self.expect("LOCAL_VERDICT", 30)

    def clean(self):
        self.key("c", "确认全部清理")
        self.key("y", "清理完成")
        self.assertEqual(self.trees(), [str(self.project.resolve())])
        self.key("\r", "Kiana Work" if "work" in self.args else "Kiana Agent")
        self.quit()


class Compare(Repository):
    def test_idle_tab_routes_through_preview_and_can_be_rebound(self):
        self.key("\t", "Ultra 开")
        self.send("修复相册", "候选草稿")
        self.assertIn("修复相册", "".join(self.rows().values()))
        self.key(ESC, "Ultra 开")
        self.key("\t", "Ultra 已关闭")
        (self.root / "agent" / "keybindings.json").write_text(
            json.dumps({"app.ultra.toggle": "alt+u"}))
        self.send("/reload", "已重载")
        self.key("\x1bu", "Ultra 开")
        self.key("\x1bu", "Ultra 已关闭")
        self.assertFalse(self.requests)
        self.assertEqual(len(self.trees()), 1)
        self.quit()


    def test_local_edits_and_cancel_are_free(self):
        self.send("/ultra 修复 X", "首轮按满窗口估算")
        self.point("A 增加", "方案 3 详情")
        self.key("a", "方案 4 详情")
        self.key("d", "3 个候选")
        self.key("e", "编辑假设")
        self.key("\x15\x1b[200~局部替换\x1b[201~\r", "编辑证伪条件")
        self.key("\x15\x1b[200~失败率超过基线\x1b[201~\r", "编辑做法")
        self.key("\x15\x1b[200~先跑回归\x1b[201~\r", "局部替换")
        self.key("b", "编辑预算")
        self.key("\x15\x1b[200~1.25\x1b[201~\r", "$1.2500")
        self.key("\r", "确认启动比较")
        self.key(ESC, "候选草稿")
        self.key(ESC, "Kiana Agent")
        self.assertFalse(self.requests)
        self.assertEqual(len(self.trees()), 1)
        self.quit()

    def test_run_select_and_merge_then_cleanup(self):
        self.send("/ultra 修复相册 HOLD_WORKERS", "候选草稿")
        self.key("\r", "确认启动比较")
        self.assertFalse(self.requests)
        self.point("Y 确认", index=-1)
        self.expect("等待模型响应", 20)
        self.assertEqual(len(self.trees()), 3)
        self.server.release.set()
        view = self.expect("LOCAL_VERDICT", 30)
        self.assertIn("评审推荐 · 方案 1", view)
        self.assertIn("未运行测试", view)
        self.assertNotIn("write", [t["function"]["name"] for t in self.requests[-1]["tools"]])
        self.assertFalse((self.project / "result.txt").exists())
        self.point("方案 2", "方案 2 详情")
        self.key("\r", "确认采用方案 2")
        self.key(ESC, "决定卡")
        self.assertFalse((self.project / "result.txt").exists())
        self.key("\r", "确认采用方案 2")
        self.key("y", "已合并到 main")
        self.assertEqual(self.git("show", "HEAD:result.txt"), "candidate 2")
        self.clean()

    def test_cancel_holds_worktrees_and_can_resume_in_same_terminal(self):
        self.send("/ultra HOLD_WORKERS", "候选草稿")
        self.key("\r", "确认启动比较")
        self.key("y", "等待模型响应")
        self.key(ESC, "Kiana Agent")
        self.send("/ultra", "比较进行中")
        self.key("\x03", "候选已停止")
        self.server.release.set()
        self.assertFalse((self.project / "result.txt").exists())
        self.assertEqual(len(self.trees()), 3)
        self.clean()

    def test_recheck_before_adoption_and_cleanup(self):
        self.review()
        files = [Path(p) / "result.txt" for p in self.trees() if p != str(self.project.resolve())]
        path = next(p for p in files if b"candidate 2" in p.read_bytes())
        content = path.read_bytes()
        self.key("2", "方案 2 详情")
        self.key("\r", "确认采用方案")
        path.write_text("user edit")
        self.key("y", "评审后发生变化")
        self.assertFalse((self.project / "result.txt").exists())
        self.key("c", "确认全部清理")
        self.key("y", "评审后被修改")
        self.assertEqual(path.read_text(), "user edit")
        path.write_bytes(content)
        self.clean()

    def test_conflict_leaves_both_sides(self):
        self.review()
        local = self.project / "result.txt"
        local.write_text("my changes")
        self.key("\r", "确认采用方案")
        self.key("y", "合并冲突")
        self.assertEqual(local.read_text(), "my changes")
        self.assertEqual(len(self.trees()), 3)
        self.clean()

    def test_budget_exhaustion_prevents_provider_request(self):
        self.send("/ultra 修复 X", "候选草稿")
        self.key("b", "编辑预算")
        self.key("\x15\x1b[200~0.005\x1b[201~\r", "$0.0050")
        self.key("\r", "确认启动比较")
        self.key("y", "预算不足")
        self.assertFalse(self.requests)
        self.clean()

    def test_no_completed_candidate_stops_before_review(self):
        self.send("/ultra BAD_WORKER", "候选草稿")
        self.key("\r", "确认启动比较")
        self.key("y", "没有候选完成")
        self.assertEqual(len(self.requests), 2)
        self.clean()


class Desk(Repository):
    args = ["work"]

    def test_work_can_target_the_invoking_repository(self):
        self.review()
        self.key("\r", "确认采用方案")
        self.key("y", "已合并到 main")
        self.assertEqual(self.git("show", "HEAD:result.txt"), "candidate 1")
        self.clean()


class LinkedDesk(Repository):
    args = ["work"]
    link = True

    def test_card_uses_registered_project_without_second_dispatch(self):
        self.send("请交给 gallery 核对说明 COMPARE_CARD", "多方案比较")
        count = len(self.requests)
        self.key("u", "候选草稿")
        self.key("\r", "确认启动比较")
        self.assertEqual(len(self.requests), count)
        self.press("y")
        self.expect("LOCAL_VERDICT", 30)
        self.assertNotIn("COMPARE_CARD", json.dumps(self.requests[count:]))
        result = subprocess.check_output([*self.cli, "portfolio", "--json"], cwd=self.project, env=self.env)
        self.assertFalse(json.loads(result)["tickets"])
        self.clean()


if __name__ == "__main__":
    unittest.main()
