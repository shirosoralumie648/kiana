"""Shared readers for the development loop: lessons, rules, decisions and pre-push checks.

The Markdown files are the only copy of each fact. Every tool reads them through
this module, so a page that people can edit is also what the hooks enforce.
"""

from dataclasses import dataclass
from datetime import date
from functools import lru_cache
import json
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
LESSONS = "docs/wiki/maintainer/lessons"
RULES = "docs/wiki/maintainer/rules.md"
DECISIONS = "docs/wiki/decisions/standing.md"
CHECKS = "scripts/precheck.json"
# Pushing to these stops while their gate is red. Other branches only run the local checks.
DEV, STABLE = "dev", "master"  # Daily work lands on DEV. STABLE only moves forward to a green commit of DEV.
SHARED_BRANCHES = (DEV, STABLE)
NEXT = "next"  # Finished work waits here, compiled but not tested, until a batch goes to DEV.
LESSON_FIELDS = ("适用", "原因", "证据", "例子", "见过", "检查", "状态")
PROMOTE_AFTER_DAYS = 3
ARCHIVE_AFTER_DAYS = 30
BY_HAND = "靠人看"

_CODE = re.compile(r"`([^`]+)`")
_DATE = re.compile(r"\b(\d{4}-\d{2}-\d{2})\b")
_UNFINISHED = re.compile(r"\*\*(?:在做|计划中)\*\*（([^）]*)）")


@dataclass(frozen=True)
class Lesson:
    id: str
    rule: str
    page: str
    line: int
    fields: dict

    def codes(self, field):
        return tuple(_CODE.findall(self.fields.get(field, "")))

    @property
    def paths(self):
        return self.codes("适用")

    @property
    def days(self):
        return tuple(sorted(set(_DATE.findall(self.fields.get("见过", "")))))

    @property
    def status(self):
        return self.fields.get("状态", "").split(" ")[0]

    @property
    def active(self):
        """Promoted and archived lessons are no longer handed to agents one by one."""
        return self.status not in ("已升级", "归档")


@dataclass(frozen=True)
class Rule:
    id: str
    text: str
    paths: tuple
    guards: tuple
    when: str
    line: int


@dataclass(frozen=True)
class Decision:
    id: str
    text: str
    day: str
    source: str
    paths: tuple
    line: int


def git(*args, root=ROOT, check=True):
    done = subprocess.run(["git", "-c", "core.quotepath=off", *args], cwd=root, capture_output=True,
                          encoding="utf-8", errors="replace", check=False)
    if check and done.returncode:
        raise RuntimeError(f"git {args[0]}: {done.stderr.strip()}")
    return done.stdout if not done.returncode else ""


@lru_cache(maxsize=None)
def glob_regex(pattern):
    out = []
    for token in re.split(r"(\*\*/|\*\*|\*)", pattern):
        out.append({"**/": r"(?:.*/)?", "**": r".*", "*": r"[^/]*"}.get(token, re.escape(token)))
    return re.compile("".join(out))


def matches(path, patterns):
    """A leading "!" excludes. A list of exclusions alone matches nothing."""
    keep = [p for p in patterns if not p.startswith("!")]
    drop = [p[1:] for p in patterns if p.startswith("!")]
    return (any(glob_regex(p).fullmatch(path) for p in keep)
            and not any(glob_regex(p).fullmatch(path) for p in drop))


def read_lessons(root=ROOT):
    found = []
    for page in sorted((root / LESSONS).glob("*.md")):
        if page.name == "README.md":
            continue
        current = None
        for number, line in enumerate(page.read_text(encoding="utf-8").splitlines(), 1):
            head = re.match(r"## ([a-z]+-\d+) (.+)$", line)
            field = re.match(r"- ([^：\s]+)：(.*)$", line)
            if head:
                current = Lesson(head[1], head[2].strip(), page.relative_to(root).as_posix(), number, {})
                found.append(current)
            elif field and current:
                current.fields[field[1]] = field[2].strip()
    return found


def table_rows(path, columns):
    """Yield (line number, cells) for body rows whose first cell is an identifier."""
    if not path.is_file():
        return
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if not re.match(r"\|\s*[A-Z]\d+\s*\|", line):
            continue
        cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
        if len(cells) != columns:
            raise ValueError(f"{path.name}:{number}: 应有 {columns} 列，现在是 {len(cells)} 列")
        yield number, cells


def read_rules(root=ROOT):
    return [Rule(c[0], c[1], tuple(_CODE.findall(c[2])),
                 (BY_HAND,) if c[3].startswith(BY_HAND) else tuple(_CODE.findall(c[3])), c[4], n)
            for n, c in table_rows(root / RULES, 5)]


def read_decisions(root=ROOT):
    return [Decision(c[0], c[1], c[2], c[3], tuple(_CODE.findall(c[4])), n)
            for n, c in table_rows(root / DECISIONS, 6)]


def read_checks(root=ROOT):
    return json.loads((root / CHECKS).read_text(encoding="utf-8"))["checks"]


def fork_point(root=ROOT):
    """Where this work left dev or next, whichever is nearer."""
    found = {git("merge-base", "HEAD", f"origin/{name}", root=root, check=False).strip() for name in (DEV, NEXT)} - {""}
    return min(found, key=lambda sha: int(git("rev-list", "--count", f"{sha}..HEAD", root=root)), default="")


def changed_files(root=ROOT, base=None):
    """Files changed since this work left dev or next, plus staged, unstaged and new ones."""
    return changed_files_since(root, base or fork_point(root))


def changed_files_since(root, base):
    """An empty resolved base means no shared ancestor was found."""
    names = set()
    if base:
        names.update(git("diff", "--name-only", base, "HEAD", root=root).splitlines())
    names.update(git("diff", "--name-only", "HEAD", root=root).splitlines())
    names.update(git("ls-files", "--others", "--exclude-standard", root=root).splitlines())
    return sorted(filter(None, names))


def unfinished_issues(text):
    """Issue numbers inside wiki labels such as **在做**（#12，最后核对 2026-01-02）."""
    return {int(n) for label in _UNFINISHED.findall(text) for n in re.findall(r"#(\d+)", label)}


def valid_day(text):
    try:
        return date.fromisoformat(text)
    except ValueError:
        return None
