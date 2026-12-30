#!/usr/bin/env python3
"""Kiana 官方 GitHub Action 的契约测试：action.yml、三份示例和 core 的纯函数。

不需要 PyYAML，也不联网：按行和正则检查清单，直接调用 github_action.core 的纯函数。
"""

from __future__ import annotations

import contextlib
import errno
import http.server
import io
import os
import re
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))

from github_action import cli, core, prompts  # noqa: E402

ACTION = ROOT / "action.yml"
EXAMPLES = ROOT / "examples" / "github-action"
OWN_ACTION = "shirosoralumie648/kiana@v0.1.1"
PINNED = re.compile(r"^[^@\s]+@[0-9a-f]{40}$")
USES = re.compile(r"^\s*(?:-\s+)?uses:\s*(\S+)\s*$", re.M)


def block(text: str, name: str) -> str:
    lines = text.splitlines()
    for index, line in enumerate(lines):
        if line == f"{name}:":
            out = []
            for child in lines[index + 1 :]:
                if child and not child.startswith(" "):
                    break
                out.append(child)
            return "\n".join(out)
    raise AssertionError(f"缺少顶层块 {name}:")


def field(section: str, name: str) -> str:
    lines = section.splitlines()
    for index, line in enumerate(lines):
        if line == f"  {name}:":
            out = []
            for child in lines[index + 1 :]:
                if child and not child.startswith("    "):
                    break
                out.append(child)
            return "\n".join(out)
    raise AssertionError(f"缺少字段 {name}:")


def example(name: str) -> str:
    return (EXAMPLES / name).read_text(encoding="utf-8")


class ActionManifestTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.text = ACTION.read_text(encoding="utf-8")
        cls.inputs = block(cls.text, "inputs")
        cls.outputs = block(cls.text, "outputs")

    def test_is_composite_with_required_inputs(self) -> None:
        self.assertIn("using: composite", self.text)
        self.assertIn("required: true", field(self.inputs, "task"))
        self.assertIn("required: true", field(self.inputs, "version"))
        for name in ("max-cost-usd", "max-turns", "max-wall-clock-ms", "release-public-key"):
            self.assertRegex(self.inputs, rf"(?m)^  {re.escape(name)}:$")
        self.assertIn('default: "1"', field(self.inputs, "max-cost-usd"))
        self.assertIn('default: "20"', field(self.inputs, "max-turns"))
        self.assertIn('default: "600000"', field(self.inputs, "max-wall-clock-ms"))

    def test_outputs_point_at_the_run_step(self) -> None:
        for name in ("result", "cost-usd", "stop-reason", "budget-exhausted"):
            self.assertRegex(self.outputs, rf"(?m)^  {re.escape(name)}:$")
            self.assertIn(f"steps.run.outputs.{name}", self.outputs)

    def test_steps_validate_install_and_run(self) -> None:
        self.assertIn("github_action.py", self.text)
        self.assertIn(" validate", self.text)
        self.assertIn(" run", self.text)
        self.assertIn("id: run", self.text)
        self.assertIn("install.sh", self.text)
        self.assertIn("install.ps1", self.text)
        self.assertIn("--no-modify-path", self.text)
        self.assertIn("GITHUB_TOKEN: ${{ github.token }}", self.text)
        for name in ("max-cost-usd", "max-turns", "max-wall-clock-ms"):
            self.assertIn(f"${{{{ inputs.{name} }}}}", self.text)

    def test_does_not_use_pull_request_target(self) -> None:
        self.assertNotIn("pull_request_target", self.text)


class ExampleWorkflowTests(unittest.TestCase):
    def setUp(self) -> None:
        self.texts = {name: example(name) for name in ("review.yml", "diagnose.yml", "fix.yml")}

    def test_three_examples_exist(self) -> None:
        self.assertEqual(sorted(self.texts), ["diagnose.yml", "fix.yml", "review.yml"])

    def test_third_party_actions_are_pinned(self) -> None:
        for name, text in self.texts.items():
            for target in USES.findall(text):
                with self.subTest(example=name, uses=target):
                    self.assertTrue(
                        target == OWN_ACTION or PINNED.fullmatch(target),
                        f"{name}: {target} 没有钉到 40 位提交号",
                    )

    def test_no_continue_on_error_or_shell_fallback(self) -> None:
        for name, text in self.texts.items():
            with self.subTest(example=name):
                self.assertNotIn("continue-on-error", text)
                self.assertNotIn("|| true", text)
                self.assertNotIn("pull_request_target", text)

    def test_explicit_least_privilege_permissions(self) -> None:
        for name, text in self.texts.items():
            with self.subTest(example=name):
                permissions = block(text, "permissions")
                self.assertIn("contents:", permissions)
                self.assertIn("pull-requests: write", permissions)
                self.assertNotRegex(permissions, r"(?m)^\s*(?:workflows|administration):")

    def test_every_example_passes_all_three_budget_inputs(self) -> None:
        for name, text in self.texts.items():
            with self.subTest(example=name):
                for key in ("max-cost-usd:", "max-turns:", "max-wall-clock-ms:"):
                    self.assertIn(key, text)
                self.assertIn("timeout-minutes:", text)

    def test_task_and_trigger_match_the_example(self) -> None:
        self.assertIn("task: review", self.texts["review.yml"])
        self.assertIn("pull_request:", self.texts["review.yml"])
        self.assertIn("task: diagnose", self.texts["diagnose.yml"])
        self.assertIn("workflow_run:", self.texts["diagnose.yml"])
        self.assertIn("task: fix", self.texts["fix.yml"])
        self.assertIn("issue_comment:", self.texts["fix.yml"])
        self.assertIn("draft == false", self.texts["review.yml"])
        self.assertIn("/kiana fix", self.texts["fix.yml"])

    def test_examples_read_the_model_key_from_secrets(self) -> None:
        for name, text in self.texts.items():
            with self.subTest(example=name):
                self.assertIn("${{ secrets.", text)
                self.assertNotRegex(text, r"ANTHROPIC_API_KEY:\s*sk-")

    def test_permissions_are_least_privilege_per_example(self) -> None:
        review = block(self.texts["review.yml"], "permissions")
        self.assertIn("contents: read", review)
        self.assertNotIn("contents: write", review)
        self.assertIn("pull-requests: write", review)
        diagnose = block(self.texts["diagnose.yml"], "permissions")
        self.assertIn("actions: read", diagnose)
        self.assertIn("contents: read", diagnose)
        self.assertIn("issues: write", diagnose)
        fix = block(self.texts["fix.yml"], "permissions")
        self.assertIn("contents: write", fix)
        self.assertIn("pull-requests: write", fix)
        self.assertIn("issues: write", fix)

    def test_version_matches_the_uses_tag(self) -> None:
        for name, text in self.texts.items():
            with self.subTest(example=name):
                self.assertIn("version: v0.1.1", text)
                self.assertIn("shirosoralumie648/kiana@v0.1.1", text)

    def test_fix_checks_permission_before_checkout(self) -> None:
        text = self.texts["fix.yml"]
        permission = text.find("collaborators")
        checkout = text.find("actions/checkout@")
        self.assertGreater(permission, -1)
        self.assertLess(permission, checkout)
        self.assertIn("steps.permission.outputs.allowed == 'true'", text)
        self.assertIn("concurrency:", text)
        self.assertIn("github.event.issue.number", text)

    def test_diagnose_guards_workflow_run_head_repository(self) -> None:
        self.assertIn("head_repository.full_name == github.repository", self.texts["diagnose.yml"])


