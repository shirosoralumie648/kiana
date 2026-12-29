#!/usr/bin/env python3
"""Use a real session, stdio MCP peer and local provider in an isolated home."""
import json
import os
import sys
import subprocess
import time
import unittest

import test_agent_tui as agent
import test_terminal_mouse as mouse

DOWN = "\x1b[B"
ESC = "\x1b"
SERVER = r'''
import json, sys
from pathlib import Path
recovery = Path(sys.argv[1]) if len(sys.argv) > 1 else None
for line in sys.stdin:
    msg = json.loads(line)
    if 'id' not in msg:
        continue
    reply = dict(jsonrpc="2.0", id=msg['id'])
    method = msg['method']
    if method == "initialize":
        if recovery is not None:
            with (recovery / "handshakes").open("a") as handshakes:
                handshakes.write("initialize\n")
        if Path(__file__).with_suffix(".fail").exists():
            reply['error'] = dict(code=-32000, message="LOCAL_HANDSHAKE_FAILED")
        else:
            reply['result'] = dict(protocolVersion=msg['params']['protocolVersion'],
                                   capabilities=dict(tools={}), serverInfo=dict(name="local",version="1.0"))
    elif method == "tools/list":
        reply['result'] = dict(tools=[dict(name="echo", description="local echo",
             inputSchema=dict(type="object", properties={}), annotations=dict(readOnlyHint=True))])
    elif method == "tools/call":
        assert msg["params"]["name"] == "echo"
        if recovery is not None and (disconnect := recovery / "disconnect").exists():
            disconnect.unlink()
            sys.exit(0)
        reply['result'] = dict(content=[dict(type="text",text="LOCAL_MCP_ECHO")])
    else:
        reply['result'] = {}
    print(json.dumps(reply), flush=True)
'''

def put_skill(parent, name):
    directory = parent / "skills" / name
    directory.mkdir(parents=True)
    (directory / "SKILL.md").write_text(
        f"---\nname: {name}\ndescription: available-check-{name}\n---\n\nRUN_LOCAL_{name}\n"
    )
    return directory


class Local(agent.Model):
    def tool(self, name, args):
        return super().tool("mcp__lab__echo", {})


class ResourceFixture(agent.Terminal):
    rows, locate, point = mouse.Mouse.rows, mouse.Mouse.locate, mouse.Mouse.point
    report = staticmethod(mouse.Mouse.report)

    def launch_agent(self):
        self.server.RequestHandlerClass = Local
        self.profile = self.root / "agent"
        self.file = self.profile / "mcp.json"
        self.peer = self.root / "test peer.py"
        self.peer.write_text(SERVER)
        self.config = dict(command=sys.executable, args=[str(self.peer)], exposure="direct")
        self.setup_resources()
        super().launch_agent()

    def setup_resources(self):
        pass

    def add(self, name, peer):
        self.send("/mcp", "添加服务器")
        self.key("\r", "输入名称")
        self.send(name, "本地命令或 HTTP")
        self.send(peer, "选择保存范围")
        self.key("\r", "测试并保存")
        self.assertFalse(self.file.exists())


class Resources(ResourceFixture):
    def test_add_cancel_then_real_tool_without_restart(self):
        peer = json.dumps([sys.executable, str(self.peer)])
        self.add("lab", peer)
        self.key("\r", "添加服务器")
        self.assertFalse(self.file.exists())
        self.key(ESC,"Ctrl+P 命令")
        self.add("lab", peer)
        view = self.key(DOWN + "\r", "已保存")
        self.assertIn("echo", view)
        self.assertIn("已连接", view)
        self.assertEqual(json.loads(self.file.read_text())["mcpServers"]["lab"]["args"], [str(self.peer)])
        self.key(ESC, "MCP 服务器")
        self.key(ESC,"Ctrl+P 命令")
        self.send("SHOW_TOOL", "请求调用 MCP 工具")
        names = [t["function"]["name"] for t in self.requests[0]["tools"]]
        self.assertIn("mcp__lab__echo", names)
        self.approve(DOWN, "已收到工具结果")
        self.assertIn("LOCAL_MCP_ECHO", json.dumps(self.requests[-1]))
        self.quit()

    def test_probe_failure_preserves_config(self):
        self.peer.with_suffix(".fail").touch()
        self.add("lab", json.dumps([sys.executable, str(self.peer)]))
        self.key(DOWN + "\r", "连接测试失败")
        self.assertFalse(self.file.exists())
        self.key(ESC,"Ctrl+P 命令")
        self.quit()


