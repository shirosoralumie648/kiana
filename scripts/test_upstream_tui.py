#!/usr/bin/env python3
"""Drive the real terminal, list endpoints, credential store and all four adapters."""
import json
from urllib.parse import urlsplit

import test_agent_tui as agent
import test_model_catalog as catalog

ESC, DOWN, UP, RIGHT, SAVE = "\x1b", "\x1b[B", "\x1b[A", "\x1b[C", "\x13"
KEY = "local-not-a-production-key"

class Upstream(catalog.Gateway):
    def do_GET(self):
        self.server.gets.append((self.path, dict(self.headers)))
        if self.server.status != 200:
            self.send_error(self.server.status, KEY)
            return
        item = {"id": "echo", "max_output_tokens": 1024, "type":"chat"}
        if self.server.known:
            item["context_length"] = 46080
        rows = [item, {"id":"vector", "type":"embedding"}]
        body = {"data": rows}
        if "v1beta" in self.path:
            body = {"models": [
                dict(name="models/" + v.pop("id"), **v) for v in rows
            ]}
        self.send_response(200)
        self.send_header("Content-Type","application/json")
        self.end_headers()
        self.wfile.write(json.dumps(body).encode())

    def do_POST(self):
        path = urlsplit(self.path).path
        self.server.auth.append(dict(self.headers))
        if path in ["/v1/chat/completions", "/v1/responses"]:
            return super().do_POST()
        self.server.posts.append(path)
        data = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(data)
        self.send_response(200)
        self.send_header("Content-Type","text/event-stream")
        self.end_headers()
        if path.endswith("/messages"):
            events = [
                dict(type="message_start",message=dict(id="m1",type="message",role="assistant",model="echo",content=[],usage={"input_tokens":3,"output_tokens":0})),
                dict(type="content_block_start",index=0,content_block=dict(type="text",text="")),
                dict(type="content_block_delta",index=0,delta=dict(type="text_delta",text="ANTHROPIC-OK")),
                dict(type="content_block_stop",index=0),
                dict(type="message_delta",delta={"stop_reason":"end_turn"},usage={"output_tokens":3}),
                dict(type="message_stop"),
            ]
            for event in events:
                self.wfile.write(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n".encode())
        else:
            message = dict(role="model",parts=[dict(text="GEMINI-OK")])
            event = dict(candidates=[dict(index=0,content=message,finishReason="STOP")],
                         usageMetadata=dict(promptTokenCount=3,candidatesTokenCount=4,totalTokenCount=7))
            self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())


