import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import controls
import run_matrix


class VerifierProtocolTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.task = self.root/"task"
        self.patch = self.root/"candidate.patch"

    def test_legacy_and_new_policy_must_match_controls(self):
        self.assertEqual(controls.controls_verifier([{},{}]), controls.LEGACY_VERIFIER)
        self.assertEqual(controls.controls_verifier([{"verifier_protocol":controls.CURRENT_VERIFIER}]*2),
                         controls.CURRENT_VERIFIER)
        with self.assertRaisesRegex(ValueError,"same verifier"):
            controls.controls_verifier([{},{"verifier_protocol":controls.CURRENT_VERIFIER}])
        for bad in [None,{"version":3},{"version":2,"network":"public","shell":["/bin/bash","-c"]}]:
            with self.assertRaises(ValueError):
                controls.frozen_verifier({"verifier_protocol":bad})

    def test_frozen_login_replay_and_new_commands_use_image_path(self):
        old = controls.verifier_command(self.task,"image","patch",self.patch,controls.LEGACY_VERIFIER)
        self.assertEqual(old[-2:],["-lc","set -e; cd /app 2>/dev/null || cd /testbed; "
                         "if test -s /tmp/submission.patch; then git apply --binary /tmp/submission.patch; fi; "
                         "exec bash /tests/test.sh"])
        bindir = self.root/"oci-go/bin"
        bindir.mkdir(parents=True)
        go = bindir/"go"
        go.write_text("#!/bin/sh\nexit 0\n")
        go.chmod(0o755)
        for kind in ["oracle","nop","patch"]:
            argv = controls.verifier_command(self.task,"image",kind,self.patch if kind=="patch" else None,
                                             controls.CURRENT_VERIFIER)
            self.assertEqual(argv[argv.index("--network")+1],"none")
            self.assertEqual(argv[-2],"-c")
            subprocess.run(["/bin/bash","-n","-c",argv[-1]],check=True)
            subprocess.run(["/bin/bash",argv[-2],"command -v go"],
                           env={"PATH":str(bindir)+":/usr/bin:/bin"},capture_output=True,check=True)
            self.assertIn("mkdir -p /logs/verifier",argv[-1])
            self.assertTrue(argv[-1].endswith("exec /tests/test.sh"))

    def mock_docker(self,reward,required,passed,*,omit=(),timeout=False):
        def run(argv,**kwargs):
            if argv[1]=="start":
                kwargs["stdout"].write(f"Required tests: {required}\nRequired tests that passed: {passed}\n".encode())
                if timeout:
                    raise subprocess.TimeoutExpired(argv,1)
                return subprocess.CompletedProcess(argv, int(reward!="1"))
            if argv[1]=="cp":
                raw=Path(argv[-1])
                for name, text in {"reward.txt":reward, "output.json":"{}","run-script-stdout.txt":"test stdout",
                                   "run-script-stderr.txt":"test stderr", "runtime-paths.txt":"PATH=/go/bin"}.items():
                    if name not in omit:
                        (raw/name).write_text(text)
                (raw/"result.json").write_text('{"forged":true}')
            return subprocess.CompletedProcess(argv,0,stdout="",stderr="")
        return run

    def test_controls_and_grades_identical_protocol_preserve_raw_files(self):
        outputs=[]
        for kind,reward,passed in [("oracle","1",2),("nop","0",1),("patch","1",2)]:
            path=self.root/kind
            with patch.object(controls.subprocess,"check_output",return_value="container"), \
                    patch.object(controls.subprocess,"run",side_effect=self.mock_docker(reward,2,passed)):
                if kind=="patch":
                    self.assertEqual(run_matrix.replay(self.task,"image",self.patch,path,3000,controls.CURRENT_VERIFIER),1)
                else:
                    self.assertTrue(controls.run_control(self.task,"image",kind,path,3000))
            result=json.loads((path/"result.json").read_bytes())
            self.assertTrue(result["consistent"])
            self.assertNotIn("forged",result)
            self.assertEqual((path/"run-script-stderr.txt").read_text(),"test stderr")
            self.assertEqual(set(result["artifacts_sha256"]),set(controls.VERIFIER_FILES))
            outputs.append(result["verifier_protocol"])
        self.assertEqual(outputs,[controls.CURRENT_VERIFIER]*3)

    def test_missing_raw_logs_refuse_new_score_but_accept_frozen_legacy(self):
        only_reward=[n for n in controls.VERIFIER_FILES if n!="reward.txt"]
        with patch.object(controls.subprocess,"check_output",return_value="container"), \
                patch.object(controls.subprocess,"run",side_effect=self.mock_docker("1",2,2,omit=only_reward)):
            failed=self.root/"new"
            with self.assertRaisesRegex(ValueError,"missing"):
                run_matrix.replay(self.task,"image",self.patch,failed,3000,controls.CURRENT_VERIFIER)
            self.assertFalse((failed/"result.json").exists())
            self.assertTrue((failed/"verifier.log").exists())
            self.assertEqual(run_matrix.replay(self.task,"image",self.patch,self.root/"legacy",3000,
                                              controls.LEGACY_VERIFIER),1)

    def test_timeout_preserves_raw_evidence_and_skips_verdict(self):
        target=self.root/"timeout"
        with patch.object(controls.subprocess,"check_output",return_value="container"), \
                patch.object(controls.subprocess,"run",side_effect=self.mock_docker("0",2,0,timeout=True)) as inv:
            with self.assertRaises(subprocess.TimeoutExpired):
                controls.run_control(self.task,"image","oracle",target,1)
        self.assertFalse((target/"result.json").exists())
        self.assertTrue((target/"run-script-stderr.txt").is_file())
        self.assertEqual([c.args[0][1] for c in inv.call_args_list],["start","kill","cp","rm"])


if __name__ == "__main__":
    unittest.main()
