#!/usr/bin/env python3
"""Provider login through the real TUI. No user accounts or external requests."""
import json
import os
import sys
import time
import unittest
import urllib.parse

import test_terminal_mouse as mouse
import test_work_team_tui as work


class LoginScreen(mouse.Mouse):
    # Desk.setUp creates a disposable HOME, isolated environment and local stub.
    # All tests use fake credentials. SSH cases allow local callbacks only.
    PROFILE = "private-fake-aws-profile-493"
    SECRET = "private-fake-existing-credential-493"

    def start(self):
        agent = self.root / "agent"
        settings = agent / "settings.json"
        data = json.loads(settings.read_text())
        data["credentials"] = {"store": "file"}
        settings.write_text(json.dumps(data))
        self.auth = agent / "auth.json"
        self.auth.write_text(json.dumps({"fixture-saved": {"type": "api_key", "key": self.SECRET}}))
        self.auth.chmod(0o600)
        # No real AWS configuration, instance metadata, browser or proxy.
        bindir = self.root / "private-bin"
        bindir.mkdir()
        browser = bindir / "xdg-open"
        browser.write_text('#!/bin/sh\ntouch "$HOME/browser-started"\nexit 1\n')
        browser.chmod(0o700)
        self.env_changes = {
            "AWS_PROFILE": self.PROFILE,
            "AWS_CONFIG_FILE": str(self.root / "absent-aws-config"),
            "AWS_SHARED_CREDENTIALS_FILE": str(self.root / "absent-aws-credentials"),
            "AWS_EC2_METADATA_DISABLED": "true",
            "BROWSER": str(browser),
            "PATH": str(bindir) + os.pathsep + self.env["PATH"],
            "HTTP_PROXY": "http://127.0.0.1:1",
            "HTTPS_PROXY": "http://127.0.0.1:1",
            "ALL_PROXY": "http://127.0.0.1:1",
            "NO_PROXY": "127.0.0.1,localhost",
        }
        super().start()
        self.original_auth = self.auth.read_bytes()

    def visible(self):
        return "\n".join(self.rows().values())

    def unchanged(self):
        self.assertEqual(self.auth.read_bytes(), self.original_auth)
        self.assertFalse((self.root / "browser-started").exists())
        self.assertFalse(self.requests)
        self.assertNotIn(self.PROFILE.encode(), self.output)
        self.assertNotIn(self.SECRET.encode(), self.output)

    def select_provider(self, name, expected):
        self.send("/login", "登录渠道")
        self.key(name, name)
        # Typing the exact provider puts it ahead of longer prefix matches.
        self.key("\r", expected)
        return self.visible()

    def cancel(self):
        self.key("\x1b", "描述任务")
        self.unchanged()

    def quit_cleanly(self):
        self.press("\x04")
        code, frames = work.wait_for_pty_exit(self.proc, self.master, 8)
        self.output += frames
        self.assertEqual(code, 0)
        self.unchanged()



class ProviderLogin(LoginScreen):
    def test_aws_profile_is_detected_without_showing_its_value(self):
        self.send("/login", "登录渠道")
        self.key("amazon-bedrock", "已检测到")
        candidates = [line for line in self.rows().values() if "amazon-bedrock" in line]
        self.assertTrue(any("使用 AWS 凭证" in line and "已检测到" in line for line in candidates),
                        self.visible())
        self.cancel()
        self.quit_cleanly()

    def test_openai_offers_chatgpt_and_api_key_without_starting_login(self):
        view = self.select_provider("openai", "用 ChatGPT 登录")
        self.assertIn("API 密钥", view)
        self.cancel()
        self.quit_cleanly()

    def test_openrouter_offers_browser_and_api_key_without_starting_login(self):
        view = self.select_provider("openrouter", "浏览器授权")
        self.assertIn("API 密钥", view)
        self.cancel()
        self.quit_cleanly()

    def test_anthropic_offers_api_key_only(self):
        view = self.select_provider("anthropic", "API 密钥")
        self.assertNotIn("用 ChatGPT 登录", view)
        self.assertNotIn("浏览器授权", view)
        self.cancel()
        self.quit_cleanly()


    def test_local_machine_needs_no_key(self):
        view = self.select_provider("ollama", "无需登录")
        self.assertNotIn("粘贴 API 密钥", view)
        self.cancel()
        self.quit_cleanly()

    def test_offline_authorization_returns_without_starting_a_browser(self):
        self.send("/login openai", "用 ChatGPT 登录")
        self.key("\r", "离线模式")
        self.cancel()
        self.quit_cleanly()


