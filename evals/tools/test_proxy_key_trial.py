import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from native_work import DockerTrial
from proxy_key_trial import PROXY_KEY_PLACEHOLDER, ProxyKeyTrial


class ProxyKeyTrialTests(unittest.TestCase):
    def test_container_never_receives_real_key(self):
        secret = "real-secret-value-not-for-container"
        for product, key_name in (("kiana", "ANTHROPIC_AUTH_TOKEN"), ("claude-code", "ANTHROPIC_AUTH_TOKEN"),
                                  ("codex", "OPENAI_API_KEY")):
            with self.subTest(product=product), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                seed = root / "seed"
                seed.mkdir()
                trial = ProxyKeyTrial(seed, root / "out", product, "m", "img", "http://host.docker.internal:3426")
                with (patch.dict(os.environ, {key_name: secret}),
                      patch("os.getuid", return_value=1000), patch("subprocess.run") as run):
                    run.return_value = subprocess.CompletedProcess([], 0, "", "")
                    trial._run(["env"], None, agent=True)
                    argv = run.call_args.args[0]
                    self.assertNotIn(secret, " ".join(argv))
                    self.assertIn(f"{key_name}={PROXY_KEY_PLACEHOLDER}", argv)
                    self.assertIn("--env", argv)
                # Host env may be empty in pure proxy-injected mode too; container still gets placeholder.
                with patch.dict(os.environ, {}, clear=True), \
                        patch("os.getuid", return_value=1000), patch("subprocess.run") as run:
                    run.return_value = subprocess.CompletedProcess([], 0, "", "")
                    trial._run(["env"], None, agent=True)
                    self.assertIn(f"{key_name}={PROXY_KEY_PLACEHOLDER}", run.call_args.args[0])

    def test_agent_argv_matches_base_except_placeholder_key(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            seed = root / "seed"
            seed.mkdir()
            base = DockerTrial(seed, root / "base", "codex", "m", "img", "http://gateway")
            proxy = ProxyKeyTrial(seed, root / "proxy", "codex", "m", "img", "http://gateway")

            def normalized(argv, trial):
                rows = []
                for arg in argv:
                    arg = arg.replace(str(trial.work), "<work>").replace(str(trial.home), "<home>")
                    rows.append("<name>" if arg.startswith("kiana-native-") else arg)
                return rows

            with (patch.dict(os.environ, {"OPENAI_API_KEY": "hidden"}),
                  patch("os.getuid", return_value=1000), patch("subprocess.run") as run):
                run.return_value = subprocess.CompletedProcess([], 0, "", "")
                base._run(["codex"], None, agent=True)
                base_argv = normalized(run.call_args.args[0], base)
                proxy._run(["codex"], None, agent=True)
                proxy_argv = normalized(run.call_args.args[0], proxy)
                proxy._run(["python3"], "script", agent=False)
                grade_argv = normalized(run.call_args.args[0], proxy)
            expected = []
            i = 0
            while i < len(base_argv):
                if base_argv[i] == "--env" and i + 1 < len(base_argv) and base_argv[i + 1] == "OPENAI_API_KEY":
                    expected.extend(["--env", f"OPENAI_API_KEY={PROXY_KEY_PLACEHOLDER}"])
                    i += 2
                else:
                    expected.append(base_argv[i])
                    i += 1
            self.assertEqual(expected, proxy_argv)
            self.assertNotIn("OPENAI_API_KEY", proxy_argv)
            self.assertEqual(grade_argv[grade_argv.index("--network") + 1], "none")
            self.assertNotIn(f"OPENAI_API_KEY={PROXY_KEY_PLACEHOLDER}", grade_argv)
            self.assertFalse(any("OPENAI_API_KEY" in arg for arg in grade_argv))

    def test_custom_placeholder_value(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            seed = root / "seed"
            seed.mkdir()
            trial = ProxyKeyTrial(seed, root / "out", "kiana", "m", "img", "http://gateway",
                                  proxy_key_placeholder="custom-placeholder")
            with patch("os.getuid", return_value=1000), patch("subprocess.run") as run:
                run.return_value = subprocess.CompletedProcess([], 0, "", "")
                trial._run(["env"], None, agent=True)
                self.assertIn("ANTHROPIC_AUTH_TOKEN=custom-placeholder", run.call_args.args[0])


if __name__ == "__main__":
    unittest.main()
