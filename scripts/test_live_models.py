#!/usr/bin/env python3
"""scripts/live_models.py 的单元测试，只用标准库和临时目录。"""

from __future__ import annotations

import contextlib
from datetime import date
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))

import live_models  # noqa: E402


def fake_secret(prefix: str = "sk") -> str:
    return prefix + "-" + "a1b2c3d4e5f6g7h8i9j0"


def fake_email() -> str:
    return "tester" + "@" + "example.invalid"


def model_entry(model_id: str, input_price: float, output_price: float, window: int = 100000, api: str = "openai-completions") -> dict:
    return {
        "id": model_id,
        "name": model_id,
        "api": api,
        "provider": "test",
        "reasoning": False,
        "input": ["text"],
        "cost": {"input": input_price, "output": output_price, "cacheRead": 0, "cacheWrite": 0},
        "contextWindow": window,
        "maxTokens": 4096,
    }


def write_catalog(root: Path) -> None:
    root.mkdir(parents=True, exist_ok=True)
    (root / "p.json").write_text(
        json.dumps(
            {
                "openai-completions": {
                    "chat:zero": model_entry("zero", 0, 0),
                    "chat:cheap": model_entry("cheap", 0.5, 1.0),
                    "chat:expensive": model_entry("expensive", 2.0, 8.0),
                }
            }
        ),
        encoding="utf-8",
    )
    (root / "q.json").write_text(
        json.dumps(
            {
                "openai-completions": {
                    "chat:free-a": model_entry("free-a", 0, 0),
                    "chat:free-b": model_entry("free-b", 0, 0),
                }
            }
        ),
        encoding="utf-8",
    )
    (root / "r.json").write_text(
        json.dumps(
            {
                "openai-completions": {
                    "chat:only": model_entry("only", 1.0, 1.0),
                }
            }
        ),
        encoding="utf-8",
    )
    (root / "typesafe.json").write_text(
        json.dumps(
            {
                "openai-completions": {
                    "classifier:classifier-model": model_entry("classifier-model", 1, 1)
                }
            }
        ),
        encoding="utf-8",
    )
    for name in (
        "anthropic",
        "azure",
        "amazon-bedrock",
        "openai-codex",
        "cloudflare-workers-ai",
        "cloudflare-ai-gateway",
    ):
        (root / f"{name}.json").write_text(
            json.dumps(
                {
                    "openai-completions": {
                        "chat:cheap": model_entry("cheap", 0.5, 1.0),
                    }
                }
            ),
            encoding="utf-8",
        )
    (root / "openai.json").write_text(
        json.dumps(
            {
                "openai-completions": {
                    "chat:zero": model_entry("zero", 0, 0),
                    "chat:cheap": model_entry("cheap", 0.5, 1.0),
                    "chat:expensive": model_entry("expensive", 2.0, 8.0),
                }
            }
        ),
        encoding="utf-8",
    )
    (root / ".manifest.json").write_text("{}", encoding="utf-8")


def valid_fixture(**overrides) -> dict:
    data = {
        "schema_version": 1,
        "case": "text",
        "provider": "p",
        "model": "cheap",
        "api": "openai-completions",
        "recorded_at": "2026-12-20",
        "source": "offline-fixture",
        "env": None,
        "response": {
            "status": 200,
            "headers": {"content-type": "text/event-stream"},
            "body": 'data: {"id":"chatcmpl-1","choices":[{"index":0,"delta":{"content":"Hello"}}]}\n\ndata: [DONE]\n\n',
        },
        "expect": {
            "stop_reason": "stop",
            "text": "Hello",
            "tool_calls": None,
            "response_id": None,
            "raw_stop_reason": None,
            "error_contains": None,
            "usage": None,
        },
    }
    data.update(overrides)
    return data


def write_fixture(root: Path, name: str, data) -> Path:
    path = root / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf-8")
    return path


