#!/usr/bin/env python3
"""检查 .github/workflows 里的工作流文件。

不需要 PyYAML，按行和正则做结构检查：
- 第三方 action 必须固定到 40 位小写十六进制提交号，本地 ./... 允许；
- needs 引用的 job 必须在同一个工作流里存在；
- 不允许 pull_request_target 触发器；
- cloud-preview.yml 必须保留只认同仓库 PR 和可信基线检查的防护。

用法：
  python3 -B scripts/check_workflows.py [--root 仓库根目录]
"""

from __future__ import annotations

import argparse
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

# 第三方 action 引用：owner/repo[/path]@40 位小写十六进制提交号。
PINNED = re.compile(r"^[^@\s]+@[0-9a-f]{40}$")
USES_LINE = re.compile(r"^\s*(?:-\s+)?uses\s*:\s*(\S+)\s*$")
BLOCK_SCALAR = re.compile(r"(?:^|:)\s*[|>][+-]?\d*\s*$")


def _indent(line: str) -> int:
    return len(line) - len(line.lstrip(" "))


def _strip_comment(line: str) -> str:
    """去掉行尾 YAML 注释；# 只在行首或空白之后才开始注释。"""
    out: list[str] = []
    quote: str | None = None
    for i, ch in enumerate(line):
        if quote is not None:
            out.append(ch)
            if ch == quote:
                quote = None
            continue
        if ch in "'\"":
            quote = ch
            out.append(ch)
            continue
        if ch == "#" and (i == 0 or line[i - 1].isspace()):
            break
        out.append(ch)
    return "".join(out).rstrip()


def _blank_block_scalars(lines: list[str]) -> list[str]:
    """把 run: |、if: >- 这类块标量的内容行置空，只留下 YAML 结构行。"""
    result = list(lines)
    block_indent: int | None = None
    for i, line in enumerate(lines):
        if block_indent is not None:
            if line.strip() and _indent(line) <= block_indent:
                block_indent = None
            else:
                result[i] = ""
                continue
        if BLOCK_SCALAR.search(line):
            block_indent = _indent(line)
    return result


class Workflow:
    """按行读取工作流，同时保留去注释文本和块标量内容。"""

    def __init__(self, path: Path, text: str):
        self.path = path
        self.lines = text.splitlines()
        # 去注释，但保留块标量内容，供 shell 命令检查使用。
        self.text = [_strip_comment(line) for line in self.lines]
        # 去注释并把块标量内容置空，供 YAML 结构检查使用。
        self.structure = _blank_block_scalars(self.text)

    def jobs(self) -> dict[str, tuple[int, int]]:
        """返回 job 名到 [起始行, 结束行) 的映射（0 基下标）。"""
        start = None
        for i, line in enumerate(self.structure):
            if re.match(r"^jobs\s*:\s*$", line):
                start = i
                break
        if start is None:
            return {}
        end = len(self.structure)
        for i in range(start + 1, len(self.structure)):
            line = self.structure[i]
            if line.strip() and _indent(line) == 0:
                end = i
                break
        jobs: dict[str, tuple[int, int]] = {}
        current: str | None = None
        current_start = start
        for i in range(start + 1, end):
            m = re.match(r"^  ['\"]?([A-Za-z0-9_-]+)['\"]?\s*:\s*$", self.structure[i])
            if m:
                if current is not None:
                    jobs[current] = (current_start, i)
                current = m.group(1)
                current_start = i
        if current is not None:
            jobs[current] = (current_start, end)
        return jobs

    def prop_indent(self, job_range: tuple[int, int]) -> int:
        """job 属性的缩进，正常是 4 个空格。"""
        start, end = job_range
        for i in range(start + 1, end):
            line = self.structure[i]
            if line.strip():
                return _indent(line)
        return 4

    def job_value(self, job_range: tuple[int, int], key: str) -> tuple[str, int] | None:
        """取 job 级属性的值，支持单行和 | / > 多行块标量。"""
        start, end = job_range
        indent = self.prop_indent(job_range)
        for i in range(start + 1, end):
            line = self.structure[i]
            if _indent(line) != indent:
                continue
            m = re.match(rf"^\s*{re.escape(key)}\s*:\s*(.*)$", line)
            if not m:
                continue
            value = m.group(1).strip()
            if re.match(r"^[|>][+-]?\d*$", value):
                parts: list[str] = []
                j = i + 1
                while j < end:
                    nxt = self.text[j]
                    if nxt.strip() and _indent(nxt) <= indent:
                        break
                    if nxt.strip():
                        parts.append(nxt.strip())
                    j += 1
                return " ".join(parts), i + 1
            return value, i + 1
        return None


