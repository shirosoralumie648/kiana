"""Deterministic unittest suite for the official Python kiana-sdk."""

from __future__ import annotations

import os
import queue
from pathlib import Path
import stat
import sys
import threading
import unittest
from unittest.mock import patch
import weakref

SDK_ROOT = Path(__file__).resolve().parents[1]
if str(SDK_ROOT) not in sys.path:
    sys.path.insert(0, str(SDK_ROOT))

from kiana_sdk import (  # noqa: E402
    CapabilitiesConfig,
    CiExitCode,
    ClientInfo,
    ImageBlock,
    InitializeRequest,
    KianaAuthError,
    KianaBinaryNotFoundError,
    KianaBudgetError,
    KianaCancelledError,
    KianaClient,
    KianaConfigError,
    KianaOptions,
    KianaPermissionError,
    KianaProcessExitError,
    KianaProtocolError,
    KianaTimeoutError,
    KianaUnsupportedProtocolError,
    PermissionOutcome,
    ResultObject,
    TextBlock,
    ToolCallOutput,
    VersionRange,
    assert_result_ok,
    build_cli_args,
    validate_options,
)
from kiana_sdk.client import KianaQuery, _END_OF_STREAM
from kiana_sdk.errors import KianaSdkError, to_ci_exit_code  # noqa: E402

FAKE_SCRIPT = Path(__file__).resolve().parent / "fake_kiana.py"