class CatalogAndPlanTests(unittest.TestCase):
    def test_cheapest_model_rules(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            data_dir = Path(tmp) / "data"
            write_catalog(data_dir)
            catalog = live_models.load_catalog(data_dir)
            self.assertEqual(
                live_models.cheapest_model(catalog["p"])["id"], "cheap"
            )
            self.assertEqual(
                live_models.cheapest_model(catalog["q"])["id"], "free-a"
            )
            self.assertIsNone(live_models.cheapest_model(catalog["typesafe"]))

    def test_plan_chooses_cheapest_and_reports_missing_provider(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            data_dir = Path(tmp) / "data"
            write_catalog(data_dir)
            plan = live_models.build_plan(
                provider="p", data_dir=data_dir, env={}, today="2026-12-27"
            )
            row = plan["providers"][0]
            self.assertEqual(row["model"], "cheap")
            self.assertEqual(row["api"], "openai-completions")
            self.assertFalse(row["key_present"])
            self.assertFalse(row["runnable"])
            self.assertEqual(row["status"], "没测（缺密钥）")
            expected = 2 * (300 * 0.5 + 200 * 1.0) / 1_000_000
            self.assertAlmostEqual(row["estimated_usd"], expected)
            self.assertEqual(plan["total_estimated_usd"], 0.0)

            empty = live_models.build_plan(
                provider="typesafe", data_dir=data_dir, env={"TYPESAFE_API_KEY": "fake-key-value"}
            )
            empty_row = empty["providers"][0]
            self.assertEqual(empty_row["status"], "没测（没有 chat 模型）")
            self.assertFalse(empty_row["runnable"])
            self.assertEqual(empty_row["estimated_usd"], 0.0)

    def test_model_override_and_errors(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            data_dir = Path(tmp) / "data"
            write_catalog(data_dir)
            plan = live_models.build_plan(
                provider="p", model="expensive", data_dir=data_dir, env={}
            )
            self.assertEqual(plan["providers"][0]["model"], "expensive")
            expected = 2 * (300 * 2.0 + 200 * 8.0) / 1_000_000
            self.assertAlmostEqual(plan["providers"][0]["estimated_usd"], expected)
            with self.assertRaises(ValueError):
                live_models.build_plan(
                    provider="p", model="missing", data_dir=data_dir, env={}
                )
            with self.assertRaises(ValueError):
                live_models.build_plan(
                    provider="all", model="cheap", data_dir=data_dir, env={}
                )
            with self.assertRaises(ValueError):
                live_models.build_plan(
                    provider="unknown", data_dir=data_dir, env={}
                )
            with self.assertRaises(ValueError):
                live_models.build_plan(
                    provider="p", max_usd=-1, data_dir=data_dir, env={}
                )
            with self.assertRaises(ValueError):
                live_models.build_plan(
                    provider="p", max_usd="abc", data_dir=data_dir, env={}  # type: ignore[arg-type]
                )

    def test_budget_blocks_runnable(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            data_dir = Path(tmp) / "data"
            write_catalog(data_dir)
            env = {"OPENAI_API_KEY": "fake-openai-key-value"}
            over = live_models.build_plan(
                provider="openai", model="cheap", max_usd=0.000001, data_dir=data_dir, env=env
            )
            self.assertGreater(over["total_estimated_usd"], over["max_usd"])
            self.assertEqual(live_models.runnable_lines(over), [])
            under = live_models.build_plan(
                provider="openai", model="cheap", max_usd=5, data_dir=data_dir, env=env
            )
            self.assertEqual(live_models.runnable_lines(under), ["openai\tcheap"])

            out = Path(tmp) / "plan.json"
            err = io.StringIO()
            env_backup = dict(live_models.os.environ)
            try:
                live_models.os.environ["OPENAI_API_KEY"] = "fake-openai-key-value"
                with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(err):
                    code = live_models.main(
                        [
                            "plan",
                            "--provider",
                            "openai",
                            "--model",
                            "cheap",
                            "--max-usd",
                            "0.000001",
                            "--data-dir",
                            str(data_dir),
                            "--out",
                            str(out),
                        ]
                    )
            finally:
                live_models.os.environ.clear()
                live_models.os.environ.update(env_backup)
            self.assertEqual(code, 1)
            self.assertIn("上限", err.getvalue())
            self.assertIn("预计花费", err.getvalue())
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                code = live_models.main(["runnable", "--plan", str(out)])
            self.assertEqual(code, 0)
            self.assertEqual(buf.getvalue(), "")

    def test_context_overflow_estimate(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            data_dir = Path(tmp) / "data"
            write_catalog(data_dir)
            overflow = Path(tmp) / "context_overflow.rs"
            overflow.write_text(
                'fn x() { let _ = model("openai", "cheap"); let _ = model("openai", "expensive");'
                ' let _ = local_model("openai", "zero"); }\n',
                encoding="utf-8",
            )
            env = {"OPENAI_API_KEY": "fake-openai-key-value"}
            base = live_models.build_plan(
                provider="openai", data_dir=data_dir, env=env, overflow_file=overflow
            )
            self.assertEqual(base["providers"][0]["overflow_estimated_usd"], 0.0)
            with_overflow = live_models.build_plan(
                provider="openai",
                include_context_overflow=True,
                data_dir=data_dir,
                env=env,
                overflow_file=overflow,
            )
            row = with_overflow["providers"][0]
            expected_overflow = (
                (100000 + 10000) * 0.5 + 50 * 1.0
                + (100000 + 10000) * 2.0 + 50 * 8.0
            ) / 1_000_000
            self.assertAlmostEqual(row["overflow_estimated_usd"], expected_overflow)
            self.assertAlmostEqual(
                row["estimated_usd"],
                base["providers"][0]["estimated_usd"] + expected_overflow,
            )
            self.assertAlmostEqual(with_overflow["total_estimated_usd"], row["estimated_usd"])

            fallback = live_models.build_plan(
                provider="r",
                include_context_overflow=True,
                data_dir=data_dir,
                env=env,
                overflow_file=overflow,
            )
            r_row = fallback["providers"][0]
            self.assertGreater(r_row["overflow_estimated_usd"], 0.0)
            self.assertTrue(any("35" in note for note in r_row["notes"]))

    def test_credentials(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            data_dir = Path(tmp) / "data"
            write_catalog(data_dir)
            token = fake_secret("token")
            anthropic_only_auth = live_models.build_plan(
                provider="anthropic",
                data_dir=data_dir,
                env={"ANTHROPIC_AUTH_TOKEN": token},
            )
            row = anthropic_only_auth["providers"][0]
            self.assertFalse(row["key_present"])
            self.assertIn("ANTHROPIC_API_KEY", row["key_note"])
            text = live_models.format_plan(anthropic_only_auth)
            self.assertNotIn(token, text)

            with_key = live_models.build_plan(
                provider="anthropic",
                data_dir=data_dir,
                env={"ANTHROPIC_API_KEY": token},
            )
            self.assertTrue(with_key["providers"][0]["key_present"])
            self.assertTrue(with_key["providers"][0]["runnable"])
            self.assertNotIn(token, live_models.format_plan(with_key))
            self.assertNotIn(token, json.dumps(with_key))

            azure_missing_url = live_models.build_plan(
                provider="azure",
                data_dir=data_dir,
                env={"AZURE_OPENAI_API_KEY": "fake-azure-key-value"},
            )
            azure_row = azure_missing_url["providers"][0]
            self.assertFalse(azure_row["key_present"])
            self.assertIn("AZURE_OPENAI_BASE_URL", azure_row["key_note"])
            azure_ok = live_models.build_plan(
                provider="azure",
                data_dir=data_dir,
                env={
                    "AZURE_OPENAI_API_KEY": "fake-azure-key-value",
                    "AZURE_OPENAI_BASE_URL": "https://example.invalid",
                },
            )
            self.assertTrue(azure_ok["providers"][0]["key_present"])

            bedrock_ok = live_models.build_plan(
                provider="amazon-bedrock",
                data_dir=data_dir,
                env={"AWS_PROFILE": "dev"},
            )
            self.assertTrue(bedrock_ok["providers"][0]["key_present"])
            self.assertTrue(bedrock_ok["providers"][0]["runnable"])
            bedrock_no = live_models.build_plan(
                provider="amazon-bedrock", data_dir=data_dir, env={}
            )
            self.assertFalse(bedrock_no["providers"][0]["key_present"])

            codex = live_models.build_plan(
                provider="openai-codex", data_dir=data_dir, env={}
            )
            self.assertFalse(codex["providers"][0]["runnable"])
            self.assertEqual(codex["providers"][0]["status"], "没测（需要 OAuth auth.json）")

            workers = live_models.build_plan(
                provider="cloudflare-workers-ai",
                data_dir=data_dir,
                env={"CLOUDFLARE_API_KEY": "fake-cloudflare-key"},
            )
            self.assertFalse(workers["providers"][0]["key_present"])
            self.assertIn("CLOUDFLARE_ACCOUNT_ID", workers["providers"][0]["key_note"])
            gateway = live_models.build_plan(
                provider="cloudflare-ai-gateway",
                data_dir=data_dir,
                env={
                    "CLOUDFLARE_API_KEY": "fake-cloudflare-key",
                    "CLOUDFLARE_ACCOUNT_ID": "account-value",
                },
            )
            self.assertIn("CLOUDFLARE_GATEWAY_ID", gateway["providers"][0]["key_note"])


class FixtureTests(unittest.TestCase):
    def test_valid_fixture_and_old_warning(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "fixtures"
            write_fixture(root, "valid.json", valid_fixture())
            result = live_models.check_fixtures(root, today="2026-12-27", env={})
            self.assertTrue(result["ok"], result["errors"])
            self.assertEqual(result["count"], 1)

            old = valid_fixture(recorded_at="2026-09-01")
            write_fixture(root, "old.json", old)
            result = live_models.check_fixtures(root, today="2026-12-27", env={})
            self.assertTrue(result["ok"], result["errors"])
            self.assertTrue(any("需要重录" in w for w in result["warnings"]))

            future = valid_fixture(recorded_at="2027-01-05")
            write_fixture(root, "future.json", future)
            result = live_models.check_fixtures(root, today="2026-12-27", env={})
            self.assertTrue(result["ok"], result["errors"])
            self.assertTrue(any("未来日期" in w for w in result["warnings"]))

    def test_schema_and_sensitive_failures_do_not_print_values(self) -> None:
        cases = []
        secret = fake_secret()
        body = valid_fixture()
        body["response"]["body"] = '{"error":"' + secret + '"}'
        cases.append(("secret_body.json", body, "sk"))

        email = fake_email()
        mail = valid_fixture()
        mail["expect"]["text"] = email
        cases.append(("email.json", mail, "邮箱"))

        keyed = valid_fixture()
        keyed["request_id"] = "abc"
        cases.append(("request_id.json", keyed, "requestid"))

        header = valid_fixture()
        header["response"]["headers"]["x-request-id"] = "abc"
        cases.append(("header.json", header, "content-type"))

        no_date = valid_fixture()
        del no_date["recorded_at"]
        cases.append(("no_date.json", no_date, "recorded_at"))

        bad_date = valid_fixture(recorded_at="2026-13-40")
        cases.append(("bad_date.json", bad_date, "recorded_at"))

        bad_source = valid_fixture(source="recorded")
        cases.append(("bad_source.json", bad_source, "source"))

        bad_env = valid_fixture(env={"API_KEY": "x"})
        cases.append(("bad_env.json", bad_env, "env"))

        bad_schema = valid_fixture(schema_version=2)
        cases.append(("bad_schema.json", bad_schema, "schema_version"))

        query = valid_fixture()
        query["response"]["body"] = "https://example.invalid/v1?api_key=" + secret
        cases.append(("query.json", query, "URL"))

        bearer = valid_fixture()
        bearer["response"]["body"] = "Bearer " + secret
        cases.append(("bearer.json", bearer, "Bearer"))

        for name, data, expected in cases:
            with self.subTest(name=name):
                with tempfile.TemporaryDirectory() as tmp:
                    root = Path(tmp) / "fixtures"
                    write_fixture(root, name, data)
                    result = live_models.check_fixtures(root, today="2026-12-27", env={})
                    self.assertFalse(result["ok"])
                    joined = "\n".join(result["errors"])
                    self.assertIn(expected, joined)
                    self.assertNotIn(secret, joined)
                    self.assertNotIn(email, joined)

    def test_env_value_in_body_and_min_cases(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "fixtures"
            env_value = "fake" + "-env-value-123456"
            data = valid_fixture()
            data["response"]["body"] = '{"key":"' + env_value + '"}'
            write_fixture(root, "env.json", data)
            result = live_models.check_fixtures(
                root,
                today="2026-12-27",
                env={"OPENAI_API_KEY": env_value},
            )
            self.assertFalse(result["ok"])
            joined = "\n".join(result["errors"])
            self.assertIn("包含环境变量 OPENAI_API_KEY 的值", joined)
            self.assertNotIn(env_value, joined)

            clean_root = Path(tmp) / "clean"
            write_fixture(clean_root, "a.json", valid_fixture())
            too_few = live_models.check_fixtures(
                clean_root, min_cases=2, today="2026-12-27", env={}
            )
            self.assertFalse(too_few["ok"])
            self.assertTrue(any("少于要求 2" in e for e in too_few["errors"]))

    def test_sanitize_dir(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            raw = Path(tmp) / "raw"
            out = Path(tmp) / "sanitized"
            secret = fake_secret()
            email = fake_email()
            token_value = "query-token-value-123"
            data = valid_fixture()
            data["id"] = "keep-top-id"
            data["response_id"] = "keep-response-id"
            data["response"]["headers"] = {
                "content-type": "text/event-stream",
                "authorization": "Bearer " + secret,
                "x-request-id": "request-abc",
            }
            data["response"]["body"] = (
                '{"id":"chatcmpl-1","responseId":"resp_1","message":{"id":"msg_1"},'
                '"response":{"id":"resp_2"},"text":"' + email + '","key":"' + secret + '",'
                '"url":"https://example.invalid/v1?token=' + token_value + '"}\n'
            )
            data["env"] = {"AZURE_OPENAI_BASE_URL": "https://example.invalid", "API_KEY": secret}
            data["request_id"] = "request-top"
            data["user_email"] = email
            data["expect"]["text"] = "mail " + email
            raw_file = write_fixture(raw, "p/case.json", data)
            before = raw_file.read_text(encoding="utf-8")

            stats = live_models.sanitize_dir(raw, out, Path(tmp) / "results")
            self.assertEqual(stats["files"], 1)
            self.assertGreater(sum(stats["counters"].values()), 0)
            self.assertEqual(raw_file.read_text(encoding="utf-8"), before)

            target = out / "p" / "case.json"
            self.assertTrue(target.is_file())
            text = target.read_text(encoding="utf-8")
            self.assertNotIn(secret, text)
            self.assertNotIn(email, text)
            self.assertNotIn(token_value, text)
            cleaned = json.loads(text)
            self.assertEqual(cleaned["id"], "keep-top-id")
            self.assertEqual(cleaned["response_id"], "keep-response-id")
            self.assertIn('"id":"chatcmpl-1"', cleaned["response"]["body"])
            self.assertIn('"responseId":"resp_1"', cleaned["response"]["body"])
            self.assertIn('"message":{"id":"msg_1"}', cleaned["response"]["body"])
            self.assertIn('"response":{"id":"resp_2"}', cleaned["response"]["body"])
            self.assertEqual(cleaned["response"]["headers"], {"content-type": "text/event-stream"})
            self.assertNotIn("request_id", cleaned)
            self.assertNotIn("user_email", cleaned)
            self.assertEqual(cleaned["env"], {"AZURE_OPENAI_BASE_URL": "https://example.invalid"})
            self.assertEqual(live_models.check_fixtures(out, today="2026-12-27", env={})["ok"], True)
            rendered = live_models.format_sanitize(stats)
            self.assertNotIn(secret, rendered)
            self.assertNotIn(email, rendered)


class SummaryTests(unittest.TestCase):
    def test_summarize_statuses_and_costs(self) -> None:
        plan = {
            "max_usd": 5.0,
            "include_context_overflow": False,
            "total_estimated_usd": 0.1,
            "providers": [
                {"provider": "p_pass", "model": "m1", "key_present": True, "runnable": True, "status": "可运行", "estimated_usd": 0.02, "key_note": ""},
                {"provider": "p_fail", "model": "m2", "key_present": True, "runnable": True, "status": "可运行", "estimated_usd": 0.03, "key_note": ""},
                {"provider": "p_nokey", "model": "m3", "key_present": False, "runnable": False, "status": "没测（缺密钥）", "estimated_usd": 0.04, "key_note": "缺少 OPENAI_API_KEY"},
                {"provider": "p_unrun", "model": "m4", "key_present": True, "runnable": True, "status": "可运行", "estimated_usd": 0.01, "key_note": ""},
                {"provider": "p_nochat", "model": "", "key_present": False, "runnable": False, "status": "没测（没有 chat 模型）", "estimated_usd": 0.0, "key_note": "目录里没有 chat 模型"},
            ],
        }
        with tempfile.TemporaryDirectory() as tmp:
            results = Path(tmp) / "results"
            results.mkdir()
            (results / "p_pass.json").write_text(
                json.dumps({"provider": "p_pass", "model": "m1", "passed": 2, "failed": 0, "cost_usd": 0.012, "cases": [], "started_at": "2026-12-27T00:00:00Z", "finished_at": "2026-12-27T00:01:00Z"}),
                encoding="utf-8",
            )
            (results / "p_fail.json").write_text(
                json.dumps({"provider": "p_fail", "model": "m2", "passed": 1, "failed": 1, "cost_usd": 0.02, "cases": [], "started_at": "2026-12-27T00:00:00Z", "finished_at": "2026-12-27T00:02:00Z"}),
                encoding="utf-8",
            )
            (results / "p_unrun.json").write_text(
                json.dumps({"provider": "p_unrun", "model": "m4", "passed": 1, "failed": 0, "cost_usd": 0.005, "cases": []}),
                encoding="utf-8",
            )
            codes = Path(tmp) / "exit_codes.tsv"
            codes.write_text("p_pass\t0\np_fail\t1\np_unrun\t0\n", encoding="utf-8")
            fixtures = Path(tmp) / "fixtures"
            write_fixture(fixtures, "old.json", valid_fixture(recorded_at="2026-08-01"))

            summary = live_models.summarize(
                plan,
                results_dir=results,
                exit_codes_path=codes,
                fixtures_dir=fixtures,
                today="2026-12-27",
            )
            rows = {row["provider"]: row for row in summary["rows"]}
            self.assertEqual(rows["p_pass"]["status"], "通过")
            self.assertEqual(rows["p_pass"]["passed"], 2)
            self.assertAlmostEqual(rows["p_pass"]["cost_usd"], 0.012)
            self.assertEqual(rows["p_fail"]["status"], "失败")
            self.assertEqual(rows["p_fail"]["failed"], 1)
            self.assertEqual(rows["p_nokey"]["status"], "没测（缺密钥）")
            self.assertEqual(rows["p_unrun"]["status"], "通过")
            self.assertEqual(rows["p_nochat"]["status"], "没测（没有 chat 模型）")
            self.assertTrue(summary["any_failed"])
            self.assertTrue(summary["any_passed"])
            self.assertTrue(any("需要重录" in line for line in summary["stale"]))
            self.assertIn("p_pass", summary["markdown"])

            # 有退出码非 0 但 passed > 0 时仍判失败。
            codes.write_text("p_pass\t0\np_fail\t1\np_unrun\t2\n", encoding="utf-8")
            summary2 = live_models.summarize(
                plan, results_dir=results, exit_codes_path=codes, today="2026-12-27"
            )
            rows2 = {row["provider"]: row for row in summary2["rows"]}
            self.assertEqual(rows2["p_unrun"]["status"], "失败")

            plan_file = Path(tmp) / "plan.json"
            plan_file.write_text(json.dumps(plan), encoding="utf-8")
            out_file = Path(tmp) / "summary.md"
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                code = live_models.main(
                    [
                        "summarize",
                        "--plan",
                        str(plan_file),
                        "--results",
                        str(results),
                        "--exit-codes",
                        str(codes),
                        "--out",
                        str(out_file),
                        "--fail-if-failed",
                        "--fail-if-none-passed",
                        "--today",
                        "2026-12-27",
                    ]
                )
            self.assertEqual(code, 1)
            self.assertTrue(out_file.is_file())
            self.assertIn("p_pass", buf.getvalue())

    def test_summarize_fail_flags(self) -> None:
        plan = {
            "max_usd": 5.0,
            "include_context_overflow": False,
            "total_estimated_usd": 0.0,
            "providers": [
                {"provider": "p", "model": "m", "key_present": True, "runnable": True, "status": "可运行", "estimated_usd": 0.0, "key_note": ""},
            ],
        }
        with tempfile.TemporaryDirectory() as tmp:
            results = Path(tmp) / "results"
            results.mkdir()
            plan_file = Path(tmp) / "plan.json"
            plan_file.write_text(json.dumps(plan), encoding="utf-8")
            with contextlib.redirect_stdout(io.StringIO()):
                code = live_models.main(
                    ["summarize", "--plan", str(plan_file), "--results", str(results), "--fail-if-none-passed"]
                )
            self.assertEqual(code, 1)
            (results / "p.json").write_text(
                json.dumps({"provider": "p", "model": "m", "passed": 1, "failed": 0, "cost_usd": 0.0}),
                encoding="utf-8",
            )
            with contextlib.redirect_stdout(io.StringIO()):
                code = live_models.main(
                    ["summarize", "--plan", str(plan_file), "--results", str(results), "--fail-if-none-passed"]
                )
            self.assertEqual(code, 0)
            (results / "p.json").write_text(
                json.dumps({"provider": "p", "model": "m", "passed": 0, "failed": 1, "cost_usd": 0.0}),
                encoding="utf-8",
            )
            with contextlib.redirect_stdout(io.StringIO()):
                code = live_models.main(
                    ["summarize", "--plan", str(plan_file), "--results", str(results), "--fail-if-failed"]
                )
            self.assertEqual(code, 1)


class ReleaseChecklistTests(unittest.TestCase):
    def test_release_checklist(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            data_dir = Path(tmp) / "data"
            data_dir.mkdir()
            for name in ("liveprov", "oldprov", "offlineprov", "norecord", "errorprov", "resultprov"):
                (data_dir / f"{name}.json").write_text(
                    json.dumps(
                        {
                            "openai-completions": {
                                "chat:cheap": model_entry("cheap", 0.5, 1.0),
                                "chat:other": model_entry("other", 2.0, 4.0),
                            }
                        }
                    ),
                    encoding="utf-8",
                )
            (data_dir / "typesafe.json").write_text(
                json.dumps({"openai-completions": {"classifier:x": model_entry("x", 1, 1)}}),
                encoding="utf-8",
            )
            fixtures = Path(tmp) / "fixtures"
            write_fixture(
                fixtures,
                "live.json",
                valid_fixture(provider="liveprov", model="other", source="live", recorded_at="2026-12-20"),
            )
            write_fixture(
                fixtures,
                "old.json",
                valid_fixture(provider="oldprov", model="cheap", source="live", recorded_at="2026-08-01"),
            )
            write_fixture(
                fixtures,
                "offline.json",
                valid_fixture(provider="offlineprov", model="cheap", source="offline-fixture", recorded_at="2026-12-27"),
            )
            write_fixture(
                fixtures,
                "error.json",
                valid_fixture(
                    provider="errorprov",
                    model="cheap",
                    source="live",
                    recorded_at="2026-12-27",
                    expect={"stop_reason": "error", "error_contains": "boom"},
                ),
            )
            results = Path(tmp) / "results"
            results.mkdir()
            (results / "resultprov.json").write_text(
                json.dumps(
                    {
                        "provider": "resultprov",
                        "model": "cheap",
                        "passed": 1,
                        "failed": 0,
                        "cost_usd": 0.03,
                        "finished_at": "2026-12-26T10:00:00Z",
                    }
                ),
                encoding="utf-8",
            )
            checklist = live_models.release_checklist(
                fixtures_dir=fixtures,
                data_dir=data_dir,
                results_dir=results,
                today="2026-12-27",
            )
            rows = {row["provider"]: row for row in checklist["rows"]}
            self.assertEqual(rows["liveprov"]["status"], "通过（2026-12-20）")
            self.assertEqual(rows["liveprov"]["model"], "other")
            self.assertIn("需要重录（最后通过 2026-08-01，已 148 天）", rows["oldprov"]["status"])
            self.assertEqual(rows["offlineprov"]["status"], "没测")
            self.assertIn("仅有离线样例 1 条", rows["offlineprov"]["note"])
            self.assertEqual(rows["norecord"]["status"], "没测")
            self.assertEqual(rows["errorprov"]["status"], "没测")
            self.assertEqual(rows["resultprov"]["status"], "通过（2026-12-26）")
            self.assertAlmostEqual(rows["resultprov"]["cost_usd"], 0.03)
            self.assertEqual(rows["typesafe"]["status"], "没测（没有 chat 模型）")
            self.assertIn("typesafe", checklist["markdown"])
            self.assertIn("| 渠道 | 最后通过日期 | 模型 | 花费 USD | 状态/备注 |", checklist["markdown"])


class CommandTests(unittest.TestCase):
    def test_check_fixtures_and_release_checklist_commands(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "fixtures"
            write_fixture(root, "valid.json", valid_fixture())
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                code = live_models.main(
                    ["check-fixtures", "--dir", str(root), "--min-cases", "1", "--today", "2026-12-27"]
                )
            self.assertEqual(code, 0)
            self.assertIn("样例检查通过", buf.getvalue())
            with contextlib.redirect_stdout(io.StringIO()):
                code = live_models.main(
                    ["check-fixtures", "--dir", str(root), "--min-cases", "2", "--today", "2026-12-27"]
                )
            self.assertEqual(code, 1)
            data_dir = Path(tmp) / "data"
            write_catalog(data_dir)
            out = Path(tmp) / "checklist.md"
            with contextlib.redirect_stdout(io.StringIO()):
                code = live_models.main(
                    [
                        "release-checklist",
                        "--fixtures",
                        str(root),
                        "--data-dir",
                        str(data_dir),
                        "--out",
                        str(out),
                        "--today",
                        "2026-12-27",
                    ]
                )
            self.assertEqual(code, 0)
            self.assertTrue(out.is_file())

    def test_plan_command_success_and_invalid_args(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            data_dir = Path(tmp) / "data"
            write_catalog(data_dir)
            out = Path(tmp) / "plan.json"
            env_backup = dict(live_models.os.environ)
            try:
                live_models.os.environ["OPENAI_API_KEY"] = "fake-openai-key-value"
                buf = io.StringIO()
                with contextlib.redirect_stdout(buf):
                    code = live_models.main(
                        [
                            "plan",
                            "--provider",
                            "openai",
                            "--max-usd",
                            "5",
                            "--data-dir",
                            str(data_dir),
                            "--out",
                            str(out),
                        ]
                    )
                self.assertEqual(code, 0)
                self.assertIn("总预计 USD", buf.getvalue())
                self.assertNotIn("fake-openai-key-value", buf.getvalue())
                buf = io.StringIO()
                with contextlib.redirect_stdout(buf):
                    code = live_models.main(["runnable", "--plan", str(out)])
                self.assertEqual(code, 0)
                self.assertEqual(buf.getvalue().strip(), "openai\tcheap")
            finally:
                live_models.os.environ.clear()
                live_models.os.environ.update(env_backup)
            err = io.StringIO()
            with contextlib.redirect_stderr(err):
                code = live_models.main(
                    [
                        "plan",
                        "--provider",
                        "openai",
                        "--max-usd",
                        "abc",
                        "--data-dir",
                        str(data_dir),
                        "--out",
                        str(out),
                    ]
                )
            self.assertEqual(code, 2)
            self.assertIn("--max-usd", err.getvalue())


if __name__ == "__main__":
    unittest.main()