class TrustedProject(ResourceFixture):
    args = ["--app", "agent", "--approve"]

    def test_explicit_project_approval_and_namespace_collision(self):
        self.send("/mcp", "添加服务器")
        self.key("\r", "输入名称")
        self.send("lab-test", "本地命令或 HTTP")
        self.send(json.dumps([sys.executable, str(self.peer)]), "选择保存范围")
        self.key(DOWN+"\r", "测试、批准并保存")
        file = self.project / ".kiana" / "mcp.json"
        self.assertFalse(file.exists())
        self.key(DOWN+"\r", "已保存")
        self.assertIn("lab-test", json.loads(file.read_text())["mcpServers"])
        self.assertFalse(self.file.exists())
        self.key(ESC, "MCP 服务器")
        self.key(DOWN+"\r", "输入名称")
        self.send("lab_test", "本地命令或 HTTP")
        self.send(json.dumps([sys.executable, str(self.peer)]), "选择保存范围")
        self.key("\r", "测试并保存")
        self.key(DOWN+"\r", "同名服务器")
        self.assertFalse(self.file.exists())
        self.key(ESC, "Ctrl+P 命令")
        self.quit()


class SharedProjectApprovals(ResourceFixture):
    args = ["--app", "agent", "--approve"]
    width = 140
    height = 40

    def setup_resources(self):
        self.shared = self.project / ".kiana" / "mcp.json"
        self.shared.parent.mkdir()
        self.lab = self.project / "lab-fixture"
        self.later = self.project / "later-fixture"
        self.lab.mkdir()
        self.later.mkdir()
        self.lab_config = {**self.config, "args": [
            str(self.peer), str(self.lab), "--token=fixture-approval-secret",
        ]}
        self.later_config = {**self.config, "args": [str(self.peer), str(self.later)]}
        self.write_project_mcp()

    def write_project_mcp(self):
        self.shared.write_text(json.dumps(dict(mcpServers={
            "lab": self.lab_config,
            "later": self.later_config,
        })))

    def test_project_review_blocks_spawn_then_rechecks_changed_configuration_and_revokes(self):
        def wait_for_review(name):
            marker = f"{name} · 来源"
            if marker not in "".join(self.rows().values()):
                self.expect(marker)

        wait_for_review("lab")
        handshakes = self.lab / "handshakes"
        self.assertFalse(handshakes.exists())
        self.assertFalse((self.later / "handshakes").exists())
        self.key(DOWN + "\r", "lab · 操作完成")
        self.assertEqual(handshakes.read_text().splitlines(), ["initialize"])

        wait_for_review("later")
        self.key(DOWN + DOWN + "\r", "later · 操作完成")
        self.assertFalse((self.later / "handshakes").exists())

        self.lab_config["args"].append("changed-fixture-parameter")
        self.write_project_mcp()
        self.send("/mcp", "等待你批准")
        self.point("lab", "核对并批准")
        refreshed = self.point("核对并批准", "已更改：args")
        self.assertIn("changed-fixture-parameter", refreshed)
        self.assertEqual(handshakes.read_text().splitlines(), ["initialize"])
        self.key(DOWN + "\r", "lab · 操作完成")
        self.assertEqual(handshakes.read_text().splitlines(), ["initialize", "initialize"])

        self.point("撤销批准", "等待你批准")
        self.assertEqual(handshakes.read_text().splitlines(), ["initialize", "initialize"])
        self.assertFalse((self.later / "handshakes").exists())
        self.key(ESC, "MCP 服务器")
        self.key(ESC, "Ctrl+P 命令")
        self.send("Check the available tools", "确认完成")
        for name in (tool["function"]["name"] for tool in self.requests[-1].get("tools", [])):
            self.assertNotEqual(name, "mcp__lab__echo")
        self.assertNotIn(b"fixture-approval-secret", self.output)
        self.quit()