@unittest.skipUnless(os.name == "posix", "PTY required")
class HostedLogin(LoginScreen):
    BAD_CALLBACK = "http://127.0.0.1:1/bad?code=private-should-not-echo&state=wrong"

    def launch_agent(self):
        self.cli[1] = "--no-mcp"
        self.env.pop("KIANA_OFFLINE", None)
        self.env.update(KIANA_SKIP_VERSION_CHECK="1", SSH_CONNECTION="loopback-fixture",
                        KIANA_CLIPBOARD_OSC52="1")
        super().launch_agent()

    def test_ssh_chatgpt_paste_is_masked_and_next_command_works(self):
        self.send("/login openai", "用 ChatGPT 登录")
        self.key("\r", "等待浏览器回调")
        self.assertIn("https://auth.openai.com/", self.visible())
        self.key("c", "已复制")
        self.assertIn(b"\x1b]52;c;", self.output)
        self.key("\x1b[200~" + self.BAD_CALLBACK + "\x1b[201~", "••••")
        self.key("\r", "账号授权未完成")
        self.assertNotIn(b"private-should-not-echo", self.output)
        self.send("/login ollama", "无需登录")
        self.cancel()
        self.quit_cleanly()

    def test_short_terminal_keeps_the_authorization_link_scrollable(self):
        self.send("/login openai", "用 ChatGPT 登录")
        self.key("\r", "等待浏览器回调")
        self.size(8, 60)
        self.expect("https://auth.openai.com/")
        self.key("\x1b[B", "复制链接")
        self.assertNotIn("https://auth.openai.com/", self.visible())
        self.key("\x1b[A", "https://auth.openai.com/")
        self.size(29, 100)
        self.expect("等待浏览器回调")
        self.cancel()
        self.quit_cleanly()

    def test_cancel_openrouter_then_start_another_login(self):
        for _ in range(2):
            self.send("/login openrouter", "浏览器授权")
            self.key("\r", "等待浏览器回调")
            self.assertIn("https://openrouter.ai/auth", self.visible())
            self.cancel()
        self.quit_cleanly()

    def test_click_key_help_copies_public_url_and_preserves_input(self):
        self.send("/login anthropic", "申请密钥")
        self.key("masked", "••••")
        self.point("申请密钥", "已复制 https://platform.claude.com")
        self.assertIn("••••", self.visible())
        self.assertNotIn(b"masked", self.output)
        self.cancel()
        self.quit_cleanly()

    def test_preset_login_cancel_and_failure_restore_the_same_form(self):
        self.send("/model add", "选择服务")
        self.key("\r", "粘贴密钥")
        self.point("用 ChatGPT 登录", "等待浏览器回调")
        self.key("\x1b", "服务地址")
        self.point("用 ChatGPT 登录", "等待浏览器回调")
        self.send(self.BAD_CALLBACK, "账号授权未完成")
        self.assertIn("api.openai.com", self.visible())
        self.assertNotIn(b"private-should-not-echo", self.output)
        self.key("\x1b", "选择服务")
        self.cancel()
        self.quit_cleanly()


@unittest.skipUnless(sys.platform == "linux", "uses a sandboxed xdg-open")
class DesktopLogin(LoginScreen):
    def launch_agent(self):
        self.cli[1] = "--no-mcp"
        self.env.pop("KIANA_OFFLINE", None)
        self.env.update(KIANA_SKIP_VERSION_CHECK="1", DISPLAY=":99")
        self.request = self.root / "browser-request"
        self.browser = self.root / "private-bin" / "xdg-open"
        self.browser.write_text('#!/bin/sh\nprintf "%s" "$1" > "$HOME/browser-request"\n')
        super().launch_agent()

    def test_local_browser_starts_for_first_party_address_without_a_shell(self):
        self.send("/login openai", "用 ChatGPT 登录")
        self.key("\r", "等待浏览器回调")
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and not (self.request.exists() and self.request.stat().st_size):
            time.sleep(0.02)
        parts = urllib.parse.urlsplit(self.request.read_text())
        self.assertEqual((parts.scheme, parts.netloc, parts.path),
                         ("https", "auth.openai.com", "/api/accounts/authorize"))
        query = urllib.parse.parse_qs(parts.query)
        self.assertEqual(query["client_id"], ["dynamic_agent_client"])
        self.assertEqual(query["code_challenge_method"], ["S256"])
        self.assertNotIn("id_token_hint", query)
        callback = urllib.parse.urlsplit(query["redirect_uri"][0])
        self.assertEqual(callback.hostname, "127.0.0.1")
        self.cancel()
        self.quit_cleanly()


if __name__ == "__main__":
    unittest.main()
