import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
from native_work import DockerTrial, NativeClient, NativeProtocolError
from run_native_switch import apply_updates, freeze_updates, run_condition


class NativeWorkTests(unittest.TestCase):
    def test_native_session_return_uses_exact_id(self):
        for product in ("kiana", "claude-code", "codex"):
            with self.subTest(product=product):
                def respond(argv, _):
                    if product == "codex":
                        sid = argv[-2] if "resume" in argv else str(uuid.uuid4())
                        rows = [{"type": "thread.started", "thread_id": sid}, {"type": "turn.completed", "usage": {}}]
                    else:
                        flag = "--resume" if "--resume" in argv else "--session-id"
                        sid = argv[argv.index(flag) + 1]
                        rows = [{"type": "result", "subtype": "success", "session_id": sid}]
                    return subprocess.CompletedProcess(argv, 0, "\n".join(json.dumps(x) for x in rows))
                invoke = Mock(side_effect=respond)
                client = NativeClient(product, "model", invoke)
                a = client.turn("first", "A")
                b = client.turn("switch", "B")
                last = client.turn("continue", "A")
                self.assertEqual(last["session_id"], a["session_id"])
                self.assertNotEqual(b["session_id"], a["session_id"])
                if product in ("codex", "claude-code"):
                    self.assertIn(a["session_id"], invoke.call_args.args[0])

    def test_missing_work_focus_blocks_score(self):
        def respond(argv, _):
            sid = argv[argv.index("--session-id") + 1]
            text = "Created work 13 (Evaluation task A)" if argv[-1].startswith("/work") else "done"
            return subprocess.CompletedProcess(argv, 0, json.dumps(
                {"type": "result", "subtype": "success", "result": text, "session_id": sid, "num_turns": 0}))
        with self.assertRaisesRegex(NativeProtocolError, "focus"):
            NativeClient("kiana", "model", respond).turn("do task", work="A")

    def test_actor_grader_mounts_and_shared_deadline(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            seed = root / "seed"
            seed.mkdir()
            trial = DockerTrial(seed, root / "out", "kiana", "m", "img", "http://gateway")
            trial.deadline = time.monotonic() + 1
            with (patch.dict(os.environ, {"ANTHROPIC_AUTH_TOKEN": "hidden"}),
                  patch("os.getuid", return_value=1000), patch("subprocess.run") as run):
                trial._run(["kiana"], None, agent=True)
                args = run.call_args.args[0]
                self.assertNotIn("hidden", args)
                self.assertIn("ANTHROPIC_AUTH_TOKEN", args)
                self.assertLessEqual(run.call_args.kwargs["timeout"], 1)
                trial._run(["python3"], "script", agent=False)
                args = run.call_args.args[0]
                self.assertEqual(args[args.index("--network")+1], "none")
                self.assertNotIn("ANTHROPIC_AUTH_TOKEN", args)
                self.assertFalse(any(str(trial.home) in arg for arg in args))
                self.assertIn(",readonly", args[args.index("--mount")+1])
                trial.deadline = time.monotonic() - 1
                with self.assertRaises(subprocess.TimeoutExpired):
                    trial._run(["python3"], "script", agent=False)
                self.assertEqual(run.call_count, 2)

    def test_key_via_proxy_container_never_receives_real_key(self):
        secret = "real-secret-value-not-for-container"
        for product, key_name in (("kiana", "ANTHROPIC_AUTH_TOKEN"), ("claude-code", "ANTHROPIC_AUTH_TOKEN"),
                                  ("codex", "OPENAI_API_KEY")):
            with self.subTest(product=product), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                seed = root / "seed"
                seed.mkdir()
                trial = DockerTrial(seed, root / "out", product, "m", "img", "http://host.docker.internal:3426",
                                    key_via_proxy=True)
                with (patch.dict(os.environ, {key_name: secret}),
                      patch("os.getuid", return_value=1000), patch("subprocess.run") as run):
                    run.return_value = subprocess.CompletedProcess([], 0, "", "")
                    # Host env may be empty in pure proxy-injected mode too; container still gets placeholder.
                    trial._run(["env"], None, agent=True)
                    argv = run.call_args.args[0]
                    self.assertNotIn(secret, " ".join(argv))
                    self.assertIn(f"{key_name}=eval-proxy-injected", argv)
                    self.assertIn("--env", argv)
                with patch.dict(os.environ, {}, clear=True), \
                        patch("os.getuid", return_value=1000), patch("subprocess.run") as run:
                    run.return_value = subprocess.CompletedProcess([], 0, "", "")
                    trial._run(["env"], None, agent=True)
                    self.assertIn(f"{key_name}=eval-proxy-injected", run.call_args.args[0])

        # Default mode still requires and forwards the host key name
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            seed = root / "seed"
            seed.mkdir()
            trial = DockerTrial(seed, root / "out", "codex", "m", "img", "http://gateway")
            with patch.dict(os.environ, {}, clear=True):
                with self.assertRaisesRegex(ValueError, "OPENAI_API_KEY"):
                    trial._run(["codex"], None, agent=True)

    def test_frozen_inputs_and_checkpoint_order(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fixture, work = root / "fixture", root / "workspace"
            fixture.mkdir()
            work.mkdir()
            update = fixture / "updated"
            update.write_text("v2")
            phases = [{"id": key, "work": channel, "prompt": key}
                      for key, channel in (("a-start", "A"), ("b-done", "B"), ("final", "A"))]
            phases[-1]["updates"] = [{"source": "updated", "destination": "schema"}]
            task = {"id": "test", "phases": phases}
            frozen = freeze_updates(fixture, task)
            update.write_text("other version")
            for condition, order in (("serial", ["a-start", "final", "b-done"]),
                                     ("switch", ["a-start", "b-done", "final"])):
                (work / "schema").write_text("v1")
                seen = []
                def turn(prompt, channel):
                    seen.append((prompt, (work / "schema").read_text()))
                    return {"channel": channel}
                client = SimpleNamespace(product="codex", model="m", turn=turn)
                trial = SimpleNamespace(client=client, work=work, timeout=10, image="img",
                                        grade=Mock(return_value={"passed": True}))
                result = run_condition(trial, task, condition, root / "receipt.json", "tag",
                                       suite=fixture, updates=frozen)
                self.assertEqual(result["reward"], 1)
                self.assertEqual([key for key, _ in seen], order)
                self.assertEqual(dict(seen)["final"], "v2")
                self.assertEqual(trial.grade.call_args.args, (fixture, "final"))
            external = root / "outside"
            external.write_text("private")
            (work / "schema").unlink()
            (work / "schema").symlink_to(external)
            for name in ("schema", "../outside", "/outside", "./outside"):
                with self.assertRaises(ValueError):
                    apply_updates(work, [(name, b"change")])
            self.assertEqual(external.read_text(), "private")

    def test_checkpoint_failure_withholds_later_prompts(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            phases = [{"id": stage, "work": "A", "prompt": stage} for stage in ("a-start", "b-done", "final")]
            client = SimpleNamespace(product="kiana", model="m", turn=Mock(return_value={"work_id": 1}))
            trial = SimpleNamespace(client=client, work=path, timeout=10, image="img",
                                    grade=Mock(return_value={"passed": False}))
            result = run_condition(trial, {"id": "demo", "phases": phases}, "switch", path / "receipt.json", "tag")
            self.assertEqual((result["status"], result["reward"]), ("checkpoint_failed", 0))
            client.turn.assert_called_once_with("a-start", work="A")


if __name__ == "__main__":
    unittest.main()
