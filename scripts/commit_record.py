#!/usr/bin/env python3
"""检查提交说明有没有写清楚跑了什么、没试什么。由 .githooks/commit-msg 调用。

最少三行就够：
  终端里批准联网后，同一条命令能直接连上 (#287)

  跑过：cargo test -p kiana-sandbox，212 通过
  没试：macOS、真实模型

修问题时再加一行“反证：撤掉修复后，哪个测试失败，报了什么”。
"""

from datetime import date
from pathlib import Path
import re
import sys

import devloop

RAN = re.compile(r"^\s*(?:跑过|Ran)\s*[:：]\s*(\S.*)$", re.M | re.I)
NOT_TRIED = re.compile(r"^\s*(?:没试|Not tried)\s*[:：]\s*(\S.*)$", re.M | re.I)
PROOF = re.compile(r"^\s*(?:反证|Broken by hand)\s*[:：]\s*(\S.*)$", re.M | re.I)
PARTS = re.compile(r"^\s*(?:分块|Parts)\s*[:：]", re.M | re.I)
LOOSENS = re.compile(r"^\s*(?:放宽|Loosens)\s*[:：]\s*(\S.*)$", re.M | re.I)
FIX_TITLE = re.compile(r"^(?:fix|修)|\bfix(?:es|ed)?\b|修复|修好", re.I)
VAGUE = re.compile(r"应该没(?:有)?问题|应该能过|还在跑|should (?:be fine|pass)|still running", re.I)
# The words GitHub closes an issue for once the commit reaches the default branch.
CLOSES = re.compile(r"\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?)\b:?\s+#(\d+)", re.I)
AUTOMATIC = ("Merge ", "Revert ", "fixup! ", "squash! ", "amend! ")
PRIVATE = (
    (re.compile(r"(?:/Users|/home)/(?!user\b|runner\b|<)[A-Za-z][\w.-]*/|[A-Z]:\\Users\\(?!<)\w"), "本机用户名路径"),
    (re.compile(r"\b(?:sk-[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_\w{20,}|AKIA[A-Z0-9]{16})"), "像是密钥的内容"),
)
GENERATED = ("**/*.lock", "**/package-lock.json", "**/*.snap", "**/golden/**", "schemas/**", "**/fixtures/**")
LARGE = 1000
# Added lines that make a check weaker. Each needs a reason, who agreed, and an end date.
WEAKENS = (
    (("**/*.rs",), re.compile(r"^\s*#\[ignore\b"), "跳过测试 #[ignore]"),
    (("**/*.py",), re.compile(r"^\s*@(?:unittest\.)?(?:skip|expectedFailure)\b(?!If|Unless)"), "跳过测试 @skip"),
    ((".github/workflows/*",), re.compile(r"continue-on-error:\s*true|\|\|\s*true\s*$"), "CI 出错也算过"),
    (("deny.toml",), re.compile(r"^\s*(?:\{\s*id\s*=|\"RUSTSEC-)"), "忽略了安全公告"),
)
# Numbers that only count as weaker when they go up.
LIMITS = (
    ((".config/nextest.toml",), re.compile(r"^\s*(retries)\s*=\s*(\d+)"), "调高了重试次数"),
    (("scripts/check_architecture.py", "scripts/check_dev_rules.py"), re.compile(r"^(MAX_\w+)\s*=\s*([\d_]+)"), "调高了上限"),
)


def added(numstat):
    total = 0
    for line in numstat.splitlines():
        count, _, name = line.split("\t", 2)
        if count.isdigit() and not devloop.matches(name, GENERATED):
            total += int(count)
    return total


def weakened(patch):
    found, path, before = [], "", {}
    for line in patch.splitlines():
        for paths, pattern, label in LIMITS:
            limit = pattern.match(line[1:]) if line[:1] in "+-" and devloop.matches(path, paths) else None
            if limit and line[0] == "-":
                before[path, limit[1]] = int(limit[2])
            elif limit and int(limit[2]) > before.get((path, limit[1]), int(limit[2])) and label not in found:
                found.append(label)
        if line.startswith("+++ "):
            path = line[6:]
        elif line.startswith("+") and path:
            for paths, pattern, label in WEAKENS:
                if label not in found and devloop.matches(path, paths) and pattern.search(line[1:]):
                    found.append(label)
    return found


