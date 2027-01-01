#!/usr/bin/env python3
"""检查提交说明有没有写清楚跑了什么、没试什么。由 .githooks/commit-msg 调用。

最少三行就够：
  终端里批准联网后，同一条命令能直接连上 (#287)

  跑过：cargo test -p kiana-sandbox，212 通过
  没试：macOS、真实模型

修问题时再加一行“反证：撤掉修复后，哪个测试失败，报了什么”。
大改动或碰到权限、沙箱、数据格式、计费时，再写一行“审过：<被核对的提交号>”。
"""

from datetime import date
from pathlib import Path
import re
import sys

import devloop

FIELD_NAMES = {"跑过": "ran", "没试": "not tried", "反证": "broken by hand",
               "分块": "parts", "审过": "reviewed", "放宽": "loosens"}
LABELS = {alias: name for name, english in FIELD_NAMES.items() for alias in (name, english)}
TRAILER = re.compile(
    r"^(?:[a-z][a-z0-9-]*-[a-z0-9-]+\s*[:：]|"
    r"(?:(?:refs?|close[sd]?|fix(?:e[sd])?|resolve[sd]?)\s*[:：]?\s*)?"
    r"(?:(?:[\w.-]+/[\w.-]+)?#\d+|https?://github\.com/[\w.-]+/[\w.-]+/(?:issues|pull)/\d+)\b)", re.I)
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
REVIEW_LINES = 300
# A wrong change here can cost someone their files, their money, or their data. Another agent reads it first.
REVIEW_PATHS = (
    # 权限、审批
    "crates/kiana-policy/**",
    "crates/kiana-tools/**",
    "crates/kiana-session/src/approval_broker.rs",
    "crates/kiana-session/src/approval_broker/**",
    "crates/kiana-session/src/agent_session/tool_policy.rs",
    "crates/kiana-session/src/agent_session/tool_policy/**",
    "crates/kiana-session/src/agent_session/approval/**",
    "crates/kiana-config/src/settings/**",
    # 沙箱
    "crates/kiana-sandbox/**",
    # 数据格式
    "protocol/**",
    "schemas/**",
    "crates/kiana-json/**",
    "crates/kiana-protocol/**",
    "crates/kiana-session-core/**",
    "crates/kiana-memory/**",
    # 计费、用量
    "crates/kiana-ai/src/models/cost.rs",
    "crates/kiana-ai/src/api/kiana_messages_usage.rs",
    "crates/kiana-ai/src/request_policy/usage.rs",
    "crates/kiana-ai/src/request_policy/budget.rs",
    "crates/kiana-ai/src/utils/openrouter_cost.rs",
    "crates/kiana-agent-core/src/budget.rs",
    "crates/kiana-agent-core/src/budget/**",
)
REVIEW = re.compile(r"\b[0-9a-f]{7,40}\b", re.I)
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
# A file that only moved, without one changed byte, adds no line. Git sees only the paths below, so a file that moves in
# from anywhere else still counts as new.
MOVED = "--find-renames=100%"
WATCHED = sorted({f":(glob){path}" for paths, *_ in (*WEAKENS, *LIMITS) for path in paths})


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


def needs_review(files, lines):
    return lines > REVIEW_LINES or any(devloop.matches(f, REVIEW_PATHS) for f in files)


def record_fields(message):
    """Collect each occurrence in the body, including blank values. Only Parts may continue below its label."""
    fields = {name: [] for name in FIELD_NAMES}
    waiting = False
    for raw in message.splitlines()[1:]:
        line = raw.strip()
        if not line:
            continue
        header = re.match(r"([^:：]+)[:：](.*)", line)
        name = LABELS.get(header[1].strip().lower()) if header else None
        if name:
            value = header[2].strip()
            fields[name].append(value)
            waiting = name == "分块" and not value
        elif waiting:
            if not TRAILER.match(line):
                fields["分块"][-1] = line
            waiting = False
    return fields


def has_record(message):
    fields = record_fields(message)
    return all(fields[name] and all(fields[name]) for name in ("跑过", "没试"))


def review_refs(fields):
    return [match[0] for value in fields["审过"]
            if (match := REVIEW.match(value)) and not REVIEW.search(value, match.end())]