class Onboarding(agent.Terminal):
    configured = False

    def launch_agent(self):
        self.cli[1] = "--no-mcp"
        self.env["KIANA_SKIP_VERSION_CHECK"] = "1"
        self.env.pop("KIANA_OFFLINE",None)
        self.server.RequestHandlerClass = Upstream
        self.server.gets, self.server.posts, self.server.auth = [], [], []
        self.server.status, self.server.known = 200, True
        self.agent = self.root/"agent"
        (self.agent/"settings.json").write_text('{"credentials":{"store":"file"}}')
        self.file = self.agent/"models.d"/"local.json"
        self.base = f"http://127.0.0.1:{self.server.server_port}"
        super().launch_agent()

    def expect_startup(self):
        self.expect("添加上游")

    def connect(self, protocol=0, secret=KEY, expected="Ctrl+S 保存"):
        self.send("local","服务地址")
        self.send(self.base, "协议")
        self.key(RIGHT*protocol+"\r","无需密钥")
        if secret:
            self.key("\r","凭据存储")
            self.send(secret,"测试连接")
        else:
            self.key(RIGHT+"\r","无需密钥")
        return self.key("\r",expected)

    def save(self):
        self.key(SAVE,"已保存渠道 local")
        text = self.file.read_text()
        self.assertNotIn(KEY,text)
        self.assertNotIn(KEY.encode(),self.output)
        provider = json.loads(text)["providers"]["local"]
        self.assertEqual([m["id"] for m in provider["models"]],["echo"])
        return provider["models"][0]

    def chat(self, expected, path, header=None, listing="v1"):
        self.send("test upstream",expected)
        self.assertEqual(self.server.posts[-1],path)
        url,headers = self.server.gets[0]
        self.assertEqual(url,f"/{listing}/models")
        for obs in [headers,self.server.auth[-1]]:
            values = {k.lower():v for k,v in obs.items()}
            if header:
                self.assertIn(KEY,values.get(header,""))
            else:
                self.assertNotIn("authorization",values)
        self.assertNotIn(KEY.encode(),self.output)
        self.quit()

    def test_openai_no_key_and_first_message(self):
        view = self.connect(secret=None)
        self.assertIn("非对话",view)
        self.assertIn("[ ] vector",view)
        self.assertIn("上游返回",view)
        self.assertEqual(self.save()["contextWindow"],46080)
        self.assertNotIn("local", json.loads((self.agent/"auth.json").read_text()) if (self.agent/"auth.json").exists() else {})
        self.chat("CATALOG-REPLY-1","/v1/chat/completions")

    def test_responses(self):
        self.connect(1)
        self.save()
        self.chat("RESPONSES-OK","/v1/responses","authorization")

    def test_anthropic(self):
        self.connect(2)
        self.save()
        self.chat("ANTHROPIC-OK","/v1/messages","x-api-key")

    def test_google(self):
        self.connect(3)
        self.save()
        self.chat("GEMINI-OK","/v1beta/models/echo:streamGenerateContent","x-goog-api-key","v1beta")

    def test_override_protocol_and_limits(self):
        self.server.known = False
        self.connect()
        self.key(SAVE,"上下文长度未知")
        self.assertFalse(self.file.exists())
        self.key("\r","编辑模型")
        self.send("75000","75000")
        self.key(UP+RIGHT,"openai-responses")
        self.key(ESC,"选择模型")
        model=self.save()
        self.assertEqual(model["contextWindow"],75000)
        self.assertEqual(model["api"],"openai-responses")
        self.send("/model info","75")
        self.chat("RESPONSES-OK","/v1/responses","authorization")

    def test_explicit_budget(self):
        self.server.known=False
        self.connect(secret=None)
        self.key(SAVE,"上下文长度未知")
        self.key(ESC,"选择模型")
        self.assertFalse(self.file.exists())
        self.key(SAVE,"上下文长度未知")
        self.key("y","已保存渠道 local")
        self.assertEqual(json.loads(self.file.read_text())["providers"]["local"]["models"][0]["contextWindow"],8192)
        self.quit()

    def test_probe_failures_are_private_and_recoverable(self):
        self.server.status=401
        # Bare digits can match the random localhost port before a
        # response arrives. The connect-page hint also says 选择模型.
        self.connect(expected="（401/403）")
        self.assertFalse(self.file.exists())
        self.assertNotIn("local", json.loads((self.agent/"auth.json").read_text()) if (self.agent/"auth.json").exists() else {})
        self.server.status=404
        self.key("\r","找不到模型列表（404）")
        self.server.status=200
        self.key("\r","Ctrl+S 保存")
        self.save()
        self.quit()

    def test_existing_file_manual_edit_change_and_delete(self):
        self.connect()
        self.save()
        data = json.loads(self.file.read_text())
        data["providers"]["local"]["models"][0]["contextWindow"] = 73500
        self.file.write_text(json.dumps(data))
        self.send("/model", "添加上游")
        self.key(UP+"\r", "管理已有渠道")
        self.key(UP+"\r", "编辑上游")
        self.key(DOWN*5+"\r", "73500")
        self.key("\r", "编辑模型")
        self.key(DOWN*2+"\r", "Enter 确认")
        self.key("\x15", "Enter 确认")
        self.send("3000", "3000")
        self.key(DOWN+RIGHT+DOWN+"\r", "逗号分隔")
        self.send("off,high","off,high")
        self.key(DOWN+RIGHT+DOWN+"\r", "每百万")
        self.send("1.25,2.5,0,0","1.25")
        self.key(ESC,"选择模型")
        model=self.save()
        self.assertEqual(model["contextWindow"],73500)
        self.assertEqual(model["maxTokens"],3000)
        self.assertTrue(model["reasoning"])
        self.assertEqual(model["thinkingLevelMap"]["high"],"high")
        self.assertIsNone(model["thinkingLevelMap"]["medium"])
        self.assertIn("image",model["input"])
        self.assertEqual(model["cost"]["output"],2.5)
        self.send("/model add","管理已有渠道")
        self.key(UP+"\r","编辑上游")
        self.key(UP+"\r","确认移除")
        self.key("y","尚无可用模型")
        self.assertFalse(self.file.exists())
        auth = self.agent/"auth.json"
        self.assertTrue(not auth.exists() or KEY not in auth.read_text())
        self.key(ESC,"描述任务")
        self.quit()

    def test_concurrent_config_change_is_not_overwritten(self):
        self.connect(secret=None)
        self.save()
        self.send("/model add", "管理已有渠道")
        self.key(UP+"\r","编辑上游")
        self.key(DOWN*4+"\r","选择模型")
        manual=self.file.read_text().replace("46080","88888")
        self.file.write_text(manual)
        self.key(SAVE,"渠道配置已变化")
        self.assertEqual(self.file.read_text(),manual)
        self.key(ESC,"测试连接")
        self.key(ESC,"描述任务")
        self.quit()


class Environment(agent.Terminal):
    configured = False
    env_changes = dict(AWS_ACCESS_KEY_ID="local-aws-id", AWS_SECRET_ACCESS_KEY="local-aws-secret")

    def launch_agent(self):
        (self.root/"agent"/"settings.json").write_text("{}")
        super().launch_agent()

    def test_ambient_provider_source_named_without_value(self):
        self.assertIn("来自环境变量 AWS_ACCESS_KEY_ID".encode(),self.output)
        view=self.send("/status","来自环境变量")
        self.assertIn("AWS_SECRET_ACCESS_KEY",view)
        for value in self.env_changes.values():
            self.assertNotIn(value.encode(),self.output)
        self.quit()

if __name__=="__main__":
    import unittest
    unittest.main()