class CoreTests(unittest.TestCase):
    def test_parse_budget_requires_positive_numbers(self) -> None:
        self.assertEqual(
            core.parse_budget("1", "20", "600000"),
            {"max_cost_usd": 1.0, "max_turns": 20, "max_wall_clock_ms": 600000},
        )
        for bad in ("", "0", "-1", "abc", "nan", "inf"):
            with self.subTest(bad=bad), self.assertRaises(core.InputError):
                core.parse_budget(bad, "20", "600000")
        for bad in ("", "0", "-5", "1.5", "x"):
            with self.subTest(bad=bad), self.assertRaises(core.InputError):
                core.parse_budget("1", bad, "600000")
            with self.subTest(bad=bad), self.assertRaises(core.InputError):
                core.parse_budget("1", "20", bad)

    def test_budget_flags_are_explicit(self) -> None:
        flags = core.budget_flags(core.parse_budget("1", "20", "600000"))
        self.assertEqual(
            flags,
            ["--max-cost-usd", "1", "--max-turns", "20", "--max-wall-clock-ms", "600000"],
        )

    def test_valid_version_rejects_latest_and_empty(self) -> None:
        for good in ("v0.1.1", "v1", "v1.2.3-beta.1"):
            self.assertTrue(core.valid_version(good), good)
        for bad in ("", "latest", "LATEST", "0.1.1", "v", None):
            self.assertFalse(core.valid_version(bad), repr(bad))

    def test_permission_verdict_accepts_write_roles(self) -> None:
        for payload in (
            {"permission": "admin"},
            {"permission": "maintain"},
            {"permission": "write"},
            {"role_name": "write"},
        ):
            self.assertTrue(core.permission_verdict(payload), payload)
        for payload in ({"permission": "read"}, {"permission": "none"}, {}, None, "write"):
            self.assertFalse(core.permission_verdict(payload), payload)

    def test_trusted_association_and_fork(self) -> None:
        for value in ("OWNER", "MEMBER", "COLLABORATOR"):
            self.assertTrue(core.is_trusted_association(value), value)
        self.assertFalse(core.is_trusted_association("CONTRIBUTOR"))
        self.assertFalse(core.is_trusted_association(None))
        pull = {"head": {"repo": {"full_name": "o/r"}}}
        self.assertFalse(core.is_fork_pr(pull, "o/r"))
        self.assertTrue(core.is_fork_pr({"head": {"repo": {"full_name": "x/y"}}}, "o/r"))
        self.assertTrue(core.is_fork_pr(None, "o/r"))

    def test_has_model_key_only_accepts_model_keys(self) -> None:
        self.assertTrue(core.has_model_key({"ANTHROPIC_API_KEY": "x"}))
        self.assertFalse(core.has_model_key({}))
        self.assertFalse(core.has_model_key({"KIANA_API_KEY": "x"}))

    def test_comment_task_reads_the_slash_command(self) -> None:
        self.assertEqual(core.comment_task("/kiana fix"), "fix")
        self.assertEqual(core.comment_task("please\n/kiana review\nthanks"), "review")
        self.assertIsNone(core.comment_task("hello"))
        self.assertIsNone(core.comment_task("/kiana"))
        self.assertIsNone(core.comment_task("/kiana unknown"))
        self.assertIsNone(core.comment_task(None))
        self.assertIsNone(core.comment_task("/kianax fix"))
        self.assertEqual(core.comment_task("/kiana\n/kiana fix"), "fix")
        self.assertEqual(core.comment_task("/kiana unknown\n/kiana fix"), "fix")

    def test_is_bot_comment(self) -> None:
        self.assertTrue(core.is_bot_comment({"user": {"type": "Bot"}}))
        self.assertFalse(core.is_bot_comment({"user": {"type": "User"}}))
        self.assertFalse(core.is_bot_comment(None))

    def test_select_marker_comment_returns_the_first_match(self) -> None:
        comments = [
            {"id": 1, "body": "hi"},
            {"id": 2, "body": core.MARKER + "\nold", "user": {"type": "Bot"}},
            {"id": 3, "body": core.MARKER + "\nnew", "user": {"type": "Bot"}},
        ]
        self.assertEqual(core.select_marker_comment(comments)["id"], 2)
        self.assertIsNone(core.select_marker_comment([{"id": 1, "body": "hi"}]))
        forged = [
            {"id": 4, "body": core.MARKER + "\nfake", "user": {"type": "User"}},
            {"id": 5, "body": core.MARKER + "\nbot", "user": {"type": "Bot"}},
        ]
        self.assertEqual(core.select_marker_comment(forged)["id"], 5)

    def test_select_marker_comment_prefers_github_actions_bot(self) -> None:
        comments = [
            {"id": 1, "body": core.MARKER + "\nother", "user": {"type": "Bot", "login": "dependabot[bot]"}},
            {"id": 2, "body": core.MARKER + "\nours", "user": {"type": "Bot", "login": "github-actions[bot]"}},
        ]
        self.assertEqual(core.select_marker_comment(comments)["id"], 2)

    def test_added_lines_by_file(self) -> None:
        diff = "\n".join(
            [
                "diff --git a/a.py b/a.py",
                "--- a/a.py",
                "+++ b/a.py",
                "@@ -1,2 +1,3 @@",
                " line",
                "+new1",
                "+new2",
                " line2",
            ]
        )
        self.assertEqual(core.added_lines_by_file(diff), {"a.py": {2, 3}})

    def test_added_lines_by_file_handles_plus_plus_content(self) -> None:
        diff = "\n".join(
            [
                "diff --git a/a.c b/a.c",
                "--- a/a.c",
                "+++ b/a.c",
                "@@ -1,2 +1,4 @@",
                " int x;",
                "++i;",
                "++ foo",
                " done;",
            ]
        )
        self.assertEqual(core.added_lines_by_file(diff), {"a.c": {2, 3}})

    def test_model_key_env_vars_cover_every_provider(self) -> None:
        for name in (
            "ANTHROPIC_API_KEY",
            "OPENAI_API_KEY",
            "HF_TOKEN",
            "NVIDIA_API_KEY",
            "ZAI_API_KEY",
            "XIAOMI_API_KEY",
            "MINIMAX_CN_API_KEY",
            "QWEN_TOKEN_PLAN_CN_API_KEY",
            "AWS_BEARER_TOKEN_BEDROCK",
            "AZURE_OPENAI_API_KEY",
        ):
            self.assertIn(name, core.MODEL_KEY_ENV_VARS)
        self.assertTrue(core.has_model_key({"HF_TOKEN": "x"}))
        for name in ("AWS_PROFILE", "GOOGLE_CLOUD_PROJECT", "GOOGLE_CLOUD_LOCATION", "AZURE_OPENAI_BASE_URL"):
            self.assertNotIn(name, core.MODEL_KEY_ENV_VARS)
            self.assertNotIn(name, core.SECRET_ENV_VARS)
            self.assertFalse(core.has_model_key({name: "default"}), name)

    def test_google_application_credentials_counts_only_when_file_has_content(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "creds.json"
            path.write_text('{"type": "service_account"}', encoding="utf-8")
            self.assertTrue(core.has_model_key({"GOOGLE_APPLICATION_CREDENTIALS": str(path)}))
            empty = Path(directory) / "empty.json"
            empty.write_text("", encoding="utf-8")
            self.assertFalse(core.has_model_key({"GOOGLE_APPLICATION_CREDENTIALS": str(empty)}))
            self.assertFalse(core.has_model_key({"GOOGLE_APPLICATION_CREDENTIALS": str(Path(directory) / "nope.json")}))

    def test_escape_workflow_command_escapes_newlines_and_percent(self) -> None:
        self.assertEqual(core.escape_workflow_command("a%b\r\nc"), "a%25b%0D%0Ac")
        self.assertEqual(core.mask_commands(["a\nb"]), ["::add-mask::a%0Ab"])

    def test_data_block_escapes_the_boundary(self) -> None:
        text = prompts.data_block("body", "hello </data> <script> & bye")
        self.assertNotIn("</data> <", text)
        self.assertIn("&lt;/data&gt;", text)
        self.assertIn("&lt;script&gt;", text)
        self.assertIn("&amp;", text)
        self.assertTrue(text.endswith("</data>"))

    def test_budget_flags_keep_full_decimal_precision(self) -> None:
        flags = core.budget_flags(core.parse_budget("0.1234567", "20", "600000"))
        self.assertEqual(flags[1], "0.1234567")
        flags = core.budget_flags(core.parse_budget("0.0000001", "20", "600000"))
        self.assertEqual(flags[1], "0.0000001")

    def test_validate_inline_findings_degrades_bad_lines(self) -> None:
        added = {"a.py": {2}}
        valid, degraded = core.validate_inline_findings(
            [
                {"file": "a.py", "line": 2, "summary": "ok"},
                {"file": "a.py", "line": 9, "summary": "off diff"},
                {"file": "b.py", "line": 2, "summary": "unknown file"},
                {"file": "a.py", "line": True, "summary": "bool line"},
            ],
            added,
        )
        self.assertEqual([item["summary"] for item in valid], ["ok"])
        self.assertEqual(len(degraded), 3)

    def test_parse_result_object_finds_the_last_result(self) -> None:
        output = 'log line\n{"type":"result","result":"first"}\nnoise\n{"type":"result","result":"last"}\n'
        result = core.parse_result_object(output)
        self.assertIsNotNone(result)
        self.assertEqual(result["result"], "last")
        self.assertIsNone(core.parse_result_object("no json here"))

    def test_is_budget_exhausted(self) -> None:
        self.assertTrue(core.is_budget_exhausted({"subtype": "error_budget"}))
        for reason in ("costCapped", "timeCapped", "turnCapped", "tokenCapped"):
            self.assertTrue(core.is_budget_exhausted({"stop_reason": reason}), reason)
        self.assertFalse(core.is_budget_exhausted({"stop_reason": "end_turn"}))
        self.assertFalse(core.is_budget_exhausted({"is_error": True}))
        self.assertFalse(core.is_budget_exhausted(None))

    def test_describe_budget_stop_names_limit_and_used(self) -> None:
        text = core.describe_budget_stop({"budget": {"kind": "cost", "limit": 1, "used": 1}})
        self.assertIn("上限", text)
        self.assertIn("limit=1", text)
        self.assertIn("used=1", text)

    def test_cost_and_result_text(self) -> None:
        self.assertEqual(core.total_cost({"total_cost_usd": 0.5}), 0.5)
        self.assertEqual(core.total_cost({}), 0.0)
        self.assertEqual(core.total_cost(None), 0.0)
        self.assertEqual(core.result_text({"result": " hi "}), "hi")
        self.assertEqual(core.result_text({"structured_output": {"a": 1}}), '{"a": 1}')
        self.assertEqual(core.result_text({}), "")

    def test_extract_findings_and_render(self) -> None:
        findings = core.extract_findings('prefix\n{"findings": [{"file": "a.py", "line": 1, "severity": "high"}]}')
        self.assertEqual(len(findings), 1)
        self.assertIsNone(core.extract_findings("not json"))
        rendered = core.render_findings(findings)
        self.assertIn("`a.py`:1", rendered)
        self.assertIn("high", rendered)

    def test_comment_and_summary_mention_cost_and_what_was_not_done(self) -> None:
        result = {"result": "done", "num_turns": 3, "total_cost_usd": 0.5}
        body = core.build_comment_body("review", result)
        self.assertTrue(body.startswith(core.MARKER))
        self.assertIn("### Kiana · review", body)
        self.assertIn("花费：$0.5000（3 轮）", body)
        self.assertIn("- 没做：无", body)
        summary = core.build_step_summary("review", result)
        self.assertIn("## Kiana GitHub Action · review", summary)
        self.assertIn("做了什么", summary)
        self.assertIn("花费", summary)
        self.assertIn("已跳过", core.build_skip_summary("review", "没有密钥"))
        self.assertIn("运行失败", core.build_failure_body("review", "boom"))

    def test_budget_exhausted_body_says_stopped(self) -> None:
        result = {"result": "", "subtype": "error_budget", "stop_reason": "costCapped"}
        body = core.build_comment_body("review", result)
        self.assertIn("预算耗尽", body)
        self.assertIn("没做", body)

    def test_summary_says_failed_and_budget_stopped(self) -> None:
        result = {"result": "x", "num_turns": 2}
        summary = core.build_step_summary("fix", result, is_error=True)
        self.assertIn("运行失败", summary)
        self.assertNotIn("Kiana 完成了", summary)
        budget = {"result": "", "subtype": "error_budget", "num_turns": 1}
        summary = core.build_step_summary("review", budget)
        self.assertIn("预算耗尽", summary)
        self.assertNotIn("Kiana 完成了", summary)
        summary = core.build_step_summary("fix", result, done=["已创建草稿 PR：https://x"])
        self.assertIn("已创建草稿 PR", summary)
        body = core.build_comment_body("fix", result, done=["已创建草稿 PR：https://x"])
        self.assertIn("已创建草稿 PR", body)
        self.assertNotIn("没做：已创建草稿 PR", body)

    def test_redact_secrets_and_mask_commands(self) -> None:
        self.assertEqual(core.redact_secrets("token abc123", ["abc123"]), "token ***")
        self.assertEqual(core.redact_secrets("nothing", ["", "abc"]), "nothing")
        self.assertEqual(core.mask_commands(["abc", ""]), ["::add-mask::abc"])

    def test_task_flags_keep_read_only_tasks_without_bash(self) -> None:
        for task in ("review", "diagnose"):
            flags = core.task_flags(task)
            self.assertEqual(flags[0], "--tools")
            self.assertEqual(flags[1], "read,grep,find,ls")
            self.assertNotIn("bash", " ".join(flags))
            self.assertIn("read-only", flags)
        with self.assertRaises(ValueError):
            core.task_flags("unknown")

    def test_fix_flags_deny_workflows_and_git(self) -> None:
        flags = core.task_flags("fix")
        self.assertIn("read,grep,find,ls,edit,write", flags)
        self.assertNotIn("bash", " ".join(flags))
        self.assertIn("accept-edits", flags)
        self.assertIn("workspace-write", flags)
        self.assertIn("glob:actions=write:.github/workflows/**", flags)
        self.assertIn("glob:actions=write:.git/**", flags)

    def test_kiana_command_carries_safety_flags_and_budget(self) -> None:
        command = core.kiana_command("review", core.parse_budget("1", "20", "600000"), "审查这个 PR")
        self.assertEqual(command[:6], ["kiana", "-p", "--output-format", "json", "--no-session", "--yes"])
        self.assertIn("--max-cost-usd", command)
        self.assertIn("--max-turns", command)
        self.assertIn("--max-wall-clock-ms", command)
        self.assertEqual(command[-1], "审查这个 PR")


class PromptTests(unittest.TestCase):
    def test_build_prompt_fits_argv_byte_budget_without_splitting_characters(self) -> None:
        context = {
            "repository": "o/r",
            "title": "标题",
            "body": "汉字" * 20000,
            "diff": "<tag>" * 20000,
            "logs": "日志" * 20000,
        }
        prompt = prompts.build_prompt("review", context)
        self.assertLessEqual(len(prompt.encode("utf-8")), prompts.MAX_PROMPT_BYTES)
        self.assertTrue(prompt.encode("utf-8").decode("utf-8"))
        self.assertIn("已截断", prompt)
        self.assertIn("任务：", prompt)
        self.assertTrue(prompt.endswith(prompts.REVIEW_INSTRUCTIONS))

    def test_build_prompt_keeps_small_context_intact(self) -> None:
        prompt = prompts.build_prompt("diagnose", {"title": "T", "logs": "boom"})
        self.assertIn('<data name="title">\nT\n</data>', prompt)
        self.assertIn('<data name="logs">\nboom\n</data>', prompt)
        self.assertNotIn("已截断", prompt)
        self.assertIn(prompts.DIAGNOSE_INSTRUCTIONS, prompt)

    def test_fit_data_block_does_not_cut_multibyte_characters(self) -> None:
        block = prompts._fit_data_block("body", "汉字" * 50000, 500)
        self.assertLessEqual(len(block.encode("utf-8")), 500)
        block.encode("utf-8").decode("utf-8")
        self.assertIn("已截断", block)


class FakeCompleted:
    def __init__(self, returncode: int = 0, stdout: str = "", stderr: str = "") -> None:
        self.returncode = returncode
        self.stdout = stdout
        self.stderr = stderr


class FakeClient:
    """按 handler 回答的假 GitHub 客户端；handler 返回异常实例就抛 GitHubError。"""

    def __init__(self, handler) -> None:
        self.handler = handler
        self.calls: list[tuple[str, str, object]] = []

    def request(
        self, method: str, path: str, *, body: object = None, accept: str = "application/vnd.github+json"
    ) -> object:
        self.calls.append((method, path, body))
        value = self.handler(method, path, body, accept)
        if isinstance(value, Exception):
            raise value
        return value


class CliTests(unittest.TestCase):
    def test_gate_issue_comment_requires_write_permission(self) -> None:
        event = {
            "comment": {"body": "/kiana fix", "user": {"login": "alice", "type": "User"}},
            "issue": {"number": 7},
        }
        allowed = FakeClient(lambda m, p, b, a: {"permission": "write"})
        self.assertIsNone(cli._gate("fix", "issue_comment", event, "o/r", allowed))
        denied = FakeClient(lambda m, p, b, a: {"permission": "read"})
        reason = cli._gate("fix", "issue_comment", event, "o/r", denied)
        self.assertIsNotNone(reason)
        self.assertIn("没有写权限", reason)
        failed = FakeClient(lambda m, p, b, a: cli.GitHubError("boom"))
        self.assertIn("权限失败", cli._gate("fix", "issue_comment", event, "o/r", failed))

    def test_gate_skips_bot_and_mismatched_task_without_api_call(self) -> None:
        bot = {
            "comment": {"body": "/kiana fix", "user": {"login": "kiana", "type": "Bot"}},
            "issue": {"number": 7},
        }
        client = FakeClient(lambda m, p, b, a: {"permission": "admin"})
        self.assertIn("机器人", cli._gate("fix", "issue_comment", bot, "o/r", client))
        self.assertEqual(client.calls, [])
        mismatch = {
            "comment": {"body": "/kiana review", "user": {"login": "alice", "type": "User"}},
            "issue": {"number": 7},
        }
        self.assertIn("不符", cli._gate("fix", "issue_comment", mismatch, "o/r", client))

    def test_build_context_issue_comment_pr_fetches_failed_logs(self) -> None:
        def handler(method, path, body, accept):
            if path == "/repos/o/r/pulls/7" and accept.endswith("vnd.github.v3.diff"):
                return "diff --git a/a.py b/a.py\n"
            if path == "/repos/o/r/pulls/7":
                return {"head": {"sha": "abc123"}}
            if path.startswith("/repos/o/r/issues/7/comments"):
                return [{"user": {"login": "bob"}, "body": "hi"}]
            if path.startswith("/repos/o/r/actions/runs?head_sha=abc123"):
                return {"workflow_runs": [{"id": 99, "conclusion": "failure"}]}
            if path.startswith("/repos/o/r/actions/runs/99/jobs"):
                return {"jobs": [{"id": 5, "name": "ci", "conclusion": "failure"}]}
            if path == "/repos/o/r/actions/jobs/5/logs":
                return "pytest failed"
            raise AssertionError(path)

        event = {
            "issue": {"number": 7, "title": "T", "body": "B", "pull_request": {"url": "x"}},
            "comment": {"body": "/kiana diagnose", "user": {"login": "alice"}},
        }
        context = cli._build_context("issue_comment", event, FakeClient(handler), "o/r", 7, "diagnose")
        self.assertIn("pytest failed", context.get("logs", ""))
        self.assertEqual(context.get("title"), "T")
        self.assertIn("/kiana diagnose", context.get("comments", ""))

    def test_build_context_only_fetches_failed_logs_for_diagnose(self) -> None:
        def handler(method, path, body, accept):
            if path == "/repos/o/r/pulls/7" and accept.endswith("vnd.github.v3.diff"):
                return "diff --git a/a.py b/a.py\n"
            if path == "/repos/o/r/pulls/7":
                return {"head": {"sha": "abc123"}}
            if path.startswith("/repos/o/r/issues/7/comments"):
                return []
            raise AssertionError(path)

        event = {
            "issue": {"number": 7, "title": "T", "body": "B", "pull_request": {"url": "x"}},
            "comment": {"body": "/kiana review", "user": {"login": "alice"}},
        }
        context = cli._build_context("issue_comment", event, FakeClient(handler), "o/r", 7, "review")
        self.assertNotIn("logs", context)

    def test_upsert_comment_walks_all_pages_and_patches_bot_marker(self) -> None:
        page1 = [{"id": i, "body": "chat", "user": {"type": "User"}} for i in range(100)]
        page2 = [{"id": 1000, "body": core.MARKER + "\nold", "user": {"type": "Bot"}}]

        def handler(method, path, body, accept):
            if method == "GET":
                if path.endswith("&page=1"):
                    return page1
                if path.endswith("&page=2"):
                    return page2
                return []
            if method == "PATCH":
                return {"id": 1000}
            raise AssertionError((method, path))

        client = FakeClient(handler)
        cli._upsert_comment(client, "o/r", 7, "new body")
        self.assertIn(("PATCH", "/repos/o/r/issues/comments/1000", {"body": "new body"}), client.calls)

    def test_publish_fix_uses_header_auth_and_run_branch(self) -> None:
        env = {"GITHUB_TOKEN": "tok-secret", "GITHUB_SERVER_URL": "https://github.com", "GITHUB_RUN_ID": "42"}
        calls = []

        def fake_run(args, **kwargs):
            calls.append((list(args), dict(kwargs)))
            return FakeCompleted(0, "", "")

        client = FakeClient(lambda m, p, b, a: {"html_url": "https://github.com/o/r/pull/1"})
        with (
            mock.patch.object(cli, "_changed_files", return_value=["a.py"]),
            mock.patch.object(cli.subprocess, "run", side_effect=fake_run),
            mock.patch.object(cli, "GitHub", return_value=client),
        ):
            url, note, failed = cli._publish_fix(env, "o/r", 7, {"repository": {"default_branch": "main"}}, "说明")
        self.assertEqual(url, "https://github.com/o/r/pull/1")
        self.assertFalse(failed)
        push = [item for item in calls if item[0][:2] == ["git", "push"]][0]
        self.assertNotIn("tok-secret", " ".join(push[0]))
        self.assertIn("kiana/fix-7-42", " ".join(push[0]))
        self.assertEqual(push[1]["env"]["GIT_CONFIG_KEY_0"], "http.extraheader")
        self.assertIn("Authorization: basic ", push[1]["env"]["GIT_CONFIG_VALUE_0"])
        post = [call for call in client.calls if call[0] == "POST"][0]
        self.assertEqual(post[2]["head"], "kiana/fix-7-42")
        self.assertTrue(post[2]["draft"])

    def test_publish_fix_refuses_workflow_changes(self) -> None:
        with mock.patch.object(cli, "_changed_files", return_value=[".github/workflows/ci.yml"]):
            url, note, failed = cli._publish_fix({"GITHUB_TOKEN": "t"}, "o/r", 7, {}, "")
        self.assertIsNone(url)
        self.assertTrue(failed)
        self.assertIn("workflows", note)

    def test_publish_fix_skips_when_nothing_changed(self) -> None:
        with mock.patch.object(cli, "_changed_files", return_value=[]):
            url, note, failed = cli._publish_fix({}, "o/r", 7, {}, "")
        self.assertIsNone(url)
        self.assertFalse(failed)

    def test_publish_fix_redacts_token_from_push_error(self) -> None:
        env = {"GITHUB_TOKEN": "tok-secret", "GITHUB_SERVER_URL": "https://github.com"}

        def fake_run(args, **kwargs):
            if args[:2] == ["git", "push"]:
                return FakeCompleted(1, "", "fatal: could not read Password for https://tok-secret@github.com")
            return FakeCompleted(0, "", "")

        with (
            mock.patch.object(cli, "_changed_files", return_value=["a.py"]),
            mock.patch.object(cli.subprocess, "run", side_effect=fake_run),
        ):
            url, note, failed = cli._publish_fix(env, "o/r", 7, {}, "")
        self.assertTrue(failed)
        self.assertNotIn("tok-secret", note)
        self.assertIn("***", note)

    def test_child_env_drops_github_token_but_keeps_model_keys(self) -> None:
        env = {
            "PATH": "/usr/bin",
            "GITHUB_TOKEN": "ghs-secret",
            "GITHUB_EVENT_NAME": "issue_comment",
            "ANTHROPIC_API_KEY": "sk-abc",
            "GOOGLE_APPLICATION_CREDENTIALS": "/gcp.json",
            "AWS_REGION": "us-east-1",
            "HTTPS_PROXY": "http://proxy:8080",
            "USERPROFILE": "C:\\Users\\ci",
            "KIANA_ACTION_TASK": "review",
        }
        child = cli._child_env(env)
        self.assertNotIn("GITHUB_TOKEN", child)
        self.assertNotIn("GITHUB_EVENT_NAME", child)
        self.assertEqual(child["PATH"], "/usr/bin")
        self.assertEqual(child["ANTHROPIC_API_KEY"], "sk-abc")
        self.assertEqual(child["GOOGLE_APPLICATION_CREDENTIALS"], "/gcp.json")
        self.assertEqual(child["AWS_REGION"], "us-east-1")
        self.assertEqual(child["HTTPS_PROXY"], "http://proxy:8080")
        self.assertEqual(child["USERPROFILE"], "C:\\Users\\ci")
        self.assertEqual(child["KIANA_ACTION_TASK"], "review")
        self.assertEqual(child["GIT_TERMINAL_PROMPT"], "0")
        self.assertNotIn("/gcp.json", cli._secret_values(env))
        self.assertNotIn("us-east-1", cli._secret_values(env))

    def test_git_env_keeps_git_settings_but_drops_secrets(self) -> None:
        env = {
            "PATH": "/usr/bin",
            "GITHUB_TOKEN": "ghs-secret",
            "ANTHROPIC_API_KEY": "sk-abc",
            "HTTPS_PROXY": "http://proxy:8080",
            "GIT_AUTHOR_NAME": "Kiana",
            "GIT_CONFIG_COUNT": "1",
            "GITHUB_ACTOR": "alice",
        }
        git_env = cli._git_env(env)
        self.assertEqual(git_env["PATH"], "/usr/bin")
        self.assertEqual(git_env["HTTPS_PROXY"], "http://proxy:8080")
        self.assertEqual(git_env["GIT_AUTHOR_NAME"], "Kiana")
        self.assertEqual(git_env["GIT_CONFIG_COUNT"], "1")
        self.assertEqual(git_env["GIT_TERMINAL_PROMPT"], "0")
        self.assertNotIn("GITHUB_TOKEN", git_env)
        self.assertNotIn("ANTHROPIC_API_KEY", git_env)
        self.assertNotIn("GITHUB_ACTOR", git_env)

    def test_run_kiana_marks_nonzero_exit_as_error(self) -> None:
        budget = core.parse_budget("1", "20", "600000")
        seen = {}

        def fake_run(command, **kwargs):
            seen["env"] = kwargs.get("env")
            seen["kwargs"] = kwargs
            return FakeCompleted(1, '{"type":"result","result":"ok"}\n', "warn")

        with mock.patch.object(cli.subprocess, "run", side_effect=fake_run), contextlib.redirect_stdout(io.StringIO()):
            result, error = cli._run_kiana("review", budget, "p", {"GITHUB_TOKEN": "tok", "PATH": "/usr/bin"})
        self.assertIsNone(error)
        self.assertTrue(result["is_error"])
        self.assertNotIn("GITHUB_TOKEN", seen["env"])
        self.assertEqual(seen["kwargs"].get("encoding"), "utf-8")
        self.assertEqual(seen["kwargs"].get("errors"), "replace")
        self.assertEqual(seen["kwargs"].get("stdin"), cli.subprocess.DEVNULL)

    def test_run_kiana_turns_oserror_into_failure(self) -> None:
        budget = core.parse_budget("1", "20", "600000")
        with (
            mock.patch.object(cli.subprocess, "run", side_effect=OSError(errno.E2BIG, "Argument list too long")),
            contextlib.redirect_stdout(io.StringIO()),
        ):
            result, error = cli._run_kiana("review", budget, "p", {"ANTHROPIC_API_KEY": "x"})
        self.assertIsNone(result)
        self.assertIn("无法启动 kiana", error)

    def test_run_kiana_keeps_success_without_error_flag(self) -> None:
        budget = core.parse_budget("1", "20", "600000")
        with (
            mock.patch.object(
                cli.subprocess, "run", return_value=FakeCompleted(0, '{"type":"result","result":"ok"}\n', "")
            ),
            contextlib.redirect_stdout(io.StringIO()),
        ):
            result, error = cli._run_kiana("review", budget, "p", {})
        self.assertIsNone(error)
        self.assertNotIn("is_error", result)

    def test_changed_files_reads_against_head(self) -> None:
        seen = []

        def fake_run(args, **kwargs):
            seen.append(list(args))
            return FakeCompleted(0, "", "")

        with mock.patch.object(cli.subprocess, "run", side_effect=fake_run):
            cli._changed_files({"PATH": "/usr/bin"})
        self.assertIn(["git", "diff", "--no-renames", "--name-only", "-z", "HEAD"], seen)
        self.assertIn(["git", "ls-files", "-z", "--others", "--exclude-standard"], seen)

    def test_changed_files_parses_nul_separated_paths_without_secrets(self) -> None:
        outputs = iter(
            [
                FakeCompleted(0, "旧 名字.txt\0new file.py\0", ""),
                FakeCompleted(0, "untracked.md\0", ""),
            ]
        )
        seen = []

        def fake_run(args, **kwargs):
            seen.append((list(args), dict(kwargs)))
            return next(outputs)

        with mock.patch.object(cli.subprocess, "run", side_effect=fake_run):
            files = cli._changed_files({"PATH": "/usr/bin", "ANTHROPIC_API_KEY": "sk-secret", "GITHUB_TOKEN": "ghs"})
        self.assertEqual(files, ["new file.py", "untracked.md", "旧 名字.txt"])
        self.assertIn("--no-renames", seen[0][0])
        self.assertIn("-z", seen[0][0])
        self.assertNotIn("ANTHROPIC_API_KEY", seen[0][1]["env"])
        self.assertNotIn("GITHUB_TOKEN", seen[0][1]["env"])

    def test_changed_files_raises_on_git_failure(self) -> None:
        with mock.patch.object(
            cli.subprocess, "run", return_value=FakeCompleted(128, "", "fatal: not a git repository")
        ):
            with self.assertRaises(cli.GitHubError) as caught:
                cli._changed_files({"PATH": "/usr/bin"})
        self.assertIn("读取改动文件失败", str(caught.exception))

    def test_is_workflow_path_normalizes_separators_and_case(self) -> None:
        for path in (
            ".github/workflows/ci.yml",
            "./.github/workflows/ci.yml",
            ".github\\workflows\\ci.yml",
            ".GITHUB/Workflows/CI.yml",
            "/.github/workflows/x.yml",
        ):
            self.assertTrue(cli._is_workflow_path(path), path)
        for path in ("src/.github/workflows/ci.yml", ".github/actions/a.yml", "github/workflows/x.yml"):
            self.assertFalse(cli._is_workflow_path(path), path)

    def test_post_review_redacts_secrets_from_inline_comments(self) -> None:
        client = FakeClient(lambda m, p, b, a: {"id": 1})
        cli._post_review(
            client,
            "o/r",
            7,
            [{"file": "a.py", "line": 2, "severity": "high tok-123", "summary": "leaked tok-123 here"}],
            ["tok-123"],
        )
        body = client.calls[0][2]["comments"][0]["body"]
        self.assertNotIn("tok-123", body)
        self.assertIn("***", body)

    def test_skipped_redacts_secrets(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            summary = Path(directory) / "summary.md"
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                code = cli._skipped(
                    {"GITHUB_STEP_SUMMARY": str(summary)}, str(summary), "review", "失败 tok-123", ["tok-123"]
                )
            self.assertEqual(code, 0)
            text = summary.read_text(encoding="utf-8")
            self.assertNotIn("tok-123", text)
            self.assertIn("***", text)
            self.assertNotIn("tok-123", out.getvalue())

    def test_publish_fix_redacts_secrets_in_pr_body(self) -> None:
        env = {"GITHUB_TOKEN": "tok-secret", "GITHUB_SERVER_URL": "https://github.com", "GITHUB_RUN_ID": "42"}
        client = FakeClient(lambda m, p, b, a: {"html_url": "https://github.com/o/r/pull/1"})
        with (
            mock.patch.object(cli, "_changed_files", return_value=["a.py"]),
            mock.patch.object(cli.subprocess, "run", return_value=FakeCompleted(0, "", "")),
            mock.patch.object(cli, "GitHub", return_value=client),
        ):
            cli._publish_fix(env, "o/r", 7, {}, "发现 sk-leak 泄漏", ["sk-leak"])
        post = [call for call in client.calls if call[0] == "POST"][0]
        self.assertNotIn("sk-leak", post[2]["body"])
        self.assertIn("***", post[2]["body"])

    def test_publish_fix_branch_includes_run_attempt(self) -> None:
        env = {
            "GITHUB_TOKEN": "tok-secret",
            "GITHUB_SERVER_URL": "https://github.com",
            "GITHUB_RUN_ID": "42",
            "GITHUB_RUN_ATTEMPT": "2",
        }
        client = FakeClient(lambda m, p, b, a: {"html_url": "https://github.com/o/r/pull/1"})
        with (
            mock.patch.object(cli, "_changed_files", return_value=["a.py"]),
            mock.patch.object(cli.subprocess, "run", return_value=FakeCompleted(0, "", "")),
            mock.patch.object(cli, "GitHub", return_value=client),
        ):
            cli._publish_fix(env, "o/r", 7, {}, "说明")
        post = [call for call in client.calls if call[0] == "POST"][0]
        self.assertEqual(post[2]["head"], "kiana/fix-7-42-2")

    def test_publish_fix_falls_back_when_html_url_missing(self) -> None:
        env = {"GITHUB_TOKEN": "tok-secret", "GITHUB_SERVER_URL": "https://github.com", "GITHUB_RUN_ID": "42"}
        client = FakeClient(lambda m, p, b, a: {"number": 9})
        with (
            mock.patch.object(cli, "_changed_files", return_value=["a.py"]),
            mock.patch.object(cli.subprocess, "run", return_value=FakeCompleted(0, "", "")),
            mock.patch.object(cli, "GitHub", return_value=client),
        ):
            url, note, failed = cli._publish_fix(env, "o/r", 7, {}, "说明")
        self.assertEqual(url, "https://github.com/o/r/pull/9")
        self.assertFalse(failed)

    def test_publish_fix_blocks_workflow_path_with_backslashes(self) -> None:
        with mock.patch.object(cli, "_changed_files", return_value=[".github\\workflows\\ci.yml"]):
            url, note, failed = cli._publish_fix({"GITHUB_TOKEN": "t"}, "o/r", 7, {}, "")
        self.assertIsNone(url)
        self.assertTrue(failed)

    def test_set_outputs_uses_unique_multiline_delimiter(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "out.txt"
            cli._set_outputs({"GITHUB_OUTPUT": str(path)}, {"result": "line\nKIANA_RESULT_EOF\nline"})
            text = path.read_text(encoding="utf-8")
        self.assertIn("result<<KIANA_RESULT_EOF_\n", text)
        self.assertIn("\nKIANA_RESULT_EOF_\n", text)

    def test_fetch_failed_logs_paginates_jobs(self) -> None:
        pages = {
            1: [{"id": i, "name": f"job{i}", "conclusion": "failure"} for i in range(100)],
            2: [{"id": 100, "name": "job100", "conclusion": "failure"}],
        }

        def handler(method, path, body, accept):
            if path.endswith("/logs"):
                return "log of " + path.rsplit("/", 2)[-2]
            if "/jobs" in path:
                page = 1 if path.endswith("page=1") else 2
                return {"jobs": pages.get(page, [])}
            raise AssertionError(path)

        client = FakeClient(handler)
        logs = cli._fetch_failed_logs(client, "o/r", 99)
        self.assertIn("log of 0", logs)
        self.assertIn("log of 100", logs)


class RedirectTests(unittest.TestCase):
    def _serve(self, handler):
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return server

    def test_cross_host_redirect_drops_authorization(self) -> None:
        seen = {}

        class Target(http.server.BaseHTTPRequestHandler):
            def do_GET(self):  # noqa: N802
                seen["target"] = {k.lower(): v for k, v in self.headers.items()}
                payload = b'{"ok": true}'
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

            def log_message(self, *args):
                pass

        target = self._serve(Target)

        class Origin(http.server.BaseHTTPRequestHandler):
            def do_GET(self):  # noqa: N802
                seen["origin"] = {k.lower(): v for k, v in self.headers.items()}
                self.send_response(302)
                self.send_header("Location", f"http://127.0.0.1:{target.server_address[1]}/dest")
                self.send_header("Content-Length", "0")
                self.end_headers()

            def log_message(self, *args):
                pass

        origin = self._serve(Origin)
        client = cli.GitHub("tok", f"http://127.0.0.1:{origin.server_address[1]}")
        with mock.patch.dict(os.environ, {"no_proxy": "*", "NO_PROXY": "*"}):
            payload = client.request("GET", "/start")
        self.assertEqual(payload, {"ok": True})
        self.assertEqual(seen["origin"].get("authorization"), "Bearer tok")
        self.assertNotIn("authorization", seen["target"])
        self.assertNotIn("x-github-api-version", seen["target"])

    def test_same_origin_redirect_keeps_authorization(self) -> None:
        seen = {}

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):  # noqa: N802
                if self.path == "/start":
                    self.send_response(302)
                    self.send_header("Location", "/dest")
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                seen.update({k.lower(): v for k, v in self.headers.items()})
                payload = b"plain text"
                self.send_response(200)
                self.send_header("Content-Type", "text/plain")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

            def log_message(self, *args):
                pass

        server = self._serve(Handler)
        client = cli.GitHub("tok", f"http://127.0.0.1:{server.server_address[1]}")
        with mock.patch.dict(os.environ, {"no_proxy": "*", "NO_PROXY": "*"}):
            payload = client.request("GET", "/start")
        self.assertEqual(payload, "plain text")
        self.assertEqual(seen.get("authorization"), "Bearer tok")

    def test_too_many_redirects_raises(self) -> None:
        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):  # noqa: N802
                self.send_response(302)
                self.send_header("Location", "/loop")
                self.send_header("Content-Length", "0")
                self.end_headers()

            def log_message(self, *args):
                pass

        server = self._serve(Handler)
        client = cli.GitHub("tok", f"http://127.0.0.1:{server.server_address[1]}")
        with mock.patch.dict(os.environ, {"no_proxy": "*", "NO_PROXY": "*"}):
            with self.assertRaises(cli.GitHubError) as caught:
                client.request("GET", "/loop")
        self.assertIn("重定向次数过多", str(caught.exception))


class WiringTests(unittest.TestCase):
    def test_cli_gates_on_permission_and_never_merges(self) -> None:
        text = (ROOT / "scripts" / "github_action" / "cli.py").read_text(encoding="utf-8")
        for needle in ("permission_verdict", "is_trusted_association", "is_fork_pr", "select_marker_comment"):
            self.assertIn(needle, text)
        self.assertIn('"draft": True', text)
        self.assertNotIn("/merge", text)
        self.assertIn(".github/workflows/", text)

    def test_docs_and_setup_command_exist(self) -> None:
        page = ROOT / "docs" / "wiki" / "user" / "github-action.md"
        self.assertTrue(page.is_file())
        text = page.read_text(encoding="utf-8")
        self.assertIn("/setup-github", text)
        self.assertIn("action.yml", text)
        self.assertIn(
            "github-action.md",
            (ROOT / "crates" / "kiana-resources" / "src" / "internal_docs.rs").read_text(encoding="utf-8"),
        )
        self.assertTrue((ROOT / "crates" / "kiana-coding-agent" / "src" / "agent_tui" / "setup_github.rs").is_file())


if __name__ == "__main__":
    unittest.main()
