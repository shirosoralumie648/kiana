#!/usr/bin/env python3
"""Black-box composer, image paste and terminal-exit checks using a local PTY.

Run with KIANA_TEST_BIN pointing to the newly built executable. No real
clipboard or model service is used; the inherited fixture runs on loopback.
"""
import base64
import json
import os
import unittest

import test_agent_tui as agent
import test_work_team_tui as work

PASTE_START = "\x1b[200~"
PASTE_END = "\x1b[201~"
ESC = "\x1b"
PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg=="
)


class ComposerPaste(agent.Terminal):
    def start(self):
        # The only command discoverable through PATH is this disposable xclip.
        # It records both calls and reads a fixture, never a host clipboard.
        bindir = self.root / "private-bin"
        bindir.mkdir()
        image = self.root / "clipboard.png"
        image.write_bytes(PNG)
        xclip = bindir / "xclip"
        xclip.write_text(
            '#!/bin/sh\n'
            'printf "%s\\n" "$*" >> "$KIANA_TEST_XCLIP_LOG"\n'
            'case "$*" in *TARGETS*) printf "image/png\\n";; '
            '*) exec /bin/cat "$KIANA_TEST_IMAGE";; esac\n'
        )
        xclip.chmod(0o700)
        self.env.update(PATH=str(bindir), DISPLAY=":test", KIANA_TEST_IMAGE=str(image),
                        KIANA_TEST_XCLIP_LOG=str(self.root / "xclip.log"))
        super().start()

    def launch_agent(self):
        settings = self.root / "agent" / "settings.json"
        config = json.loads(settings.read_text())
        if self._testMethodName == "test_exit_transcript_enabled":
            config["ui"] = {"exit_transcript": True}
        settings.write_text(json.dumps(config))
        models = self.root / "agent" / "models.json"
        config = json.loads(models.read_text())
        for model in config["providers"]["fixture"]["models"]:
            model["input"] = ["text", "image"]
        models.write_text(json.dumps(config))
        super().launch_agent()

    def last_user(self):
        self.assertTrue(self.requests, "model did not receive a request")
        messages = [m for m in self.requests[-1]["messages"] if m.get("role") == "user"]
        self.assertTrue(messages)
        return messages[-1]["content"]

    def last_user_text(self):
        content = self.last_user()
        if isinstance(content, str):
            return content
        return "".join(part.get("text", "") for part in content if isinstance(part, dict))

    def paste(self, text, expected):
        return self.key(PASTE_START + text + PASTE_END, expected)

    def send_and_check(self, expected):
        self.key("\r", "确认完成")
        self.assertEqual(self.last_user_text(), expected)

    def test_text_and_cr_in_one_write_sends(self):
        self.key("single-write-sentinel\r", "确认完成")
        self.assertEqual(len(self.requests), 1)
        self.assertEqual(self.last_user_text(), "single-write-sentinel")
        self.quit()

    def test_bracketed_paste_preserves_line_breaks(self):
        text = "first-line\nsecond-line\nthird-line"
        self.paste(text, "third-line")
        self.assertFalse(self.requests)
        self.send_and_check(text)
        self.quit()

    def test_3000_line_fold_sends_original(self):
        text = "\n".join(f"line-{i:04}\toperation=compile status=ok" for i in range(3000))
        view = self.paste(text, "粘贴的文本 #1 · 3000 行")
        self.assertIn("［粘贴的文本 #1 · 3000 行］", view)
        self.assertFalse(self.requests)
        self.send_and_check(text)
        self.quit()

    def test_backspace_deletes_fold_as_one_unit(self):
        text = "\n".join(f"delete-{i:02}" for i in range(21))
        self.paste(text, "粘贴的文本 #1")
        self.key("\x7f", "描述任务")
        self.key("kept-only\r", "确认完成")
        self.assertEqual(self.last_user_text(), "kept-only")
        self.assertNotIn("delete-00", json.dumps(self.requests[-1]))
        self.quit()

    def test_left_then_enter_expands_without_sending(self):
        text = "\n".join(f"expand-{i:02}" for i in range(21))
        self.paste(text, "粘贴的文本 #1")
        self.key("\x1b[D\r", "expand-00")
        self.assertFalse(self.requests)
        self.send_and_check(text)
        self.quit()

    def test_ctrl_v_uses_private_xclip(self):
        self.key("\x16", "已添加剪贴板图片")
        log = (self.root / "xclip.log").read_text()
        self.assertIn("TARGETS", log)
        self.assertIn("image/png", log)
        self.key("clipboard-image\r", "确认完成")
        self.assertIn("data:image/png;base64,", json.dumps(self.last_user()))
        self.quit()

    def test_image_path_yes_attaches(self):
        path = self.project / "pixel.png"
        path.write_bytes(PNG)
        self.paste(str(path), "作为图片附上")
        self.assertFalse(self.requests)
        self.key("y", "图片 1")
        self.key("image-file\r", "确认完成")
        self.assertIn("data:image/png;base64,", json.dumps(self.last_user()))
        self.quit()

    def test_image_path_no_preserves_text(self):
        path = self.project / "pixel.png"
        path.write_bytes(PNG)
        self.paste(str(path), "作为图片附上")
        self.key("n", "pixel.png")
        self.send_and_check(str(path))
        self.assertNotIn("data:image/png;base64,", json.dumps(self.last_user()))
        self.quit()

    def check_exit(self, enabled):
        marker = "EXIT_TRANSCRIPT_UNIQUE"
        self.key(marker + "\r", "确认完成")
        self.press("/quit\r")
        code, tail = work.wait_for_pty_exit(self.proc, self.master, 12)
        self.output += tail
        self.assertEqual(code, 0)
        self.assertIn(b"\x1b[?1049h", self.output)
        self.assertIn(b"\x1b[?1049l", tail)
        restored = tail.split(b"\x1b[?1049l", 1)[1].decode(errors="replace")
        self.assertIn("继续这次会话：kiana -c", restored)
        self.assertEqual(marker in restored, enabled)
        self.assertEqual("本地回复" in restored, enabled)
        self.assertTrue(restored.rstrip().endswith("继续这次会话：kiana -c"))

    def test_exit_transcript_disabled_by_default(self):
        self.check_exit(False)

    def test_exit_transcript_enabled(self):
        self.check_exit(True)


if __name__ == "__main__":
    unittest.main()