def _ensure_executable(path: Path) -> None:
    mode = path.stat().st_mode
    if not (mode & stat.S_IXUSR):
        path.chmod(mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


def fixture_options(mode: str, **kwargs: object) -> KianaOptions:
    _ensure_executable(FAKE_SCRIPT)
    extra_args = list(kwargs.pop("extra_args", []))  # type: ignore[arg-type]
    extra_args.append(mode)
    return KianaOptions(executable=str(FAKE_SCRIPT), extra_args=extra_args, **kwargs)  # type: ignore[arg-type]


class KianaPythonSdkTests(unittest.TestCase):
    def test_reject_unsupported_capabilities_and_session_modes(self) -> None:
        for options in (
            KianaOptions(capabilities=CapabilitiesConfig(read_workspace=False)),
            KianaOptions(capabilities=CapabilitiesConfig(execute=True)),
            KianaOptions(session_mode="resume"),
            KianaOptions(session_mode="fork", session_target="   "),
            KianaOptions(session_mode="continue", session_target="a"),
            KianaOptions(session_mode="frok"),  # type: ignore[arg-type]
        ):
            for check in (validate_options, build_cli_args):
                with self.subTest(options=options), self.assertRaises(KianaConfigError):
                    check(options)
        self.assertIn("--fork", build_cli_args(KianaOptions(session_mode="fork", session_target="a")))

    def test_nonfinite_outbound_json_is_rejected_without_sending_a_turn(self) -> None:
        with KianaClient.connect(fixture_options("structured")) as session:
            for value in (float("nan"), float("inf"), float("-inf")):
                with self.subTest(value=value):
                    with self.assertRaisesRegex(KianaConfigError, "outbound JSON"):
                        build_cli_args(KianaOptions(json_schema={"const": value}))
                    with self.assertRaisesRegex(KianaConfigError, "outbound JSON"):
                        session.query("invalid", json_schema={"const": value})
            result = session.query("valid", json_schema={"type": "object"}).result(timeout=1.0)
            self.assertFalse(result.is_error)

    def test_inbound_frame_handler_error_fails_active_turn_and_session(self) -> None:
        session = KianaClient.connect(fixture_options("malformed_result"))
        query = session.query("malformed reply")
        with self.assertRaisesRegex(KianaProtocolError, "Failed to process inbound frame"):
            query.result(timeout=1.0)
        with self.assertRaisesRegex(KianaProtocolError, "Failed to process inbound frame"):
            session.close()

    def test_control_decode_error_releases_the_pending_control(self) -> None:
        options = fixture_options(
            "structured",
            initialize=InitializeRequest(protocol_version=VersionRange("9.0", "9.1")),
            startup_timeout=2.0,
        )
        with patch("kiana_sdk.client.ErrorInfo.from_dict", side_effect=ValueError("invalid error")):
            with self.assertRaisesRegex(KianaProtocolError, "Failed to process inbound frame"):
                KianaClient.connect(options)

    def test_result_preserves_refusal_content_blocks(self) -> None:
        result = ResultObject.from_dict({"content_blocks": [
            {"kind": "text", "text": "before"},
            {"kind": "refusal", "text": "模型拒答：no"},
        ]})
        self.assertEqual([(block.kind, block.text) for block in result.content_blocks or []],
                         [("text", "before"), ("refusal", "模型拒答：no")])
        self.assertIsNone(ResultObject.from_dict({}).content_blocks)

    def test_boolean_exit_codes_are_not_integers(self) -> None:
        for value in (True, False):
            with self.subTest(value=value):
                self.assertIsNone(ResultObject.from_dict({"exit_code": value}).exit_code)
                self.assertIsNone(to_ci_exit_code(value))
        self.assertEqual(ResultObject.from_dict({"exit_code": 0}).exit_code, CiExitCode.SUCCESS)

    def test_default_read_only_baseline_and_validation_conflicts(self) -> None:
        argv = build_cli_args(KianaOptions())
        self.assertEqual(
            argv[1:],
            [
                "--print",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--permission-mode",
                "read-only",
            ],
        )

        caps_argv = build_cli_args(
            KianaOptions(capabilities=CapabilitiesConfig.workspace_execute())
        )
        self.assertIn("--permission-mode", caps_argv)
        self.assertIn("workspace", caps_argv)
        self.assertIn("--sandbox", caps_argv)
        self.assertIn("workspace-write", caps_argv)
        self.assertIn("--deny=tool:web_fetch", caps_argv)
        self.assertIn("--deny=tool:web_search", caps_argv)
        self.assertNotIn("bypass", caps_argv)
        explicit_argv = build_cli_args(KianaOptions(
            capabilities=CapabilitiesConfig.workspace_execute(), permission_mode="read-only",
        ))
        self.assertEqual(explicit_argv[explicit_argv.index("--permission-mode") + 1], "read-only")

        bad_cases = [
            KianaOptions(no_tools=True, tools=["read"]),
            KianaOptions(auto_approve_ask=True),
            KianaOptions(sandbox="danger-full-access"),
            KianaOptions(
                permission_mode="bypass",
                on_permission=lambda _req, _ev: PermissionOutcome.allow(),
            ),
            KianaOptions(max_cost_usd=-1.0),
            KianaOptions(session_mode="continue", session_id="abc"),
            KianaOptions(tools=["read", "edit"], exclude_tools=["edit"]),
        ]
        for bad in bad_cases:
            with self.assertRaises(KianaConfigError) as ctx:
                validate_options(bad)
            self.assertEqual(ctx.exception.ci_exit_code, CiExitCode.USAGE_OR_CONFIG_ERROR)

    def test_connect_exposes_binary_not_found_and_startup_crashes(self) -> None:
        with self.assertRaises(KianaBinaryNotFoundError) as ctx:
            KianaClient.connect(KianaOptions(executable="/nonexistent/kiana-xyz"))
        self.assertEqual(ctx.exception.ci_exit_code, CiExitCode.USAGE_OR_CONFIG_ERROR)
        self.assertIn("KIANA_BIN", str(ctx.exception))

        with self.assertRaises(KianaAuthError) as auth_ctx:
            KianaClient.connect(fixture_options("startup_auth_crash"))
        self.assertEqual(auth_ctx.exception.ci_exit_code, CiExitCode.AUTH_ERROR)
        self.assertIn("ANTHROPIC_API_KEY", str(auth_ctx.exception))

        with self.assertRaises(KianaPermissionError) as perm_ctx:
            KianaClient.connect(fixture_options("startup_permission_crash"))
        self.assertEqual(perm_ctx.exception.ci_exit_code, CiExitCode.PERMISSION_DENIED)

        with self.assertRaises(KianaBudgetError) as budget_ctx:
            KianaClient.connect(fixture_options("startup_budget_crash"))
        self.assertEqual(
            budget_ctx.exception.ci_exit_code, CiExitCode.BUDGET_OR_TIMEOUT_EXCEEDED
        )

        with self.assertRaises(KianaProcessExitError) as exit_ctx:
            KianaClient.connect(fixture_options("startup_exit_crash"))
        self.assertEqual(exit_ctx.exception.exit_code, 42)
        self.assertIn("fatal python fixture startup failure", exit_ctx.exception.stderr or "")

    def test_query_rejects_overlapping_readers_before_consuming(self) -> None:
        for first_is_collect in (True, False):
            with self.subTest(first_is_collect=first_is_collect):
                entered, release = threading.Event(), threading.Event()
                seen: list[str] = []
                outcomes: list[object] = []

                class PausedQueue(queue.Queue[object]):
                    def get(self, *args: object, **kwargs: object) -> object:
                        item = super().get(*args, **kwargs)
                        if isinstance(item, dict) and item.get("type") == "result":
                            entered.set()
                            if not release.wait(2):
                                raise AssertionError("test release timed out")
                        return item

                events = PausedQueue()
                query = KianaQuery(events, lambda: None)
                for text in "ABC":
                    events.put({"type": "text_delta", "delta": text})
                events.put({"type": "result", "subtype": "error_during_execution", "is_error": True, "result": "failure", "error_code": "original"})
                events.put(_END_OF_STREAM)

                def run() -> None:
                    try:
                        if first_is_collect:
                            outcomes.append(query.collect_turn(lambda event: seen.append(str(event.get("delta", "")))))
                        else:
                            outcomes.append(query.result())
                    except BaseException as exc:
                        outcomes.append(exc)

                reader = threading.Thread(target=run)
                reader.start()
                self.assertTrue(entered.wait(2))
                try:
                    with self.assertRaisesRegex(KianaSdkError, "active event reader"):
                        if first_is_collect:
                            query.result()
                        else:
                            query.collect_turn()
                finally:
                    release.set()
                    reader.join(2)
                self.assertFalse(reader.is_alive())
                self.assertEqual(len(outcomes), 1)
                result = query.result()
                self.assertEqual(result.error_code, "original")
                self.assertTrue(result.is_error)
                if first_is_collect:
                    self.assertEqual("".join(seen), "ABC")

    def test_query_reports_actual_end_without_result(self) -> None:
        events: queue.Queue[object] = queue.Queue()
        query = KianaQuery(events, lambda: None)
        events.put(_END_OF_STREAM)
        with self.assertRaisesRegex(KianaProtocolError, "before delivering a result"):
            query.result()

    def test_query_releases_reader_after_early_close(self) -> None:
        events: queue.Queue[object] = queue.Queue()
        query = KianaQuery(events, lambda: None)
        events.put({"type": "text_delta", "delta": "A"})
        events.put({"type": "result", "result": "done"})
        iterator = query.iter_events()
        self.assertEqual(next(iterator)["delta"], "A")
        iterator.close()
        self.assertEqual(query.result().result, "done")

    def test_streaming_text_deltas_session_id_and_stderr_callback(self) -> None:
        stderr_lines: list[str] = []
        with KianaClient.connect(
            fixture_options("delta_stream", on_stderr_line=stderr_lines.append)
        ) as session:
            self.assertEqual(session.session_id, "py-fixture-session")
            query = session.query("hello", query_id="q-py-1")
            chunks = list(query.iter_text_deltas())
            res = query.result()
            self.assertEqual("".join(chunks), "Hello, Python!")
            self.assertEqual(res.query_id, "q-py-1")
            self.assertEqual(res.duration_ms, 14)

        self.assertTrue(any("project not trusted" in line for line in stderr_lines))

    def test_one_shot_prompt_structured_and_multimodal_blocks(self) -> None:
        answer = KianaClient.prompt(fixture_options("delta_stream"), "hi")
        self.assertEqual(answer.text, "Hello, Python!")
        self.assertIn("project not trusted", answer.diagnostics.stderr)

        structured = KianaClient.prompt_structured(
            fixture_options("structured"),
            "return json",
            schema={"type": "object", "properties": {"ok": {"type": "boolean"}}},
        )
        self.assertEqual(structured.data, {"ok": True, "items": [1, 2]})

        echo = KianaClient.prompt_structured(
            fixture_options("multimodal_echo"),
            [
                TextBlock("inspect image"),
                ImageBlock.from_bytes("image/png", b"\x89PNG\r\n"),
            ],
        )
        self.assertEqual(echo.data["permission_mode"], "read-only")
        self.assertEqual(len(echo.data["blocks"]), 2)
        self.assertEqual(echo.data["blocks"][1]["media_type"], "image/png")
        self.assertEqual(echo.data["blocks"][1]["data"], "iVBORw0K")

    def test_client_instance_uses_its_options_and_unclosed_session_is_reaped(self) -> None:
        client = KianaClient(fixture_options("multimodal_echo", permission_mode="workspace"))
        self.assertEqual(client.prompt("prompt").text, "echo")
        self.assertEqual(client.prompt_structured("prompt").data["permission_mode"], "workspace")
        with client.open_session() as session:
            self.assertEqual(session.prompt("prompt").text, "echo")

        session = client.connect()
        process = session._process
        reference = weakref.ref(session)
        del session
        self.assertIsNone(reference())
        self.assertTrue(process._exited.wait(timeout=2))

    def test_cancelled_and_timed_out_queries_drain_before_the_next_turn(self) -> None:
        for method in ("cancel", "timeout"):
            with self.subTest(method=method), KianaClient.connect(
                fixture_options("delayed_interrupt")
            ) as session:
                first = session.query("first")
                if method == "cancel":
                    first.cancel()
                    with self.assertRaises(KianaCancelledError):
                        first.result()
                else:
                    with self.assertRaises(KianaTimeoutError):
                        first.result(timeout=0.01)
                second = session.query("second", query_id="next")
                self.assertEqual([event["type"] for event in second.iter_events(timeout=1)], ["result"])
                result = second.result()
                self.assertEqual(result.result, "Turn 2")
                self.assertEqual(result.query_id, "next")

    def test_stalled_abandoned_query_shuts_down_before_another_turn(self) -> None:
        session = KianaClient.connect(fixture_options("stalled_interrupt", graceful_shutdown_timeout=0.1))
        first = session.query("wait")
        with self.assertRaises(KianaTimeoutError):
            first.result(timeout=0.01)
        with self.assertRaisesRegex(KianaTimeoutError, "did not finish the interrupted query"):
            session.query("must not run")
        with self.assertRaises(KianaTimeoutError):
            session.close()

    def test_abandoned_query_watchdog_can_kill_while_a_writer_is_blocked(self) -> None:
        session = KianaClient.connect(fixture_options("stalled_interrupt", graceful_shutdown_timeout=0.1))
        first = session.query("wait")
        process = session._process
        cancel = threading.Thread(target=first.cancel, daemon=True)
        with process._write_lock:
            cancel.start()
            self.assertNotEqual(process._proc.wait(timeout=2), 0)
        cancel.join(timeout=2)
        self.assertFalse(cancel.is_alive())
        with self.assertRaisesRegex(KianaTimeoutError, "did not finish the interrupted query"):
            session.query("must not run")
        with self.assertRaises(KianaTimeoutError):
            session.close()

    def test_stderr_callback_bounds_oversized_lines_and_preserves_following_lines(self) -> None:
        lines: list[str] = []
        answer = KianaClient.prompt(fixture_options("stderr_long_line", on_stderr_line=lines.append), "log")
        self.assertEqual(lines, ["x" * (64 * 1024), "after", "tail"])
        self.assertTrue(answer.diagnostics.stderr.startswith("[stderr truncated]"))

    def test_permission_callback_cancellation_and_custom_host_tool(self) -> None:
        with KianaClient.connect(
            fixture_options(
                "permission_and_tool",
                on_permission=lambda req, _cancel: PermissionOutcome.deny(
                    f"blocked {req.tool_name}"
                ),
                tool_handlers={
                    "lookup_env": lambda req, _cancel: ToolCallOutput(
                        content={"key": req.input["key"], "value": "production"}
                    )
                },
            )
        ) as session:
            res = session.prompt_structured("trigger callbacks")
            self.assertEqual(res.data["permission_behavior"], "deny")
            self.assertEqual(res.data["permission_tool_use_id"], "tu-perm-1")
            self.assertEqual(
                res.data["tool_content"], {"key": "stage", "value": "production"}
            )

        started = threading.Event()
        cancelled = threading.Event()

        def blocking_handler(_req: object, cancel: threading.Event) -> PermissionOutcome:
            started.set()
            if cancel.wait(timeout=3.0):
                cancelled.set()
            return PermissionOutcome.allow()

        with KianaClient.connect(
            fixture_options("permission_cancel", on_permission=blocking_handler)
        ) as session:
            q = session.query("cancel me")
            self.assertTrue(started.wait(timeout=3.0))
            session.interrupt()
            self.assertTrue(cancelled.wait(timeout=3.0))
            self.assertEqual(q.result().result, "cancelled cleanly")

    def test_collect_turn_aggregates_tools_permissions_bash_and_thinking(self) -> None:
        with KianaClient.connect(fixture_options("turn_summary")) as session:
            turn = session.run_turn("run tests")
            self.assertEqual(turn.text, "All green.")
            self.assertEqual(turn.thinking, "plan ")
            self.assertEqual(turn.bash_output, "2 passed\n")
            self.assertEqual(len(turn.tool_calls), 1)
            self.assertEqual(turn.tool_calls[0].tool_name, "Bash")
            self.assertTrue(turn.tool_calls[0].completed)
            self.assertEqual(turn.tool_calls[0].duration_ms, 33.5)
            self.assertEqual(len(turn.permission_events), 2)
            self.assertEqual(turn.permission_events[0].kind, "requested")
            self.assertEqual(turn.permission_events[1].decision, "allow-once")

    def test_initialize_handshake_result_error_classification_and_timeout(self) -> None:
        with KianaClient.connect(
            fixture_options(
                "delta_stream",
                initialize=InitializeRequest(
                    protocol_version=VersionRange("1.0", "1.0"),
                    client_info=ClientInfo(name="py-test", version="0.1.0"),
                    event_profile="compact",
                ),
            )
        ) as session:
            assert session.initialize_response is not None
            self.assertEqual(session.initialize_response.protocol_version, "1.0")
            self.assertEqual(session.initialize_response.event_profile, "compact")

        with self.assertRaises(KianaUnsupportedProtocolError) as ver_ctx:
            KianaClient.connect(
                fixture_options(
                    "delta_stream",
                    initialize=InitializeRequest(protocol_version=VersionRange("9.0", "9.1")),
                )
            )
        self.assertEqual(ver_ctx.exception.ci_exit_code, CiExitCode.USAGE_OR_CONFIG_ERROR)

        budget_answer = KianaClient.prompt(fixture_options("error_budget"), "go")
        with self.assertRaises(KianaBudgetError) as b_ctx:
            assert_result_ok(budget_answer.result)
        self.assertEqual(b_ctx.exception.ci_exit_code, CiExitCode.BUDGET_OR_TIMEOUT_EXCEEDED)

        with self.assertRaises(KianaAuthError) as a_ctx:
            KianaClient.prompt_structured(fixture_options("error_auth"), "go")
        self.assertEqual(a_ctx.exception.ci_exit_code, CiExitCode.AUTH_ERROR)

        with KianaClient.connect(fixture_options("slow_turn")) as session:
            q = session.query("wait")
            with self.assertRaises(KianaTimeoutError) as t_ctx:
                q.result(timeout=0.05)
            self.assertEqual(
                t_ctx.exception.ci_exit_code, CiExitCode.BUDGET_OR_TIMEOUT_EXCEEDED
            )


if __name__ == "__main__":
    unittest.main()
