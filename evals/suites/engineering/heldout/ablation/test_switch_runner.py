"""Run the strict controller and native session parser against local actors only."""
import json
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import register
import native_work
from arms import PLAIN, WORK
import switch_runner as runner


class FakeTrial:
    def __init__(self, seed, output, product, model, image, url, timeout, network, reasoning_effort):
        self.image, self.timeout, self.url = image, timeout, url
        self.extra_env = {}
        self.work = output / "workspace"
        output.mkdir()
        shutil.copytree(seed, self.work)
        self.client = native_work.NativeClient(product, model, self.invoke, reasoning_effort)
        self.ids = {}
        self.grade_calls = []
        self.failed_grade = self.timeout_prompt = None
        self.observed_inputs = []

    def invoke(self, argv, _):
        session = argv[argv.index("--session-id") + 1]

        def result(message, turns):
            return {"type": "result", "subtype": "success", "session_id": session,
                    "result": message, "num_turns": turns}

        if argv[-1].startswith("/work create "):
            label = argv[-1].split()[-1]
            self.ids[label] = len(self.ids) + 11
            events = [result(f"Created work {self.ids[label]} (Evaluation task {label})", 0)]
        else:
            self.observed_inputs.append((argv[-1], (self.work / "input").read_text()
                                         if (self.work / "input").exists() else None))
            if argv[-1] == self.timeout_prompt:
                raise subprocess.TimeoutExpired("fake", 900)
            events = []
            if argv[-2] == "/work focus":
                events.extend([result("Active work: " + argv[-3].split()[-1], 0)] * 2)
            events.append(result("done", 1))
        return SimpleNamespace(returncode=0, stdout=json.dumps(events))

    def grade(self, suite, phase):
        self.grade_calls.append((phase, self.deadline))
        return {"phase": phase, "passed": phase != self.failed_grade}


class SingleSwitchTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.reg = register.read(register.HERE / "registration.json")
        self.rows = self.reg["ledger"]["trials"]
        self.primary = self.root / runner.PRIMARY
        dest = self.primary / "tools"
        dest.mkdir(parents=True)
        self.hashes = self.reg["helpers"]["switch_primary"]
        # A checkout without the host archive still exercises the controller through
        # its default strict mode. The installed-snapshot test uses its exact hash.
        for name in self.hashes:
            if name.startswith("tools/"):
                p = self.primary / name
                shutil.copyfile(register.TOOLS.parent / name, p)
                self.hashes[name] = runner.sha(p.read_bytes())
        self.fixture = self.reg["fixtures"]["switch"][self.rows[0]["task"]]
        self.suite = self.root / self.fixture["path"]
        seed = self.suite / "workspace"
        seed.mkdir(parents=True)
        (seed / "input").write_text("v1")
        (self.suite / "new").write_text("v2")
        (self.suite / "grader.py").write_text("# protected grader")
        task = {"id": self.fixture["task"], "workspace": "workspace", "phases": [
            {"id": "a-start", "work": "A", "prompt": "begin A"},
            {"id": "b-done", "work": "B", "prompt": "do B"},
            {"id": "final", "work": "A", "prompt": "resume A",
             "updates": [{"source": "new", "destination": "input"}]}]}
        (self.suite / "task.json").write_text(json.dumps(task))
        self.fixture.update(sha256=register.task_sha256(self.suite), events_sha256=register.file_sha256(self.suite / "task.json"),
                            workspace_sha256=register.task_sha256(seed), grader_sha256=register.file_sha256(self.suite / "grader.py"))
        self.context = SimpleNamespace(data_root=self.root, trace_root=self.root / "traces", native=native_work,
                                       registration=self.reg, base_url=self.reg["gateway"], network=self.reg["network"],
                                       image=self.reg["image_id"], binary_sha256=self.reg["actor_cli"]["expected_sha256"],
                                       trial_factory=self.factory)
        self.context.trace_root.mkdir()
        self.fake = None
        self.failed_grade = self.timeout_prompt = None

    def factory(self, *args, **kwargs):
        self.fake = FakeTrial(*args, **kwargs)
        self.fake.failed_grade, self.fake.timeout_prompt = self.failed_grade, self.timeout_prompt
        return self.fake

    def cell(self, arm=WORK, order="switch"):
        return next(r for r in self.rows if r["task"] == self.rows[0]["task"] and
                    r["arm"] == arm and r["condition"] == order)

    def folder(self, cell):
        root = self.root / self.reg["result_root"] / cell["result_dir"]
        root.mkdir(parents=True, exist_ok=True)
        (root / "dispatch.json").touch()
        return root

    def run_one(self, arm=WORK, order="switch"):
        cell = self.cell(arm, order)
        folder = self.folder(cell)
        return runner.run_cell(cell, self.fixture, self.context, folder), folder

    def test_paired_arms_and_both_event_orders(self):
        for arm in (PLAIN, WORK):
            for order in ("serial", "switch"):
                with self.subTest(arm=arm, order=order):
                    result, folder = self.run_one(arm, order)
                    events = runner.ORDERS[order]
                    self.assertEqual(result["status"], "completed")
                    self.assertEqual(result["reward"], 1)
                    self.assertIs(result["on_time_full"], True)
                    self.assertIs(result["a_resume_verified"], True)
                    self.assertEqual(result["protocol_deviations"], [])
                    self.assertEqual([r["event"] for r in result["stages"]], events)
                    self.assertEqual([r["resumed"] for r in result["turns"]], [False, True, True])
                    self.assertEqual(len(result["main_session_ids"]), 1)
                    self.assertEqual(result["work_ids"], {"A": [], "B": []} if arm == PLAIN else {"A": [11], "B": [12]})
                    self.assertEqual(self.fake.grade_calls[-1][0], "final")
                    self.assertEqual(len({d for _, d in self.fake.grade_calls}), 1)
                    self.assertEqual(dict(self.fake.observed_inputs)["resume A"], "v2")
                    self.assertEqual(dict(self.fake.observed_inputs)["do B"], "v2" if order == "serial" else "v1")
                    journal = [json.loads(line) for line in (folder / "switch-events.jsonl").read_text().splitlines()]
                    self.assertEqual(sum(r["kind"] == "cli" and r["state"] == "started" for r in journal), 3 if arm == PLAIN else 5)
                    self.assertTrue(all("--no-memory" in r["argv"] for r in journal if "argv" in r))
                    self.assertIn(result["wiretap_tag"], self.fake.url)
                    self.assertFalse((self.fake.work / "grader.py").exists())
                    self.assertEqual(result["strict_receipt_sha256"], register.file_sha256(folder / "strict-receipt.json"))
                    self.assertFalse((folder / "receipt.json").exists())

    def test_failed_checkpoint_stops_delivery_timeout_preserves_unacknowledged_stage(self):
        self.failed_grade = "a-start"
        result, _ = self.run_one()
        self.assertEqual((result["status"], result["on_time_full"], result["a_resume_verified"]), ("checkpoint_failed", False, None))
        self.assertEqual([r["checkpoint_passed"] for r in result["stages"]], [False, None, None])
        self.assertEqual([r["attempted"] for r in result["stages"]], [True, False, False])
        self.failed_grade, self.timeout_prompt = None, "do B"
        result, _ = self.run_one(PLAIN)
        self.assertEqual((result["status"], result["reward"], result["on_time_full"]), ("agent_timeout", None, False))
        self.assertEqual([r["attempted"] for r in result["stages"]], [True, True, False])
        self.assertEqual([r["acknowledged"] for r in result["stages"]], [True, False, False])
        self.assertIsNone(result["final"])

    def test_duplicate_interrupted_or_trace_only_attempt_is_never_reissued(self):
        cell = self.cell()
        folder = self.folder(cell)
        trace = self.context.trace_root / ("kiana__" + cell["trial_id"])
        trace.mkdir()
        with self.assertRaisesRegex(ValueError, "prior tagged"):
            runner.run_cell(cell, self.fixture, self.context, folder)
        self.assertIsNone(self.fake)
        trace.rmdir()
        with patch.object(self.context, "trial_factory", side_effect=KeyboardInterrupt):
            with self.assertRaises(KeyboardInterrupt):
                runner.run_cell(cell, self.fixture, self.context, folder)
        with self.assertRaisesRegex(ValueError, "already has evidence"):
            runner.run_cell(cell, self.fixture, self.context, folder)

    def test_changed_identity_fixture_driver_and_unclaimed_path_rejected_pre_actor(self):
        cell = self.cell()
        folder = self.folder(cell)
        forged = dict(cell, arm=PLAIN)
        with self.assertRaisesRegex(ValueError, "identity"):
            runner.run_cell(forged, self.fixture, self.context, folder)
        with self.assertRaisesRegex(ValueError, "output"):
            runner.run_cell(cell, self.fixture, self.context, folder.parent)
        (folder / "dispatch.json").unlink()
        with self.assertRaisesRegex(ValueError, "dispatch claim"):
            runner.run_cell(cell, self.fixture, self.context, folder)
        self.folder(cell)
        (self.suite / "grader.py").write_text("# changed")
        with self.assertRaisesRegex(ValueError, "fixture contents"):
            runner.run_cell(cell, self.fixture, self.context, folder)
        (self.primary / "tools/run_native_switch.py").write_text("raise AssertionError('must not execute')")
        with self.assertRaisesRegex(ValueError, "helper changed"):
            runner.run_cell(cell, self.fixture, self.context, folder)
        self.assertIsNone(self.fake)

    def test_installed_primary_runs_with_in_process_native_substitute(self):
        host = Path("/data/kiana-evals")
        if not (host / runner.PRIMARY / "tools/run_native_switch.py").is_file():
            self.skipTest("installed frozen primary unavailable")
        original = register.read(register.HERE / "registration.json")
        cell = self.cell()
        fixture = original["fixtures"]["switch"][cell["task"]]
        shutil.rmtree(self.primary)
        self.primary.symlink_to(host / runner.PRIMARY)
        shutil.rmtree(self.suite)
        shutil.copytree(host / fixture["path"], self.suite)
        self.context.registration = original
        result = runner.run_cell(cell, fixture, self.context, self.folder(cell))
        self.assertIs(result["on_time_full"], True)
        self.assertEqual(result["work_ids"], {"A": [11], "B": [12]})


if __name__ == "__main__":
    unittest.main()