def problems(message, lines=0, weaker=()):
    if message.startswith(AUTOMATIC):
        return []
    title, _, body = message.partition("\n")
    out = []
    ran, untried = RAN.search(body), NOT_TRIED.search(body)
    if not ran:
        out.append("缺“跑过：”。写命令和结果；没跑就写“跑过：没跑，原因……”")
    elif VAGUE.search(ran[1]):
        out.append("“跑过”里只写已经跑完的结果，不写“应该没问题”或“还在跑”")
    if not untried:
        out.append("缺“没试：”。写哪些情况没有验证；都试过就写“没试：无”")
    if FIX_TITLE.search(title) and not PROOF.search(body):
        out.append("这是在修问题，缺“反证：”。写撤掉修复后哪个测试失败；做不到就写原因")
    if lines > LARGE and not PARTS.search(body):
        out.append(f"新增 {lines} 行，缺“分块：”。写分成哪几块，每块怎么验证。能拆成几个提交更好")
    if weaker:
        given = LOOSENS.search(body)
        days = [d for d in map(devloop.valid_day, re.findall(r"\d{4}-\d{2}-\d{2}", given[1])) if d] if given else []
        if not days or "同意" not in given[1]:
            out.append(f"放宽了检查（{'、'.join(weaker)}），缺“放宽：原因；谁同意；到期 YYYY-MM-DD”")
    out += [f"说明里有{label}，请去掉" for pattern, label in PRIVATE if pattern.search(message)]
    return out


def still_marked(message, root, *where):
    """A commit that closes an issue must not leave the wiki saying the work is planned or under way."""
    done = set() if message.startswith(AUTOMATIC) else {int(n) for n in CLOSES.findall(message)}
    pages = devloop.git("grep", "-h", "-F", "-e", "**在做**", "-e", "**计划中**", *where, "--", "docs/wiki",
                        root=root, check=False) if done else ""
    return [f"说明里写了做完 #{n}，但 Wiki 里它还标着“在做”或“计划中”。在同一个提交里改成实际行为，去掉标记"
            for n in sorted(done & devloop.unfinished_issues(pages))]


def expired_loosening(message, today=None):
    given = LOOSENS.search(message)
    days = [d for d in map(devloop.valid_day, re.findall(r"\d{4}-\d{2}-\d{2}", given[1])) if d] if given else []
    return bool(days) and max(days) < (today or date.today())


def born_with_rules(commit, root):
    """Commits made before this file existed are not judged by it."""
    return bool(devloop.git("ls-tree", commit, "scripts/commit_record.py", root=root, check=False))


def check_commit(commit, root=devloop.ROOT):
    if not born_with_rules(commit, root):
        return []

    def show(*how):
        return devloop.git("show", "--format=", *how, commit, root=root)

    message = devloop.git("log", "-1", "--format=%B", commit, root=root)
    return (problems(message, added(show("--numstat", "--no-renames")), weakened(show("--unified=0", "--no-renames")))
            + still_marked(message, root, commit))


def main():
    if len(sys.argv) != 2:
        print(__doc__)
        return 2
    text = Path(sys.argv[1]).read_text(encoding="utf-8", errors="replace").split("\n# ------------------------ >8 ---", 1)[0]
    # Git drops "# " comments itself, but "#287" at the start of a line is content.
    message = "\n".join(line for line in text.splitlines() if not re.match(r"#(?:\s|$)", line)).strip()
    if not message:
        return 0

    def staged(*how):
        return devloop.git("diff", "--cached", "--no-renames", *how, root=Path.cwd())

    wrong = problems(message, added(staged("--numstat")), weakened(staged("--unified=0")))
    wrong += still_marked(message, Path.cwd(), "--cached")
    if wrong:
        print("提交说明还差几行：\n" + "\n".join(f"- {text}" for text in wrong), file=sys.stderr)
        print("\n格式见 AGENTS.md。precheck.py 跑完会给出可以直接贴的两行。", file=sys.stderr)
    return bool(wrong)


if __name__ == "__main__":
    sys.exit(main())
