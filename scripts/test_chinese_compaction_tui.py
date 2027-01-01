#!/usr/bin/env python3
"""32K Chinese-context compaction against an isolated, usage-reporting SSE model."""
import json
import re
import time
import unittest

import test_agent_tui as agent
import test_work_team_tui as work


def estimate(text):
    # The fake provider accounts for Chinese characters separately from ASCII.
    cjk = sum(1 for c in text if "\u3400" <= c <= "\u9fff")
    return int(cjk * 1.25) + (len(text) - cjk + 3) // 4 + 256


def summary_request(request):
    messages = request.get("messages", [])
    return bool(messages) and "Do not call any tools. Output only the structured summary." in json.dumps(messages[-1], ensure_ascii=False)


class ChineseProvider(agent.Model):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        summary = summary_request(request)
        prompt = json.dumps(request.get("messages", []), ensure_ascii=False)
        # Also replay the reviewer's coarser JSON length / 4 server.
        by_json = getattr(self.server, "json_accounting", False)
        input_tokens = len(json.dumps(request["messages"])) // 4 if by_json else estimate(prompt)
        tool = not summary and "TOOL_CHAIN_53" in prompt and not any(
            message.get("role") == "tool" for message in request.get("messages", []))
        if tool:
            # Cross the normal 80% threshold, with enough headroom to read
            # one small file and complete the original tool call.
            input_tokens = 26000
            text = ""
        elif summary:
            # Give the terminal a chance to render its in-progress state.
            time.sleep(.3)
            text = "## Goal\n保留中文会话背景。\n## Progress\n已有多轮讨论。\n## Next Steps\n继续处理用户的新问题。"
        else:
            self.server.turns += 1
            count = 54 if by_json else 120
            # 每段编号不同：一模一样的句子重复十次会被当成模型卡住，回答会被停掉。
            text = "".join(f"这是第{n:03}段中文回复，用于检验压缩。" for n in range(count))
            text += f"\n回合回复{self.server.turns:02}"
        output_tokens = len(json.dumps(text)) // 4 if by_json else estimate(text)
        self.server.usages.append((summary, input_tokens + output_tokens))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        chunk = dict(id="chinese-compact", model="local-test", created=0,
                     object="chat.completion.chunk",
                     choices=[dict(index=0, delta={"role": "assistant", "content": text},
                                   finish_reason="stop")],
                     usage={"prompt_tokens": input_tokens, "completion_tokens": output_tokens,
                            "total_tokens": input_tokens + output_tokens})
        if tool:
            call = {"index": 0, "id": "tool-53", "type": "function", "function": {
                "name": "read", "arguments": json.dumps({"path": "README.md"})}}
            chunk["choices"] = [{"index": 0, "delta": {"role": "assistant", "tool_calls": [call]},
                                  "finish_reason": "tool_calls"}]
        try:
            self.wfile.write(("data: " + json.dumps(chunk, ensure_ascii=False) + "\n\ndata: [DONE]\n\n").encode())
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass


