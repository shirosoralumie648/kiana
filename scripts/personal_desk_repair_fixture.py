#!/usr/bin/python3
"""Scripted provider for test_personal_desk_probe.py. No model runs here.

The probe mounts this file and the test's JSON plan in the two read-only
slots normally occupied by the inference server and its weights.
"""
import http.server
import json
from pathlib import Path
import sys


class RepairFixture(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        self.send_response(200 if self.path == "/health" else 404)
        self.end_headers()
        self.wfile.write(b"{}")

    def do_POST(self):
        if self.path != "/v1/chat/completions":
            self.send_error(404)
            return
        messages = json.loads(self.rfile.read(int(self.headers["Content-Length"])))["messages"]
        step = sum(message["role"] == "tool" for message in messages)
        delta = {"role": "assistant"}
        if "Project PM for this durable Work" in str(messages):
            delta["content"] = json.dumps({"action": "dispatch", "steps": ["读取代码", "修复并运行测试"]})
        elif step < len(self.server.steps):
            name, arguments = self.server.steps[step]
            delta["tool_calls"] = [dict(index=0, id=f"step-{step}", type="function",
                                        function=dict(name=name, arguments=json.dumps(arguments)))]
        else:
            delta["content"] = "代码已修复"
        choice = dict(index=0, delta=delta, finish_reason="stop" if "content" in delta else "tool_calls")
        chunk = dict(id="chatcmpl-test", model="desk-local", object="chat.completion.chunk", created=0,
                     choices=[choice], usage=dict(prompt_tokens=10, completion_tokens=1, total_tokens=11))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        self.wfile.write(f"data: {json.dumps(chunk)}\n\ndata: [DONE]\n\n".encode())


if __name__ == "__main__":
    settings = json.loads(Path("/model.gguf").read_text())
    with http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[sys.argv.index("--port") + 1])),
                                         RepairFixture) as provider:
        provider.steps = settings["steps"]
        provider.serve_forever()
