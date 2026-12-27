"""测试工作流检查脚本：固定提交号、needs、触发器和 cloud-preview 防护。"""

from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest

import check_workflows

SCRIPT = Path(__file__).with_name("check_workflows.py")
REPO = Path(__file__).resolve().parents[1]
REAL_WORKFLOWS = REPO / ".github" / "workflows"


def line_of(text, needle):
    return next(i for i, line in enumerate(text.splitlines(), 1) if needle in line)


class CheckWorkflowsTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.cloud_preview = (REAL_WORKFLOWS / "cloud-preview.yml").read_text(
            encoding="utf-8"
        )
        self.write(".github/workflows/cloud-preview.yml", self.cloud_preview)

    def write(self, relative_path, content):
        path = self.root / relative_path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")
        return path

    def run_cli(self):
        return subprocess.run(
            [sys.executable, "-B", str(SCRIPT), "--root", str(self.root)],
            capture_output=True,
            encoding="utf-8",
            check=False,
        )

    def test_real_workflows_pass(self):
        self.assertEqual(check_workflows.check(REPO), [])
        result = subprocess.run(
            [sys.executable, "-B", str(SCRIPT)],
            capture_output=True,
            encoding="utf-8",
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue(result.stdout.startswith("OK: "), result.stdout)

    def test_pinned_sha_and_local_uses_pass(self):
        sha = "3d3c42e5aac5ba805825da76410c181273ba90b1"
        self.write(
            ".github/workflows/ok.yml",
            f"""name: ok
on: push
jobs:
  build:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@{sha} # v7.0.1
      - uses: ./.github/workflows/reuse.yml
      - run: |
          echo uses: actions/checkout@main
""",
        )
        self.assertEqual(check_workflows.check(self.root), [])

    def test_unpinned_uses_fail(self):
        refs = (
            "actions/checkout@main",
            "actions/checkout@v1",
            "actions/checkout@latest",
            "actions/checkout@feature-branch",
            "actions/checkout@" + "A" * 40,
        )
        for ref in refs:
            with self.subTest(ref=ref):
                workflow = f"""name: bad
on: push
jobs:
  build:
    runs-on: ubuntu-24.04
    steps:
      - uses: {ref}
"""
                path = self.write(".github/workflows/bad.yml", workflow)
                errors = check_workflows.check(self.root)
                self.assertTrue(
                    any(
                        error.startswith(
                            f".github/workflows/bad.yml:{line_of(workflow, 'uses:')}:"
                        )
                        and ref in error
                        for error in errors
                    ),
                    errors,
                )
                path.unlink()

    def test_needs_forms_pass(self):
        workflow = """name: needs
on: push
jobs:
  a:
    runs-on: ubuntu-24.04
    steps:
      - run: echo a
  b:
    needs: a
    runs-on: ubuntu-24.04
    steps:
      - run: echo b
  c:
    needs: [a, b]
    runs-on: ubuntu-24.04
    steps:
      - run: echo c
  d:
    needs:
      - a
      - b
      - c
    runs-on: ubuntu-24.04
    steps:
      - run: echo d
  e:
    runs-on: ubuntu-24.04
    steps:
      # needs: ghost
      - run: |
          echo "needs: ghost"
"""
        self.write(".github/workflows/ok.yml", workflow)
        self.assertEqual(check_workflows.check(self.root), [])

    def test_needs_missing_job_fails_with_line(self):
        cases = (
            (
                "needs: ghost",
                """name: needs
on: push
jobs:
  a:
    runs-on: ubuntu-24.04
    steps:
      - run: echo a
  b:
    needs: ghost
    runs-on: ubuntu-24.04
    steps:
      - run: echo b
""",
            ),
            (
                "needs: [a, ghost]",
                """name: needs
on: push
jobs:
  a:
    runs-on: ubuntu-24.04
    steps:
      - run: echo a
  b:
    needs: [a, ghost]
    runs-on: ubuntu-24.04
    steps:
      - run: echo b
""",
            ),
            (
                "- ghost",
                """name: needs
on: push
jobs:
  a:
    runs-on: ubuntu-24.04
    steps:
      - run: echo a
  b:
    needs:
      - a
      - ghost
    runs-on: ubuntu-24.04
    steps:
      - run: echo b
""",
            ),
        )
        for needle, workflow in cases:
            with self.subTest(needle=needle):
                path = self.write(".github/workflows/bad.yml", workflow)
                errors = check_workflows.check(self.root)
                self.assertTrue(
                    any(
                        error.startswith(
                            f".github/workflows/bad.yml:{line_of(workflow, needle)}:"
                        )
                        and "ghost" in error
                        for error in errors
                    ),
                    errors,
                )
                path.unlink()

    def test_pull_request_target_fails(self):
        workflow = """name: bad
on:
  pull_request_target:
    types: [opened]
jobs:
  a:
    runs-on: ubuntu-24.04
    steps:
      - run: echo a
"""
        self.write(".github/workflows/bad.yml", workflow)
        errors = check_workflows.check(self.root)
        self.assertTrue(
            any(
                error.startswith(
                    f".github/workflows/bad.yml:{line_of(workflow, 'pull_request_target')}:"
                )
                and "pull_request_target" in error
                for error in errors
            ),
            errors,
        )
        result = self.run_cli()
        self.assertEqual(result.returncode, 1)
        self.assertIn("pull_request_target", result.stdout)

    def test_commented_pull_request_target_passes(self):
        self.write(
            ".github/workflows/ok.yml",
            """name: ok
on: pull_request
# pull_request_target: 只是注释
jobs:
  a:
    runs-on: ubuntu-24.04
    steps:
      - run: echo a
""",
        )
        self.assertEqual(check_workflows.check(self.root), [])

    def test_cloud_preview_mutations_fail(self):
        mutations = (
            (
                ' && "$head_repo" == "${GITHUB_REPOSITORY:-}"',
                "",
                "guard",
            ),
            (
                " && github.event.pull_request.head.repo.full_name == github.repository",
                "",
                "deploy",
            ),
            (
                "          ref: ${{ github.event.pull_request.base.sha }}\n",
                "",
                "base.sha",
            ),
            (
                "        run: npm --prefix cloud ci --ignore-scripts --no-fund --no-audit\n",
                "",
                "npm --prefix cloud ci",
            ),
        )
        for old, new, expected in mutations:
            with self.subTest(expected=expected):
                self.assertIn(old, self.cloud_preview)
                mutated = self.cloud_preview.replace(old, new)
                self.assertNotEqual(mutated, self.cloud_preview)
                self.write(".github/workflows/cloud-preview.yml", mutated)
                errors = check_workflows.check(self.root)
                self.assertTrue(
                    any(
                        error.startswith(".github/workflows/cloud-preview.yml:")
                        and expected in error
                        for error in errors
                    ),
                    errors,
                )
        self.write(".github/workflows/cloud-preview.yml", self.cloud_preview)
        self.assertEqual(check_workflows.check(self.root), [])

    def test_cloud_preview_extra_guards(self):
        mutations = (
            (
                "          HEAD_REPO: ${{ github.event.pull_request.head.repo.full_name }}\n",
                "",
                "HEAD_REPO",
            ),
            (
                '              echo "- 预览配置齐全，项目 $project。"\n',
                '              echo "${{ secrets.TOKEN }}"\n',
                "secrets",
            ),
            (
                "          [[ \"$HEAD_SHA\" =~ ^[a-f0-9]{40}$ ]]\n",
                "",
                "HEAD_SHA",
            ),
        )
        for old, new, expected in mutations:
            with self.subTest(expected=expected):
                self.assertIn(old, self.cloud_preview)
                mutated = self.cloud_preview.replace(old, new)
                self.assertNotEqual(mutated, self.cloud_preview)
                self.write(".github/workflows/cloud-preview.yml", mutated)
                errors = check_workflows.check(self.root)
                self.assertTrue(
                    any(
                        error.startswith(".github/workflows/cloud-preview.yml:")
                        and expected in error
                        for error in errors
                    ),
                    errors,
                )
        self.write(".github/workflows/cloud-preview.yml", self.cloud_preview)
        self.assertEqual(check_workflows.check(self.root), [])

    def test_missing_cloud_preview_fails(self):
        (self.root / ".github/workflows/cloud-preview.yml").unlink()
        errors = check_workflows.check(self.root)
        self.assertTrue(any("cloud-preview.yml" in error for error in errors), errors)

    def test_gate_contract_runs_workflow_checks(self):
        text = (REAL_WORKFLOWS / "gate-check.yml").read_text(encoding="utf-8")
        lines = text.splitlines()
        start = next(i for i, line in enumerate(lines) if line == "  gate-contract:")
        end = next(
            i
            for i in range(start + 1, len(lines))
            if re.match(r"^  [A-Za-z0-9_-]+:\s*$", lines[i])
        )
        block = "\n".join(lines[start:end])
        self.assertIn("python3 -B scripts/check_workflows.py", block)
        self.assertIn(
            "https://github.com/rhysd/actionlint/releases/download/v1.7.12/"
            "actionlint_1.7.12_linux_amd64.tar.gz",
            block,
        )
        self.assertIn(
            "8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8",
            block,
        )
        self.assertIn("sha256sum -c -", block)
        self.assertIn(
            "taiki-e/install-action@501bf3595e5fdb7b77ce4ef5d2296dfecfe6602c",
            block,
        )
        self.assertIn("tool: zizmor@1.33.1", block)
        self.assertIn("zizmor .github/workflows", block)
        # 只检查新加的四步；gate-contract 里原有的日志保留步骤本来就有 || true。
        new_start = lines.index("      - name: Check workflow files")
        new_end = lines.index(
            "      - name: Check repository tooling without requiring a compiled terminal"
        )
        new_steps = "\n".join(lines[new_start:new_end])
        self.assertNotIn("continue-on-error: true", new_steps)
        self.assertNotIn("|| true", new_steps)

    def test_cloud_preview_uses_have_version_comments(self):
        text = (REAL_WORKFLOWS / "cloud-preview.yml").read_text(encoding="utf-8")
        uses_lines = [
            line
            for line in text.splitlines()
            if re.match(r"^\s*(?:-\s+)?uses:", line)
        ]
        self.assertEqual(len(uses_lines), 2)
        for line in uses_lines:
            self.assertRegex(line, r"@[0-9a-f]{40}\s+# v\d+\.\d+\.\d+$")
        self.assertNotIn("pull_request_target", text)


if __name__ == "__main__":
    unittest.main()