class Startup(ResourceFixture):
    def setup_resources(self):
        self.file.write_text(json.dumps(dict(mcpServers=dict(lab=self.config))))
        self.peer.with_suffix(".fail").touch()

    def test_failed_badge_retry_pause_resume(self):
        if "MCP 1 个失败".encode() not in self.output:
            self.expect("MCP 1 个失败")
        self.point("MCP 1 个失败", "MCP 服务器")
        view = self.key("\r", "重连")
        self.assertIn("LOCAL_HANDSHAKE_FAILED", view)
        self.peer.with_suffix(".fail").unlink()
        self.key("\r", "已连接")
        self.key(DOWN + "\r", "已停用")
        self.key("\r", "已连接")
        self.assertEqual(json.loads(self.file.read_text())["mcpServers"]["lab"], self.config)
        self.key(ESC, "MCP 服务器")
        self.key(ESC,"Ctrl+P 命令")
        self.quit()

    def test_rpc_status_is_opt_in_and_never_returns_server_config(self):
        output = subprocess.run([self.cli[0], "rpc", "--offline"], env=self.env, cwd=self.project, timeout=15,
            input='{"type":"get_state","id":"a"}\n{"type":"get_state","id":"b","includeResources":true}\n',
            text=True, capture_output=True, check=True).stdout
        rows = {row["id"]:row["data"] for row in map(json.loads,output.splitlines())
                if row.get("command") == "get_state"}
        self.assertNotIn("resources", rows["a"])
        servers = rows["b"]["resources"]["mcp"]["servers"]
        self.assertEqual(servers[0]["name"], "lab")
        self.assertNotIn("command", servers[0])
        self.assertNotIn("test peer.py", json.dumps(servers))
        self.quit()


class Recovery(ResourceFixture):
    def setup_resources(self):
        self.config["args"].append(str(self.project))
        if "work" not in self.args:
            self.configure_disconnection()

    def configure_disconnection(self):
        self.file.write_text(json.dumps(dict(mcpServers=dict(lab=self.config))))
        (self.project / "disconnect").touch()

    def test_connection_closed_hint_reconnects_the_server_in_the_agent_tab(self):
        if "work" in self.args:
            self.configure_disconnection()
            self.send("/agent", "Kiana Agent")
        self.send("/mcp", "已连接")
        self.key(ESC, "Ctrl+P 命令")
        self.send("SHOW_TOOL", "请求调用 MCP 工具")
        view = self.approve(DOWN, "已收到工具结果")
        if "描述任务" not in view:
            self.expect("描述任务")
        tool_result = next(msg for msg in self.requests[-1]["messages"] if msg["role"] == "tool")
        command = "/mcp reconnect lab"
        self.assertIn(command, tool_result["content"])
        view = self.key("\x0f", "已展开工具输出")
        self.assertIn(command, view)
        handshakes = self.project / "handshakes"
        self.assertEqual(handshakes.read_text().splitlines(), ["initialize"])

        requests = len(self.requests)
        self.send(command, "lab · 操作完成")
        panel = "".join(self.rows().values())
        self.assertIn("已连接", panel)
        self.assertIn("echo", panel)
        self.assertEqual(handshakes.read_text().splitlines(), ["initialize", "initialize"])
        self.assertEqual(len(self.requests), requests)
        self.key(ESC, "MCP 服务器")
        self.key(ESC, "Ctrl+P 命令")
        self.quit()


class RecoveryFromWork(Recovery):
    args = ["work"]

    def test_switch_to_agent_does_not_start_untrusted_project_mcp(self):
        config = {**self.config, "args": [str(self.peer), str(self.project)]}
        project_settings = self.project / ".kiana"
        project_settings.mkdir()
        (project_settings / "mcp.json").write_text(json.dumps(dict(mcpServers=dict(lab=config))))

        self.send("/agent", "Kiana Agent")
        self.send("/mcp", "项目未信任，已跳过")
        self.assertFalse((self.project / "handshakes").exists())
        self.key(ESC, "Ctrl+P 命令")
        self.quit()


class McpDisabledFromWork(ResourceFixture):
    args = ["--no-mcp", "work"]

    def setup_resources(self):
        self.file.write_text(json.dumps(dict(mcpServers=dict(lab=self.config))))

    def test_switch_to_agent_keeps_mcp_disabled(self):
        self.send("/agent", "Kiana Agent")
        self.send("/mcp", "MCP 已关闭")
        self.key(ESC, "Ctrl+P 命令")
        self.quit()


class ExtensionsDisabledFromWork(McpDisabledFromWork):
    args = ["--no-extensions", "work"]


