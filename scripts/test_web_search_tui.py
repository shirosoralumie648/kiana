#!/usr/bin/env python3
"""Inspect the actual model loadout and authorize just one local search."""
import json
import unittest
from urllib.parse import parse_qs

import test_agent_tui as agent


class ModelAndSearch(agent.Model):
    def do_POST(self):
        raw = self.rfile.read(int(self.headers["content-length"]))
        if self.path == "/search":
            self.server.searches.append((parse_qs(raw.decode()), dict(self.headers)))
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps({"results": [
                {"url": "https://docs.example.org/start", "title": "查阅教程", "content": "SEARCH_FOUND"},
                {"url": "https://another.invalid", "title": "FILTERED_OUT"},
            ]}).encode())
            return
        request = json.loads(raw)
        self.server.requests.append(request)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if not self.server.run_search or any(m["role"] == "tool" for m in request["messages"]):
            self.chunk({"content": "检索检查完毕"}, "stop")
        else:
            self.tool("web_search", {"query": "苹果 & <fruit>", "recency": "day",
                                     "allowed_domains": ["example.org"]})
        self.wfile.write(b"data: [DONE]\n\n")


class Search(agent.Terminal):
    args = ["--app", "agent", "--permission-mode", "default"]

    def launch_agent(self):
        self.server.RequestHandlerClass = ModelAndSearch
        self.server.searches = []
        self.server.run_search = self._testMethodName in {"test_permission", "test_declined", "test_offline"}
        if self.server.run_search:
            self.env["KIANA_SEARXNG_URL"] = f"http://127.0.0.1:{self.server.server_port}"
            if self._testMethodName != "test_offline":
                self.cli[1] = "--no-mcp"
                self.env.update(KIANA_OFFLINE="0", HTTP_PROXY="http://127.0.0.1:9",
                                HTTPS_PROXY="http://127.0.0.1:9", NO_PROXY="127.0.0.1")
        if self._testMethodName == "test_settings":
            path = self.root / "agent" / "settings.json"
            data = json.loads(path.read_text())
            data["web"] = {"search": {"braveApiKey": "SEARCH_KEY_SENTINEL"}}
            path.write_text(json.dumps(data))
        if self._testMethodName == "test_env":
            self.env["BRAVE_API_KEY"] = "SEARCH_KEY_SENTINEL"
        if self._testMethodName == "test_invalid":
            self.env.update(BRAVE_API_KEY="SEARCH_KEY_SENTINEL", KIANA_SEARXNG_URL="http://invalid.example")
        super().launch_agent()

    def probe(self, active):
        self.send("查看可用工具", "检索检查完毕")
        exposed = {item["function"]["name"] for item in self.requests[0]["tools"]}
        self.assertIn("web_fetch", exposed)
        self.assertEqual("web_search" in exposed, active)
        self.assertNotIn("SEARCH_KEY_SENTINEL", str(self.requests))
        self.quit()

    def test_empty(self):
        self.probe(False)

    def test_invalid(self):
        self.probe(False)

    def test_env(self):
        self.probe(True)

    def test_settings(self):
        self.probe(True)

    def begin(self):
        self.send("使用搜索工具", "仅允许这一次")
        self.assertIn("web_search", {t["function"]["name"] for t in self.requests[0]["tools"]})
        self.assertFalse(self.server.searches)

    def test_permission(self):
        self.begin()
        self.approve("1", "检索检查完毕")
        (fields, headers), = self.server.searches
        self.assertEqual(fields, {"q": ["苹果 & <fruit>"], "format": ["json"], "time_range": ["day"]})
        self.assertNotIn("authorization", {k.lower() for k in headers})
        returned = str(self.requests[-1]["messages"][-1])
        self.assertIn("SEARCH_FOUND", returned)
        self.assertNotIn("FILTERED_OUT", returned)
        self.quit()

    def test_declined(self):
        self.begin()
        view = self.confirm("本轮已停止")
        if "描述任务" not in view:
            self.expect("描述任务")
        self.assertFalse(self.server.searches)
        self.assertEqual(len(self.requests), 1)
        self.quit()

    def test_offline(self):
        self.begin()
        self.approve("1", "检索检查完毕")
        self.assertFalse(self.server.searches)
        self.assertIn("离线模式", str(self.requests[-1]["messages"][-1]))
        self.quit()


if __name__ == "__main__":
    unittest.main()
