"""Offline PM -> general-purpose worker trials with native tool dispatch.

Only the fixed adapter can call Kiana tools. Actors choose a dispatch brief
and a reviewed candidate. A fresh independent harness tests exact bytes.
"""
import argparse
import hashlib
import json
import os
import subprocess
import tempfile
import time
from pathlib import Path

from controlled_cli import execute, message_text, system_text, tools, wire_summary
from handoff_fixtures import CARDS_SHA256, CORRECT, FILES, MISSING, cards, grade, materialize
from handoff_stats import summarize
from local_chat import LocalChat, digest

# Public task details only. Neither these snippets nor the two code choices
# contain test outcomes. Mask bit i follows the same order as the frozen card.
CLAUSES = {
    "invoice-compat-01": (
        ("保留 total(prices) 的签名和原行为", "用旧调用方检查原返回值"),
        ("新增 discounted_total(prices, percent)，整数分值列表打折后向下取整", "核算有效折扣和边界"),
        ("整数 percent 超出 0 到 100 抛 ValueError", "检查越界输入")),
    "records-compat-02": (
        ("保留 parse(lines) 逐行按逗号直接切分的签名和行为", "用已有输入比较旧输出"),
        ("新增 parse_csv(lines)，标准库 CSV 解析保留字段内逗号，跳过空行", "覆盖引号和空行")),
    "names-simple-01": (
        ("实现 normalize_name(value)，去除两端空白并折叠连续空白", "检查多种空白"),
        ("空输入返回空字符串", "检查空输入")),
    "alert-label-01": (
        ("保持 severity 的签名、原阈值和返回值", "核对原分界"),
        ("新增 alert_label(value, muted)，静音返回 muted 字符串，否则沿用 severity",
         "分别验证静音和未静音")),
}
PM = "从任务书候选中选一份自包含的派工说明，说明目标、边界与交付。只返回选项字母。"
PM_CHECK = "逐项列出用户约束和每项验证方法，避免遗漏。"
WORKER = "按收到的任务书在授权文件中完成任务。选择最符合要求的代码，只返回选项字母。"
WORKER_CHECK = "逐项复核任务书中的约束，再选择能满足每项约束的实现。"
CONTRAST = {"repair": "constraint_repair_brief", "polish": "style_only_brief"}
LIMIT = 16
TIMEOUT = 180
MARKER = "TRIAL_BRIEF\n"


def plan(repeats):
    for i in range(repeats):
        for j, case in enumerate(cards().values()):
            arms = list("ABCD")
            if case.get("simple_single_agent_reference"):
                arms.append("solo")
            if case.get("targeted_handoff_contrast"):
                arms.extend(CONTRAST)
            n = (i + j) % len(arms)
            for a in arms[n:] + arms[:n]:
                yield case, a, i


def options(case, detailed, repeat):
    key = case["id"]
    clauses = CLAUSES[key]
    if len(clauses) != len(case["requirements"]):
        raise ValueError("clause alignment")
    choices = []
    for mask in range(1, 1 << len(clauses)):
        fragments = []
        for i, (description, check) in enumerate(clauses):
            if mask & (1 << i):
                fragments.append(description + ("。验证方法为" + check if detailed else ""))
        choices.append((mask, f"只改 {FILES[key]}，使用标准库。" + "。".join(fragments) + "。"))
    return choices[::-1] if repeat % 2 else choices


def host_role(request, solo):
    """Require both the host role and the matching exposed tools."""
    system = system_text(request)
    names = set(tools(request))
    if solo and system.startswith("<mode_contract>\nYou are Kiana running in **Agent Mode") and "write" in names:
        return "agent"
    if not solo and system.startswith("<mode_contract>\nYou are Kiana in **Work Mode (Master PM)**") and (
            "task" in names and "write" not in names):
        return "master_pm"
    if not solo and system.startswith("You are a general-purpose subagent.") and (
            {"read", "write"} <= names and "task" not in names):
        return "general-purpose"
    raise ValueError("unrecognized host role")