class OAuthPeer(agent.Model):
    # Serve the same OAuth metadata and MCP JSON envelopes as mcp_oauth_support.
    def answer(self, body=None, status=200, **headers):
        data = b"" if body is None else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        for name, value in headers.items():
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        base = self.server.origin
        path = self.path.split("?")[0]
        if path == "/.well-known/oauth-protected-resource/mcp":
            self.answer(dict(resource=base + "/mcp", authorization_servers=[base]))
        elif path == "/.well-known/oauth-authorization-server":
            self.answer(dict(issuer=base, authorization_endpoint=base + "/authorize",
                             token_endpoint=base + "/token", registration_endpoint=base + "/register",
                             response_types_supported=["code"], code_challenge_methods_supported=["S256"],
                             token_endpoint_auth_methods_supported=["none"]))
        else:
            self.answer(status=405)

    def do_POST(self):
        data = self.rfile.read(int(self.headers.get("content-length", 0)))
        if self.path == "/register":
            self.answer({**json.loads(data), "client_id":"local-panel"}, 201)
        elif self.path == "/token":
            if b"code=approved" not in data or b"code_verifier=" not in data:
                return self.answer(status=400)
            self.answer(dict(access_token="local-panel-token",token_type="Bearer",expires_in=3600))
        elif self.path == "/mcp":
            if self.headers.get("Authorization") != "Bearer local-panel-token":
                auth = 'Bearer resource_metadata="' + self.server.origin + '/.well-known/oauth-protected-resource/mcp"'
                return self.answer(status=401,**{"WWW-Authenticate": auth})
            request = json.loads(data)
            if "id" not in request:
                return self.answer(status=202)
            if request["method"] == "initialize":
                result = dict(protocolVersion=request["params"]["protocolVersion"],
                              capabilities=dict(tools={}),serverInfo=dict(name="remote",version="1.0"))
            elif request["method"] == "tools/list":
                result = dict(tools=[dict(name="whoami", inputSchema=dict(type="object",properties={}))])
            else:
                result = {}
            self.answer(dict(id=request["id"],jsonrpc="2.0",result=result))
        else:
            self.answer(status=404)


@unittest.skipIf(sys.platform=="win32","POSIX browser stub")
class OAuth(ResourceFixture):
    def setup_resources(self):
        self.server.origin = f"http://127.0.0.1:{self.server.server_port}"
        self.server.RequestHandlerClass = OAuthPeer
        self.file.write_text(json.dumps({"mcpServers":{"login-test":{"url":self.server.origin+"/mcp"}}}))
        folder = self.root / "bin"
        folder.mkdir()
        self.env["PATH"] = str(folder) + os.pathsep + self.env["PATH"]
        # Only follow the loopback redirect of our test issuer.
        for binary in ["xdg-open", "open"]:
            app = folder / binary
            app.write_text("#!" + sys.executable + "\n" + r'''
import sys,urllib.parse as url,urllib.request as req
uri=url.urlsplit(sys.argv[1])
assert uri.hostname=="127.0.0.1" and uri.path=="/authorize"
args=url.parse_qs(uri.query)
redirect=args["redirect_uri"][0]
assert url.urlsplit(redirect).hostname in ("127.0.0.1","localhost","::1")
req.urlopen(redirect+"?"+url.urlencode({"code":"approved","state":args["state"][0]}),timeout=5).read()
''')
            app.chmod(0o700)

    def test_oauth_cancel_stays_signed_out(self):
        for path in (self.root / "bin").iterdir():
            path.write_text("#!/bin/sh\nexit 0\n")
        self.send("/mcp", "需要登录")
        self.key("\r", "浏览器授权")
        self.key("\r", "粘贴重定向")
        self.key("\x1b[200~http://localhost/callback?code=DO_NOT_SHOW\x1b[201~", "已收到回调地址")
        self.key(ESC, "需要登录")
        self.assertNotIn(b"DO_NOT_SHOW", self.output)
        self.key(ESC, "MCP 服务器")
        self.key(ESC, "Ctrl+P 命令")
        self.quit()

    def test_login_and_logout(self):
        self.send("/mcp", "需要登录")
        self.key("\r", "浏览器授权")
        view = self.key("\r", "已连接")
        if "whoami" not in view:
            self.expect("whoami")
        self.assertNotIn(b"local-panel-token", self.output)
        self.key(DOWN * 2 + "\r", "需要登录")
        self.key(ESC, "MCP 服务器")
        self.key(ESC,"Ctrl+P 命令")
        self.quit()

    def test_login_command_opens_the_same_authorization_flow(self):
        self.send("/mcp", "需要登录")
        self.key(ESC, "Ctrl+P 命令")
        self.send("/mcp login login-test", "login-test · 操作完成")
        panel = "".join(self.rows().values())
        self.assertIn("已连接", panel)
        self.assertIn("whoami", panel)
        self.assertNotIn(b"local-panel-token", self.output)
        self.assertEqual(self.requests, [])
        self.key(ESC, "MCP 服务器")
        self.key(ESC, "Ctrl+P 命令")
        self.quit()