def reviewed_ok(message, tree, root):
    """有“审过：<sha>”时，看它指的提交的 tree 是否和这次一样；一样才算看过同一份内容。"""
    refs = review_refs(record_fields(message))
    if not refs:
        return None
    for ref in refs:
        if not devloop.git("rev-parse", "--verify", "-q", f"{ref}^{{commit}}", root=root, check=False).strip():
            return False
        if devloop.git("rev-parse", f"{ref}^{{tree}}", root=root, check=False).strip() != tree:
            return False
    return True


def problems(message, lines=0, weaker=(), files=(), reviewed=None):
    if message.startswith(AUTOMATIC):
        return []
    title = message.splitlines()[0] if message else ""
    fields = record_fields(message)
    out = [f"“{name}”不能为空。请填入内容或去掉多余的空字段。" for name, values in fields.items() if "" in values]
    ran, untried = fields["跑过"], fields["没试"]
    if not ran:
        out.append("缺“跑过：”。写命令和结果；没跑就写“跑过：没跑，原因……”")
    elif any(VAGUE.search(value) for value in ran):
        out.append("“跑过”里只写已经跑完的结果，不写“应该没问题”或“还在跑”")
    if not untried:
        out.append("缺“没试：”。写哪些情况没有验证；都试过就写“没试：无”")
    elif any(VAGUE.search(value) for value in untried):
        out.append("“没试”里只写没验证的情况，不写“应该没问题”或“还在跑”")
    if FIX_TITLE.search(title) and not fields["反证"]:
        out.append("这是在修问题，缺“反证：”。写撤掉修复后哪个测试失败；做不到就写原因")
    if lines > LARGE and not fields["分块"]:
        out.append(f"新增 {lines} 行，缺“分块：”。写分成哪几块，每块怎么验证。能拆成几个提交更好")
    refs = review_refs(fields)
    if len(refs) != len(fields["审过"]):
        out.append("每行“审过”都要以被核对的提交号开头，多个提交号请分行填写。")
    if needs_review(files, lines) and not refs:
        out.append("改动超过 300 行或碰到权限、沙箱、数据格式、计费，缺“审过：”。由另一个 Agent 按 "
                   ".kiana/agents/reviewer.md 核对后，写“审过：<被核对的提交号>”；之后又改过要重看")
    elif refs and reviewed is False:
        out.append("“审过：<sha>”里的提交找不到，或内容和这次提交对不上。之后改过就要重新核对，写上被核对的最新提交")
    if weaker:
        given = fields["放宽"]
        if not given or any(not dates(text) or "同意" not in text for text in given):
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


def dates(text):
    return [day for day in map(devloop.valid_day, re.findall(r"\d{4}-\d{2}-\d{2}", text)) if day]


def expired_loosening(message, today=None):
    return any((days := dates(text)) and max(days) < (today or date.today())
               for text in record_fields(message)["放宽"])


def born_with_rules(commit, root):
    """Commits made before this file existed are not judged by it."""
    return bool(devloop.git("ls-tree", commit, "scripts/commit_record.py", root=root, check=False))


def check_commit(commit, root=devloop.ROOT):
    if not born_with_rules(commit, root):
        return []

    def show(*how, paths=()):
        return devloop.git("show", "--format=", *how, commit, "--", *paths, root=root)

    message = devloop.git("log", "-1", "--format=%B", commit, root=root)
    files = [f for f in devloop.git("show", "--format=", "--name-only", "--no-renames", commit, root=root).splitlines() if f]
    tree = devloop.git("rev-parse", f"{commit}^{{tree}}", root=root).strip()
    return (problems(message, added(show("--numstat", "--no-renames")), weakened(show("--unified=0", MOVED, paths=WATCHED)),
                     files=files, reviewed=reviewed_ok(message, tree, root))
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

    tree = devloop.git("write-tree", root=Path.cwd()).strip()
    wrong = problems(message, added(staged("--numstat")), weakened(staged("--unified=0", MOVED, "--", *WATCHED)),
                     files=[f for f in staged("--name-only").splitlines() if f],
                     reviewed=reviewed_ok(message, tree, Path.cwd()))
    wrong += still_marked(message, Path.cwd(), "--cached")
    if wrong:
        print("提交说明还差几行：\n" + "\n".join(f"- {text}" for text in wrong), file=sys.stderr)
        print("\n格式见 AGENTS.md。precheck.py 跑完会给出可以直接贴的两行。", file=sys.stderr)
    return bool(wrong)


if __name__ == "__main__":
    sys.exit(main())