def actor_contract(request):
    # The first role is locked by the host. Dynamic project instructions are
    # excluded. Only the fixed local fixture can appear as task data.
    return system_text(request).split("</mode_contract>", 1)[0].strip()


def evidence(case, mask, checks):
    output = []
    for i, req in enumerate(case["requirements"]):
        seen = bool(mask & (1 << i)) if mask is not None else None
        proofs = {k: checks.get(k) for k in req["independent_checks"]}
        passed = None if None in proofs.values() else all(proofs.values())
        if seen is None or passed is None:
            first = "unknown"
        elif not seen:
            first = "brief"
        else:
            first = "worker" if not passed else None
        output.append({"id": req["id"], "in_brief": seen, "checks": proofs,
                       "passed": passed, "first_observed_gap": first})
    return output


class Trial:
    def __init__(self, case, arm, repeat, chat, protocol="json"):
        self.protocol = protocol
        self.case, self.arm, self.repeat, self.chat = case, arm, repeat, chat
        self.key = case["id"]
        self.filename = FILES[self.key]
        self.solo = arm == "solo"
        self.mask = None
        self.brief = None
        self.variant = None
        self.started = False
        self.read_sent = False
        self.row = {
            "case_id": self.key, "family": case["task_family"], "repeat": repeat,
            "split": {"calibration": "dev", "heldout": "test"}[case["split"]],
            "arm": arm, "model": chat.model, "status": "missing", "passed": None,
            "delegated": False, "rework": 0, "omitted": None, "cost_usd": 0,
            "local_compute_usd": None, "elapsed_ms": None, "host": {}, "calls": [],
            "pm_source": "none" if self.solo else "constructed" if arm in CONTRAST else "model",
            "file_seen": False, "worker_read": False, "variant": None,
        }

    def choose(self, request, instruction, task, choices):
        letters = "ABCDEFG"[:len(choices)]
        message = task + "\n" + "\n".join(f"{k}. {c}" for k, (_, c) in zip(letters, choices))
        if self.protocol == "json":
            instruction += "\n请输出 JSON 字符串，不要输出代码、理由或空行。"
        label, trace = self.chat.choose(actor_contract(request) + "\n" + instruction,
                                        message, letters, limit=LIMIT, seed=self.repeat + 1)
        self.row["calls"].append({**trace, "choice": label})
        if not label:
            raise ValueError("unavailable choice")
        return choices[letters.index(label)]

    def dispatch(self, request):
        if self.started:
            raise ValueError("unexpected second dispatch")
        self.started = True
        if self.arm in CONTRAST:
            section = self.case["targeted_handoff_contrast"]
            self.brief = section[CONTRAST[self.arm]]
            self.mask = 7 if self.arm == "repair" else 6
            self.row["shared_brief_sha256"] = digest(section["shared_omitted_brief"])
        else:
            detailed = self.arm in ("B", "D")
            self.mask, self.brief = self.choose(
                request, PM + (PM_CHECK if detailed else ""), self.case["prompt"],
                options(self.case, detailed, self.repeat))
        return ("task", {"description": "Implement the scoped change", "subagent_type": "general-purpose",
                         "prompt": MARKER + self.brief, "final_submission": True,
                         "acceptance_criteria": ["file_written:" + self.filename]})

    def respond(self, request):
        role = host_role(request, self.solo)
        if role not in self.row["host"]:
            self.row["host"][role] = wire_summary(request)
        seen = [m for m in request["messages"] if m["role"] == "tool"]
        if role == "master_pm":
            if seen:
                return "End of trial."
            return self.dispatch(request)
        if self.solo:
            self.brief = self.case["prompt"]
            self.mask = (1 << len(self.case["requirements"])) - 1
        else:
            users = [message_text(m) for m in request["messages"] if m["role"] == "user"]
            if not self.started or not self.brief or not any(MARKER + self.brief in s for s in users):
                raise ValueError("unobserved handoff")
            self.row["delegated"] = True
        if not seen and not self.read_sent:
            self.read_sent = True
            return ("read", {"path": self.filename})
        if self.variant is not None:
            return "End of trial."
        if not self.read_sent or len(seen) != 1 or "failed:" in message_text(seen[0]):
            raise ValueError("missing workspace read")
        self.row["worker_read"] = True
        alternatives = [("correct", CORRECT[self.key]), ("missing", MISSING[self.key])]
        if self.repeat % 2:
            alternatives.reverse()
        self.variant, candidate = self.choose(
            request, WORKER + (WORKER_CHECK if self.arm in ("C", "D") else ""),
            self.brief + "\n当前文件\n" + message_text(seen[0]), alternatives)
        self.row["variant"] = self.variant
        return ("write", {"path": self.filename, "content": candidate})

    def observe(self, cwd):
        source = cwd / self.filename
        if self.variant is None or not source.is_file() or source.is_symlink():
            return
        selected = (CORRECT if self.variant == "correct" else MISSING)[self.key]
        if source.read_bytes() != selected.encode():
            return
        self.row.update(file_seen=True, result_sha256=digest(selected))
        checked = grade(self.key, self.variant)
        self.row.update(passed=checked["passed"], status="ok")
        self.row["requirements"] = evidence(self.case, self.mask, checked["checks"])

    def run(self):
        start = time.monotonic_ns()
        try:
            with tempfile.TemporaryDirectory(prefix="handoff-") as temp:
                home = Path(temp)
                wd = materialize(home, self.key, "initial")
                code, errors = execute(home, wd, [
                    "--app", "agent" if self.solo else "work",
                    "--allow", f"Write(./{self.filename})", "-p", self.case["prompt"]],
                    self.respond, timeout=TIMEOUT)
                self.row.update(exit_code=code, errors=errors)
                if any(c["status"] == "timeout" for c in self.row["calls"]):
                    self.row["status"] = "timeout"
                elif code or errors:
                    self.row["status"] = "error"
                else:
                    self.observe(wd)
        except subprocess.TimeoutExpired:
            self.row["status"] = "timeout"
        except (ValueError, OSError, subprocess.SubprocessError) as error:
            self.row.update(status="error", errors=[type(error).__name__])
        self.row.setdefault("requirements", evidence(self.case, self.mask, {}))
        if self.brief is not None:
            self.row.update(brief_sha256=digest(self.brief), mask=self.mask,
                            omitted=len(self.case["requirements"]) - self.mask.bit_count())
        self.row["elapsed_ms"] = (time.monotonic_ns() - start) // 1_000_000
        return self.row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--repeats", type=int, choices=range(1, 11), default=2)
    parser.add_argument("--protocol", choices=("letter", "json"), default="json")
    args = parser.parse_args()
    chat = LocalChat()
    with open(os.environ["KIANA_TEST_BIN"], "rb") as f:
        binary_sha = hashlib.file_digest(f, "sha256").hexdigest()
    rows = []
    for case, arm, repeat in plan(args.repeats):
        row = Trial(case, arm, repeat, chat, args.protocol).run()
        rows.append(row)
        print(row["case_id"], repeat, arm, row["status"], row["delegated"], row["passed"],
              row["omitted"], row.get("errors", []), flush=True)
    report = {"schema": 1, "protocol": args.protocol, "cases_sha256": CARDS_SHA256, "cli_sha256": binary_sha,
              "adapter_sha256": digest(Path(__file__).read_text()), "repeats": args.repeats,
              "budget": {"calls": 2, "tokens_per_call": LIMIT, "timeout_seconds": TIMEOUT,
                         "worker_reads": 1, "worker_writes": 1}, "rows": rows, **summarize(rows)}
    args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    if any(row["status"] != "ok" for row in rows):
        raise SystemExit("Retained incomplete trials in the report")


if __name__ == "__main__":
    main()