def _needs(wf: Workflow, job_range: tuple[int, int]) -> list[tuple[str, int]]:
    """解析一个 job 的 needs，支持单值、行内列表 [a, b] 和块列表。"""
    start, end = job_range
    indent = wf.prop_indent(job_range)
    refs: list[tuple[str, int]] = []
    i = start + 1
    while i < end:
        line = wf.structure[i]
        if _indent(line) == indent:
            m = re.match(r"^\s*needs\s*:\s*(.*)$", line)
            if m:
                value = m.group(1).strip()
                if value.startswith("["):
                    inner = value[1 : value.rfind("]")] if "]" in value else value[1:]
                    for part in inner.split(","):
                        name = part.strip().strip("'\"")
                        if name:
                            refs.append((name, i + 1))
                elif value:
                    refs.append((value.strip("'\""), i + 1))
                else:
                    j = i + 1
                    while j < end:
                        item = wf.structure[j]
                        if not item.strip():
                            j += 1
                            continue
                        if _indent(item) <= indent or not item.lstrip().startswith("-"):
                            break
                        name = item.lstrip()[1:].strip().strip("'\"")
                        if name:
                            refs.append((name, j + 1))
                        j += 1
                    i = j - 1
        i += 1
    return refs


def _is_pull_request_target(line: str) -> bool:
    stripped = line.strip()
    if re.match(r"^(?:-\s+)?pull_request_target\s*:", stripped):
        return True
    if re.match(r"^on\s*:\s*\[.*\bpull_request_target\b", stripped):
        return True
    if re.match(r"^on\s*:\s*['\"]?pull_request_target['\"]?\s*$", stripped):
        return True
    if re.match(r"^['\"]?pull_request_target['\"]?\s*,?\s*$", stripped):
        return True
    return False


def _shell_if_conditions(text: str) -> list[str]:
    """取出 shell 里每个 if [[ ... ]] 的条件，支持反斜杠续行。"""
    flat = re.sub(r"\\\n", " ", text)
    return [m.group(1) for m in re.finditer(r"(?<![\w])if\s+\[\[(.+?)\]\]", flat, re.S)]


def _enclosing_step(lines: list[str], idx: int, start: int, end: int) -> list[str]:
    """返回包含第 idx 行的 step 文本（从 `- ` 开始到下一个 step 之前）。"""
    target_indent = _indent(lines[idx])
    step_start = idx
    step_indent = target_indent
    for i in range(idx, start, -1):
        m = re.match(r"^(\s*)-\s+", lines[i])
        if m and len(m.group(1)) <= target_indent:
            step_start = i
            step_indent = len(m.group(1))
            break
    block: list[str] = []
    for j in range(step_start, end):
        line = lines[j]
        if j > step_start and line.strip():
            if _indent(line) < step_indent:
                break
            if _indent(line) == step_indent and re.match(r"^\s*-\s+", line):
                break
        block.append(line)
    return block


def _check_file(root: Path, path: Path) -> list[str]:
    rel = path.relative_to(root).as_posix()
    wf = Workflow(path, path.read_text(encoding="utf-8"))
    errors: list[str] = []

    for i, line in enumerate(wf.structure):
        if _is_pull_request_target(line):
            errors.append(f"{rel}:{i + 1}: 不能使用 pull_request_target 触发器")

    for i, line in enumerate(wf.structure):
        m = USES_LINE.match(line)
        if not m:
            continue
        value = m.group(1).strip("'\"")
        if value.startswith("./"):
            continue
        if not PINNED.match(value):
            errors.append(
                f"{rel}:{i + 1}: 第三方 action 必须固定到 40 位小写十六进制提交号: {value}"
            )

    jobs = wf.jobs()
    for job_id, job_range in jobs.items():
        for target, lineno in _needs(wf, job_range):
            if target.startswith("${{"):
                continue
            if target not in jobs:
                errors.append(
                    f"{rel}:{lineno}: job {job_id} 的 needs 引用了不存在的 job: {target}"
                )
    return errors


