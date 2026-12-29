#!/usr/bin/env python3
"""看这次改动要不要跑编译、安装包和多平台检查。由工作流里的 changes 任务调用：ci_scope.py gate-check.yml

只改了不影响程序的文件时跳过它们，文档和规则检查照跑。拿不准就全跑。
PR 改了程序、但和 Mac 或安装包无关时，那几个最难排到机器的任务留到合进 dev 后再跑。
推送到 dev 时，和最近一次检查通过的提交比，不和上一个提交比。这样，还没验证过的代码不会因为后面跟了一个文档提交就算绿。
"""

import os
import posixpath
import re
import sys

import devloop
import gate_status

# Files whose only checks run in the gate-contract job, which is never skipped.
LIGHT = ("docs/**", "AGENTS.md", "CLAUDE.md", "README.md", "SECURITY.md", ".githooks/*", ".claude/**",
         ".github/ISSUE_TEMPLATE/*", ".github/pull_request_template.md", ".github/CODEOWNERS",
         "scripts/devloop.py", "scripts/precheck.py", "scripts/precheck.json", "scripts/gate_status.py",
         "scripts/commit_record.py", "scripts/rules_for.py", "scripts/daily_review.py", "scripts/replay_lessons.py",
         "scripts/lane.py", "scripts/lane_guard.py", "scripts/land_next.py", "scripts/workflow_simulation.mjs", "scripts/check_dev_rules.py",
         "scripts/check_wiki_status.py", "scripts/test_check_dev_*.py", "scripts/test_check_wiki_status.py",
         "scripts/test_lane_compile.py", "scripts/test_check_land_next.py", "scripts/test_check_claude_workflows.py")
# These may name a document too. They also run in gate-contract, or do not run at all.
READERS_ALWAYS_RUN = LIGHT + ("**/*.md", "scripts/ci_scope.py", "scripts/check_*.py", "scripts/test_check_*.py",
                              "scripts/comment_audit.py", "scripts/release.py", "scripts/test_release*.py",
                              ".github/workflows/*")
# Mac and installer jobs wait for a handful of machines. A pull request runs them only when it changes one of these.
# Every push to dev still runs them, so a problem they alone can see shows up there.
BUILD = ("**/Cargo.toml", "**/Cargo.lock", "rust-toolchain.toml", "scripts/ci_scope.py")
SCARCE = {
    "gate-check.yml": ("Mac 沙箱、配置和安装脚本测试", BUILD + (
        "crates/kiana-sandbox/**", "crates/kiana-config/**", "scripts/install.*", "scripts/verify-seatbelt-macos.sh",
        "crates/kiana-coding-agent/tests/install_scripts.rs", ".github/workflows/gate-check.yml")),
    "ide.yml": ("Mac 和 Windows 的安装包", BUILD + (
        "ide/**", "crates/kiana-desktop-core/**", "cloud/web/kiana*", "LICENSE", "NOTICE", ".github/workflows/ide.yml")),
}
MAC_CODE = r'target_os *= *"macos"'
COMMENT = re.compile(r"\s*(?://|\*|#(?!!?\[))")


def readers(name, root=devloop.ROOT):
    """Program files and tests that name this file outside a comment, such as include_str!("../docs/x.md")."""
    # A short name like README.md exists in many folders. Only a quoted path that leads to this one counts.
    top = None if "/" in name else re.compile(rf"""["'`]((?:\.\./)+{re.escape(name)})""")
    found = set()
    for line in devloop.git("grep", "-n", "-I", "-F", "-e", "../" + name if top else name,
                            root=root, check=False).splitlines():
        path, _, text = line.split(":", 2)
        if devloop.matches(path, READERS_ALWAYS_RUN) or COMMENT.match(text):
            continue
        # Relative to the file, or to its package folder as Cargo and npm do.
        folders = posixpath.dirname(path), "/".join(path.split("/")[:2])
        if not top or any(posixpath.normpath(posixpath.join(folder, step)) == name
                          for step in top.findall(text) for folder in folders):
            found.add(path)
    return sorted(found)


def compared_with(workflow, event, ref, root=devloop.ROOT):
    """The commit whose program is known to be checked, or None when there is none to rely on."""
    if event == "pull_request":
        # GitHub checks out the pull request merged into its base. The base is the first parent.
        parents = devloop.git("rev-list", "--parents", "-n", "1", "HEAD", root=root).split()[1:]
        return parents[0] if len(parents) == 2 else None
    if event == "push" and ref == f"refs/heads/{devloop.DEV}":
        reply = gate_status.api(f"actions/workflows/{workflow}/runs?branch={devloop.DEV}&event=push"
                                "&status=success&per_page=50")
        ours = set(devloop.git("rev-list", "HEAD", root=root).split())
        return next((run["head_sha"] for run in (reply or {}).get("workflow_runs", []) if run["head_sha"] in ours), None)
    return None


def program_change(names, root):
    """Why these files can change the program, or None when none of them can."""
    for name in names:
        if not devloop.matches(name, LIGHT):
            return f"改了 `{name}`"
        used = readers(name, root)
        if used:
            return f"改了 `{name}`，`{used[0]}` 会读它"
    return None


def needs_scarce(workflow, base, names, root):
    """Whether these files can change what the Mac and installer jobs check."""
    if any(devloop.matches(name, SCARCE[workflow][1]) for name in names):
        return True
    rust = [name for name in names if name.endswith(".rs")] if workflow == "gate-check.yml" else []
    # Both sides: removing Mac code can break the Mac build too.
    return bool(rust and devloop.git("grep", "-l", "-E", MAC_CODE, base, "HEAD", "--", *rust, root=root, check=False))


def decide(workflow, event, ref, root=devloop.ROOT):
    """Return (check the program?, also on the scarce machines?, why)."""
    base = compared_with(workflow, event, ref, root)
    if not base:
        return True, True, "没有可以比较的已通过提交，全部检查都跑。"
    names = devloop.git("diff", "--name-only", "--no-renames", "-z", base, "HEAD", root=root).split("\0")[:-1]
    why = program_change(names, root)
    if not why:
        return False, False, f"和 `{base[:8]}` 比，{len(names)} 个改动都不影响程序。只跑文档和规则检查。"
    if event == "pull_request" and workflow in SCARCE and not needs_scarce(workflow, base, names, root):
        return True, False, f"{why}，要检查程序。{SCARCE[workflow][0]}和这次改动无关，合进 dev 后再跑。"
    return True, True, f"{why}，全部检查都跑。"


def main():
    try:
        full, scarce, why = decide(sys.argv[1], os.environ["GITHUB_EVENT_NAME"], os.environ["GITHUB_REF"])
    except Exception as error:  # Not knowing is a reason to run everything, never to skip.
        full, scarce, why = True, True, f"没能判断（{type(error).__name__}: {error}），全部检查都跑。"
    print(why)
    outputs = f"full={str(full).lower()}\nscarce={str(scarce).lower()}"
    for variable, text in (("GITHUB_OUTPUT", outputs), ("GITHUB_STEP_SUMMARY", why)):
        if os.environ.get(variable):
            with open(os.environ[variable], "a", encoding="utf-8") as out:
                out.write(text + "\n")


if __name__ == "__main__":
    main()