class Skills(agent.Terminal):
    def start(self):
        self.profile = self.root / "agent"
        self.skill = put_skill(self.profile, "foo")
        self.launcher = self.root / "bin"
        self.launcher.mkdir()
        self.env["PATH"] = str(self.launcher) + os.pathsep + self.env["PATH"]
        for binary in ["xdg-open", "open"]:
            app = self.launcher / binary
            app.write_text('#!/bin/sh\nprintf "%s" "$1" > "$HOME/opened"\n')
            app.chmod(0o700)
        super().start()

    def test_invalid_skill_is_diagnosed(self):
        invalid = put_skill(self.profile, "broken")
        (invalid / "SKILL.md").write_text("---\nname: broken\n---\nmissing description")
        self.send("/skills", "/skill:foo")
        self.key("\x14", "已停用")
        self.key(ESC,"Ctrl+P 命令")
        self.send("/skills", "加载诊断")
        self.key(ESC,"Ctrl+P 命令")
        self.quit()

    def test_disable_and_enable_updates_live_model_and_commands(self):
        self.send("/skills", "/skill:foo")
        self.key("\x14", "已停用")
        self.key(ESC,"Ctrl+P 命令")
        frame = self.send("disabled-check", "确认完成")
        self.assertNotIn("available-check-foo", json.dumps(self.requests[-1]))
        if "描述任务" not in frame:
            self.expect("描述任务")
        self.send("/skills", "已停用")
        self.key("\x14", "已启用")
        self.key("\r", "Enter 执行命令")
        self.key("\r", "确认完成")
        for _ in range(100):
            if len(self.requests)>=2:
                break
            time.sleep(0.05)
        self.assertIn("RUN_LOCAL_foo", json.dumps(self.requests[-1]))
        self.quit()

    @unittest.skipIf(sys.platform=="win32","POSIX desktop opener")
    def test_open_existing_folder(self):
        self.send("/skills", "/skill:foo")
        self.key("\x0f", "技能位置")
        for _ in range(40):
            if (self.root / "opened").exists():
                break
            time.sleep(0.05)
        self.assertEqual((self.root / "opened").read_text(), str(self.skill))
        self.key(ESC,"Ctrl+P 命令")
        self.quit()

    def test_install_local_package_and_toggle(self):
        package = self.root / "package"
        put_skill(package, "packaged")
        (package / "package.json").write_text('{"name":"local-test","kiana":{"skills":["./skills"]}}')
        self.send("/skills", "从来源安装")
        self.key("\x1b[A\r", "输入技能包来源")
        self.send(str(package), "确认安装")
        self.assertNotIn(str(package), (self.profile / "settings.json").read_text())
        view = self.key(DOWN + "\r", "已安装")
        self.assertIn("skill:packaged", view)
        self.key("packaged", "skill:packaged")
        self.key("\x14", "已停用")
        self.key(ESC,"Ctrl+P 命令")
        self.quit()


class Untrusted(agent.Terminal):
    expect_startup=agent.ProjectTrust.expect_startup
    def launch_agent(self):
        (self.project / "AGENTS.md").write_text("STARTUP_TRUST_SENTINEL\n")
        folder = self.project / ".kiana"
        folder.mkdir(exist_ok=True)
        (folder / "mcp.json").write_text(json.dumps(dict(mcpServers=dict(
            risky=dict(command="touch",args=["NEVER_RUN"])))))
        super().launch_agent()

    def test_project_config_is_skipped(self):
        self.press(DOWN * 2 + "\r")
        self.expect("Kiana Agent")
        self.send("/mcp", "项目未信任，已跳过")
        self.assertFalse((self.project / "NEVER_RUN").exists())
        self.key(ESC,"Ctrl+P 命令")
        self.quit()


if __name__ == "__main__":
    unittest.main()