class ChineseCompaction(agent.Terminal):
    def launch_agent(self):
        if self._testMethodName.endswith("project_and_plan"):
            (self.project / "AGENTS.md").write_text("ORIGINAL_INSTRUCTIONS_53\n")
        self.server.RequestHandlerClass = ChineseProvider
        self.server.turns = 0
        self.server.usages = []
        path = self.root / "agent" / "models.json"
        models = json.loads(path.read_text())
        for model in models["providers"]["fixture"]["models"]:
            model["contextWindow"] = 32000
            model["maxTokens"] = 2048 if "json_length_provider" in self._testMethodName else 1024
        path.write_text(json.dumps(models))
        super().launch_agent()

    def expect_startup(self):
        if (self.project / "AGENTS.md").exists():
            self.expect("信任这个文件夹")
            self.press("\x1b[B\r")
        super().expect_startup()

    def exchanges(self, stop):
        sent = []
        for i in range(self.server.turns + 1, self.server.turns + 13):
            message = f"用户原话第{i:02}轮：" + "请保留这一轮中文要求与相关上下文。" * 40
            sent.append(message)
            self.send(message, f"回合回复{i:02}")
            # Drain redraws between turns: the post-turn task runs asynchronously.
            self.output += work.drain_pty(self.master, stop, time.monotonic() + .4)
            if stop():
                break
        return sent

    def wait_output(self, marker):
        if marker.encode() not in self.output:
            self.expect(marker, timeout=25)

    def verify_recent_after_compaction(self, sent):
        self.send("压缩后请继续处理", f"回合回复{self.server.turns + 1:02}")
        normal = [r for r in self.requests if not summary_request(r)]
        self.assertTrue(normal)
        messages = normal[-1]["messages"]
        users = []
        for message in messages:
            if message.get("role") != "user":
                continue
            content = message.get("content", "")
            if isinstance(content, str):
                users.append(content)
            elif isinstance(content, list):
                users.append("".join(part.get("text", "") for part in content if isinstance(part, dict)))
        for text in sent[-3:]:
            self.assertIn(text, users, "recent user message was not preserved verbatim")

    def test_auto_compacts_after_chinese_turn_and_preserves_recent_messages(self):
        sent = self.exchanges(lambda: any(summary for summary, _ in self.server.usages))
        self.assertGreaterEqual(len(sent), 3)
        self.assertTrue(any(summary for summary, _ in self.server.usages),
                        "no automatic summary request before the 32K window filled")
        self.wait_output("正在压缩上下文")
        self.wait_output("已压缩")
        self.assertGreaterEqual(max(usage for summary, usage in self.server.usages if not summary), 25600)
        self.assertLess(max(usage for summary, usage in self.server.usages if not summary), 32000)
        self.verify_recent_after_compaction(sent)
        self.quit()

    def test_json_length_provider_runs_eighteen_turns_without_an_overflow(self):
        self.server.json_accounting = True
        for i in range(1, 19):
            message = f"第{i:02}轮请记住这个要求。" + "核对中文回复。" * 10
            self.send(message, f"回合回复{i:02}")
            self.output += work.drain_pty(self.master, lambda: False, time.monotonic() + .45)
        self.assertEqual(self.server.turns, 18)
        self.assertGreaterEqual(max(n for summary, n in self.server.usages if not summary), 25600)
        self.assertTrue(any(summary for summary, _ in self.server.usages), self.server.usages)
        self.wait_output("已压缩")
        self.assertLess(max(n for summary, n in self.server.usages if not summary), 32000)
        self.assertNotIn("输入超出上下文窗口".encode(), self.output)
        self.quit()

    def test_off_blocks_automatic_compaction_but_manual_compact_works(self):
        self.send("/autocompact off", "自动压缩已关闭")
        sent = self.exchanges(lambda: any(not summary and usage >= 25600
                                          for summary, usage in self.server.usages))
        self.assertTrue(any(not summary and usage >= 25600 for summary, usage in self.server.usages),
                        "fake usage did not reach 80% of the 32K window")
        self.assertFalse(any(summary for summary, _ in self.server.usages))
        self.assertNotIn("正在压缩上下文".encode(), self.output)
        self.send("/compact 请保留中文决策", "正在压缩上下文")
        self.wait_output("已压缩")
        self.assertTrue(any(summary for summary, _ in self.server.usages))
        summary = [r for r in self.requests if summary_request(r)][-1]
        self.assertIn("请保留中文决策", json.dumps(summary, ensure_ascii=False))
        self.verify_recent_after_compaction(sent)
        self.quit()


    def test_no_threshold_cut_in_the_middle_of_a_tool_call(self):
        self.exchanges(lambda: self.server.turns == 2)
        self.send("TOOL_CHAIN_53", "回合回复03")
        self.assertFalse(any(summary_request(r) for r in self.requests))
        final = self.requests[-1]["messages"]
        self.assertTrue(any(m["role"] == "tool" and "LOCAL_READ_RESULT" in str(m) for m in final))
        self.quit()

    def test_repeated_manual_compactions_recalculate_usage_and_offer_a_fresh_session(self):
        self.send("/autocompact off", "自动压缩已关闭")
        for cycle in range(3):
            self.exchanges(lambda: self.server.turns == (cycle + 1) * 4)
            self.send("/compact 保留任务上下文", "正在压缩上下文")
            view = self.expect("已压缩", timeout=20)
            if cycle == 2:
                self.assertIn("建议新开会话", view)
        self.key("\x0f", "保留中文会话背景")
        self.quit()

    def test_limits_toggle_and_save_without_contacting_model(self):
        self.send("/autocompact", "25600 tokens")
        self.send("/autocompact 50%", "16000 tokens")
        self.send("/autocompact 500k", "28800 tokens")
        settings = self.root / "agent" / "settings.json"
        telemetry = json.loads(settings.read_text()).get("telemetry")
        self.send("/settings", "› 模型 · 默认模型")
        # All rows can be visible together. Wait for the selection marker before toggling.
        self.key("\x1b[A", "› 后台测试和编译完成后继续")
        self.key("\x1b[A", "› 命令结束后让模型继续")
        self.key("\x1b[A", "› 隐私 · 匿名使用数据")
        self.key("\x1b[A", "› 上下文 · 自动压缩")
        view = self.key("\x1b[C", "› 上下文 · 自动压缩")
        self.assertRegex(view, r"› 上下文 · 自动压缩\s+已设为默认 · 关闭")
        self.key("\x1b", "描述任务")
        self.send("/autocompact", "自动压缩已关闭")
        self.send("/autocompact on", "自动压缩已开启")
        saved = json.loads(settings.read_text())
        self.assertEqual(saved.get("telemetry"), telemetry)
        cfg = saved["compaction"]
        self.assertTrue(cfg["enabled"])
        self.assertEqual(cfg["trigger"], "500000")
        self.assertFalse(self.requests)
        self.quit()

    def preflight_trace(self, count, offset):
        # The last PTY frame often contains only the retry hint. Recover the budget
        # from the isolated assistant error too, without printing messages or paths.
        requests = self.requests[count:]
        summaries = sum(map(summary_request, requests))
        view = re.sub(r"\x1b\[[?0-9;>]*[A-Za-z~]", "",
                      self.output[offset:].decode(errors="replace"))
        errors = []
        stop = "unknown"
        checkpoints = 0
        session_status = "missing"
        try:
            for path in (self.root / "agent" / "sessions").rglob("*.jsonl"):
                with path.open(encoding="utf-8") as session:
                    session_status = "ok"
                    for line in session:
                        entry = json.loads(line)
                        if not isinstance(entry, dict):
                            continue
                        if entry.get("customType") == "kiana.work.context_checkpoint":
                            checkpoints += 1
                        message = entry.get("message")
                        if isinstance(message, dict) and message.get("role") == "assistant":
                            reason = message.get("stopReason")
                            if reason in ("stop", "error", "length", "aborted", "tokenCapped", "turnCapped"):
                                stop = reason
                            if reason == "error":
                                errors.append(str(message.get("errorMessage", ""))[:2048])
        except (OSError, ValueError):
            session_status = "incomplete"
        text = "".join((view + "\n" + "\n".join(errors)).split())
        budget = dict(re.findall(
            r"(输入估算|系统提示词|工具说明|历史消息|输出安全余量|仅剩|最低需要|还差)([0-9]{1,10})", text))
        markers = [label for label in ("已压缩", "已尝试自动压缩", "仍放不下", "空输入按Enter重试",
                                       "ContextWindowExceeded", "AnswerRoomInsufficient",
                                       "FixedContextTooLarge") if label in text]
        previous = self.server.usages[:count]
        usage = previous[-1][1] if previous else None
        return (f"exit={self.proc.poll()}, previous_usage={usage}, "
                f"summary_requests={summaries}, normal_requests={len(requests) - summaries}, "
                f"session={session_status}, checkpoints={checkpoints}, errors={len(errors)}, last_stop={stop}, "
                f"markers={markers}, budget={budget}")

    def test_preflight_compacts_before_oversized_request_and_keeps_original(self):
        self.send("/autocompact 90%", "28800 tokens")
        self.exchanges(lambda: any(usage >= 20000 for _, usage in self.server.usages))
        self.assertFalse(any(summary for summary, _ in self.server.usages))
        count = len(self.requests)
        reply = f"回合回复{self.server.turns + 1:02}"
        large = "大段补充资料" * 1400
        offset = len(self.output)
        marker = "正在压缩上下文"
        try:
            self.send(large, marker)
            marker = reply
            self.wait_output(reply)
        except AssertionError:
            raise self.failureException(
                f"Missing {marker!r}. {self.preflight_trace(count, offset)}") from None
        self.assertTrue(summary_request(self.requests[count]))
        regular = [r for r in self.requests[count:] if not summary_request(r)]
        self.assertEqual(len(regular), 1)
        self.assertIn(large, json.dumps(regular[-1], ensure_ascii=False))
        self.assertNotIn(b"input exceeds the context window", self.output)
        self.quit()

    def test_manual_summary_reuses_history_and_restores_project_and_plan(self):
        self.send("/autocompact off", "自动压缩已关闭")
        self.send("/plan edit", "编辑计划")
        self.key("ACTIVE_PLAN_53", "ACTIVE_PLAN_53")
        self.key("\x13", "计划已保存")
        sent = self.exchanges(lambda: self.server.turns == 4)
        before = self.requests[-1]
        self.assertIn("ORIGINAL_INSTRUCTIONS_53", json.dumps(before))
        (self.project / "AGENTS.md").write_text("UPDATED_INSTRUCTIONS_53\n")
        self.send("/compact 原样保留计划", "正在压缩上下文")
        self.wait_output("已压缩")
        summary = next(r for r in self.requests if summary_request(r))
        self.assertEqual(summary.get("tools"), before.get("tools"))
        self.assertGreater(len(summary["messages"]), 2)
        self.assertEqual(summary["messages"][:-1], before["messages"][:len(summary["messages"]) - 1])
        self.verify_recent_after_compaction(sent)
        after = json.dumps(self.requests[-1], ensure_ascii=False)
        self.assertIn("UPDATED_INSTRUCTIONS_53", after)
        self.assertIn("ACTIVE_PLAN_53", after)
        self.quit()


if __name__ == "__main__":
    unittest.main()