def _check_cloud_preview(root: Path) -> list[str]:
    path = root / ".github" / "workflows" / "cloud-preview.yml"
    rel = path.relative_to(root).as_posix()
    if not path.is_file():
        return [f"{rel}: 缺少 cloud-preview 工作流"]

    wf = Workflow(path, path.read_text(encoding="utf-8"))
    errors: list[str] = []
    jobs = wf.jobs()
    if "guard" not in jobs:
        return [f"{rel}: 缺少 guard job"]
    if "deploy" not in jobs:
        return errors + [f"{rel}: 缺少 deploy job"]

    guard_start, guard_end = jobs["guard"]
    guard_text = "\n".join(wf.text[i] for i in range(guard_start, guard_end))

    if not re.search(
        r"HEAD_REPO\s*:\s*\$\{\{\s*github\.event\.pull_request\.head\.repo\.full_name\s*\}\}",
        guard_text,
    ):
        errors.append(
            f"{rel}:{guard_start + 1}: guard 的 env 缺少 "
            "HEAD_REPO: ${{ github.event.pull_request.head.repo.full_name }}"
        )

    conditions = _shell_if_conditions(guard_text)
    guarded = any(
        re.search(r'"\$enabled"\s*==\s*true', condition)
        and re.search(r'"\$head_repo"\s*==\s*"\$\{GITHUB_REPOSITORY:-\}"', condition)
        for condition in conditions
    )
    if not guarded:
        errors.append(
            f"{rel}:{guard_start + 1}: guard 的 shell 条件必须同时检查 "
            '"$enabled" == true 和 "$head_repo" == "${GITHUB_REPOSITORY:-}"'
        )

    for i in range(guard_start, guard_end):
        if re.search(r"\bsecrets\.", wf.text[i]):
            errors.append(f"{rel}:{i + 1}: guard job 不能使用 secrets")
            break

    deploy_start, deploy_end = jobs["deploy"]
    deploy_text = "\n".join(wf.text[i] for i in range(deploy_start, deploy_end))
    deploy_line = deploy_start + 1

    deploy_needs = {name for name, _ in _needs(wf, jobs["deploy"])}
    if "guard" not in deploy_needs:
        errors.append(f"{rel}:{deploy_line}: deploy 的 needs 必须包含 guard")

    if_value = wf.job_value(jobs["deploy"], "if")
    if if_value is None:
        errors.append(f"{rel}:{deploy_line}: deploy 缺少 if 条件")
    else:
        condition, lineno = if_value
        required = (
            (
                r"github\.event\.pull_request\.head\.repo\.full_name\s*==\s*github\.repository",
                "同仓库 head repo 条件",
            ),
            (
                r"needs\.guard\.outputs\.enabled\s*==\s*['\"]true['\"]",
                "needs.guard.outputs.enabled == 'true'",
            ),
            (
                r"needs\.guard\.outputs\.deployable\s*==\s*['\"]true['\"]",
                "needs.guard.outputs.deployable == 'true'",
            ),
        )
        for pattern, label in required:
            if not re.search(pattern, condition):
                errors.append(f"{rel}:{lineno}: deploy 的 if 缺少 {label}")

    environment = wf.job_value(jobs["deploy"], "environment")
    if environment is None or environment[0].strip("'\"") != "cloud-preview":
        errors.append(f"{rel}:{deploy_line}: deploy 的 environment 必须是 cloud-preview")

    checkout_idx = None
    for i in range(deploy_start, deploy_end):
        if re.search(r"\buses\s*:\s*actions/checkout@", wf.text[i]):
            checkout_idx = i
            break
    if checkout_idx is None:
        errors.append(f"{rel}:{deploy_line}: deploy 缺少 actions/checkout")
    else:
        step_text = "\n".join(
            _enclosing_step(wf.text, checkout_idx, deploy_start, deploy_end)
        )
        if not re.search(
            r"^\s*ref\s*:\s*\$\{\{\s*github\.event\.pull_request\.base\.sha\s*\}\}\s*$",
            step_text,
            re.M,
        ):
            errors.append(
                f"{rel}:{checkout_idx + 1}: deploy 的 checkout 必须用 "
                "ref: ${{ github.event.pull_request.base.sha }} 检查可信基线"
            )
        if not re.search(r"^\s*persist-credentials\s*:\s*false\s*$", step_text, re.M):
            errors.append(
                f"{rel}:{checkout_idx + 1}: deploy 的 checkout 必须设置 "
                "persist-credentials: false"
            )

    flat_deploy = re.sub(r"\\\n", " ", deploy_text)
    install = re.search(r"npm\s+--prefix\s+cloud\s+ci\b[^\n]*", flat_deploy)
    if install is None or not all(
        re.search(rf"{re.escape(flag)}\b", install.group(0))
        for flag in ("--ignore-scripts", "--no-fund", "--no-audit")
    ):
        errors.append(
            f"{rel}:{deploy_line}: deploy 必须用 "
            "npm --prefix cloud ci --ignore-scripts --no-fund --no-audit 安装可信基线的依赖"
        )

    stage_idx = None
    for i in range(deploy_start, deploy_end):
        if re.search(r"\bnode\s+cloud/scripts/preview\.mjs\s+stage\b", wf.text[i]):
            stage_idx = i
            break
    if stage_idx is None:
        errors.append(
            f"{rel}:{deploy_line}: deploy 必须调用 cloud/scripts/preview.mjs stage"
        )
    else:
        stage_text = "\n".join(
            _enclosing_step(wf.text, stage_idx, deploy_start, deploy_end)
        )
        if not re.search(
            r'\[\[\s*"\$HEAD_SHA"\s*=~\s*\^\[(?:a-f0-9|0-9a-f)\]\{40\}\$\s*\]\]',
            stage_text,
        ):
            errors.append(
                f"{rel}:{stage_idx + 1}: staging 步骤必须校验 HEAD_SHA 是 40 位十六进制"
            )
    return errors


def check(root: Path) -> list[str]:
    root = Path(root)
    workflow_dir = root / ".github" / "workflows"
    paths = sorted(
        [p for p in workflow_dir.glob("*.yml") if p.is_file()]
        + [p for p in workflow_dir.glob("*.yaml") if p.is_file()]
    )
    errors: list[str] = []
    for path in paths:
        errors.extend(_check_file(root, path))
    errors.extend(_check_cloud_preview(root))
    return errors


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    try:
        errors = check(parser.parse_args(argv).root)
    except (OSError, ValueError) as error:
        errors = [str(error)]
    if errors:
        print("\n".join(errors))
        return 1
    print("OK: workflow files are pinned, needs targets exist, and cloud-preview guards are intact")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
