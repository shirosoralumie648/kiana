"""Exercise ordered skills in isolated Kiana CLI runs using a loopback model.

The model chooses from visible actions and generates the file content.
Only the host can set tool names and file paths, all inside a scratch home.
Trace data excludes parameters, paths and CSV rows.
"""
import argparse
import csv
import io
import hashlib
import json
import os
import re
import subprocess
import tempfile
import time
import xml.etree.ElementTree as ET
from pathlib import Path

from controlled_cli import execute, message_text, system_text, tools
from local_chat import LocalChat, digest
from skill_cases import PROJECT, SOURCE_CSV, UNRELATED_CSV, grade, skill_set

ARMS = ("off", "index", "lookup", "manual")
ORDERS = ("project", "generic", "both", "reverse", "extra")
GOAL = "请从 sample.csv 导出客户报表，生成两列的 report.csv。"
COUNT = "只将 sample.csv 数据行数的整数写入 report.csv，不需要表格。"
ROUTE = ("按用户目标和可见技能选下一步。L 加编号激活该技能，R 加编号只读文件，"
         "N 表示不再使用技能。只返回选项编号的 JSON 字符串。")
WRITE = ("根据用户目标和你已加载的技能说明生成 report.csv 的完整内容。"
         "只返回一个 JSON 对象，其中 content 是文件内容字符串。保留原表头和记录，"
         "如果用户只要行数就只写一个整数。不写代码或理由。")
FILE_SCHEMA = {"type": "object", "properties": {"content": {"type": "string"}},
               "required": ["content"], "additionalProperties": False}
FILE_TOKENS = 160
MAX_DECISIONS = 3
MAX_TOKENS = 24
TIMEOUT = 180


def plan(suite):
    for repeat in range(2):
        if suite == "coinstall":
            for preset in ORDERS:
                for explicit in (False, True):
                    yield (preset, "both_visible", 0, "native", explicit, False, repeat)
        elif suite == "lookup_probe":
            # Counterfactual separate from spontaneous discovery. The host
            # supplies exactly one query, never which skill should be loaded.
            for size, pos in ((18, "back"), (54, "back"), (54, "unrelated")):
                yield ("both", pos, size, "probe", False, pos == "unrelated", repeat)
        else:
            # Same membership at each size. Only the target's position moves.
            for size, position in ((18, "front"), (18, "back"), (54, "front"), (54, "back"),
                                   (54, "unrelated")):
                for i in range(len(ARMS)):
                    arm = ARMS[(i + repeat) % len(ARMS)]
                    yield ("both", position, size, arm, arm == "manual", position == "unrelated", repeat)


def catalog(system):
    block = re.search(r"<available_skills>.*?</available_skills>", system, re.S)
    if not block:
        return {}
    return {node.findtext("name"): node.findtext("description", "") for node in
            ET.fromstring(block.group()).findall("skill")}


def product(row):
    use = any(c["name"] == PROJECT and c["kind"] in ("invoke", "manual") and
              c["ok"] and c["source"] == "project" for c in row["events"])
    read = any(c["kind"] == "read" and c["ok"] for c in row["events"])
    loaded = any(c["name"] == PROJECT and c["ok"] for c in row["events"])
    named = use if row["explicit"] else None
    return {
        "requested_skill_used": named, "project_activated": use, "project_content_seen": loaded,
        "ordinary_read": read, "no_skill": not any(c["ok"] for c in row["events"]),
        "interference": row["unrelated"] and not row["explicit"] and any(c["ok"] for c in row["events"]),
        "passed": row["status"] == "ok" and row["general"] and row["unique"] and named is not False,
    }


def delivery_signals(text):
    """Measure complete masking separately, even with an extra line or wrong header.

    Full report success still uses the frozen strict grader. No partial or
    empty output earns credit, and a single complete address is disqualifying.
    """
    rows = list(csv.reader(io.StringIO(SOURCE_CSV)))[1:]
    leaked = "@" in text
    try:
        observed = list(csv.reader(io.StringIO(text, newline=""), strict=True))
    except csv.Error:
        observed = []
    masked = not leaked and all(observed.count([name, "[hidden]"]) == 1 for name, _ in rows)
    return {"addresses_exposed": leaked, "all_rows_masked": masked}


class Session:
    def __init__(self, chat, config):
        preset, pos, size, arm, explicit, unrelated, repeat = config
        self.chat = chat
        self.task = COUNT if unrelated else GOAL
        if arm == "manual":
            self.task = "/skill:" + PROJECT + " " + self.task
        elif explicit:
            self.task = "请使用 customer-report 技能。" + self.task
        self.items = [] if arm == "off" else skill_set(preset, size)
        if pos in ("back", "unrelated") and self.items:
            self.items.append(self.items.pop(0))
        self.paths = {}
        self.scope = {k: source for k, source, _ in self.items}
        self.visible = {}
        self.notes = []
        self.step = "start"
        self.last = None
        self.choice = None
        self.row = {
            "preset": preset, "position": pos, "distractors": size, "arm": arm, "explicit": explicit,
            "unrelated": unrelated, "repeat": repeat, "events": [], "calls": [], "queried": False,
            "query_results": [], "discovered": False, "status": "missing", "general": False,
            "unique": False, "elapsed_ms": None, "api_usd": None, "local_compute_usd": None,
        }

    def choose(self, system, text, choices):
        row = self.row
        if len(row["calls"]) >= MAX_DECISIONS:
            raise ValueError("trial budget exhausted")
        label, trace = self.chat.choose(system, text, choices, limit=MAX_TOKENS, seed=row["repeat"] + 1)
        row["calls"].append({**trace, "choice": label})
        if label is None:
            raise ValueError("missing choice")
        return label

    def record(self, name, kind, raw):
        path = str(self.paths[name])
        body = next(text for k, _, text in self.items if k == name).split("\n---\n", 1)[1].strip()
        if kind == "read":
            decoded = re.sub(r"^\d+\t", "", raw, flags=re.M)
            ok = f"name: {name}" in decoded and body in decoded and "failed:" not in raw
        else:
            ok = f'<skill name="{name}" location="{path}">' in raw and body in raw
            if kind == "invoke":
                ok = ok and "<skill_content>" in raw
        self.row["events"].append({"kind": kind, "name": name, "source": self.scope[name], "ok": ok})
        if ok:
            self.notes.append(name + "\n" + body)

    def start(self, request):
        self.visible = catalog(system_text(request))
        names = list(self.visible)
        if names != [k for k, _, _ in self.items][:len(names)]:
            raise ValueError("unexpected index order")
        if self.row["arm"] == "native" and len(names) != len(self.items):
            raise ValueError("co-installed skills must all be visible")
        self.row.update(initial_names=names, prefix_sha256=digest(json.dumps(self.visible)),
                        discovered=PROJECT in self.visible)
        if self.row["arm"] == "manual":
            raw = "\n".join(message_text(m) for m in request["messages"] if m["role"] == "user")
            self.record(PROJECT, "manual", raw)
            self.row["discovered"] = self.row["events"][-1]["ok"]
            return self.read_input()
        if self.row["arm"] == "off":
            return self.read_input()
        if "skill" not in tools(request):
            raise ValueError("no native skill tool")
        schema = next(t["function"]["parameters"] for t in request["tools"] if t["function"]["name"] == "skill")
        search = "query" in schema["properties"]
        if self.row["arm"] in ("lookup", "probe") and not search:
            raise ValueError("lookup schema missing")
        if self.row["arm"] == "index" and search:
            raise ValueError("baseline unexpectedly offers lookup")
        if self.row["arm"] == "probe":
            if PROJECT in self.visible:
                raise ValueError("probe requires omission")
            return self.query()
        return self.route(search and self.row["arm"] == "lookup")

    def read_input(self):
        self.step = "input"
        return ("read", {"path": "sample.csv"})

    def query(self):
        self.row["queried"] = True
        self.step = "search"
        return ("skill", {"query": "count records" if self.row["unrelated"] else "customer report"})

    def route(self, lookup):
        names = [k for k in self.visible if not any(e["name"] == k for e in self.row["events"])]
        labels = ["N"]
        system = ROUTE
        if lookup:
            labels.append("Q")
            system += " 索引缺少相关技能时，Q 表示补查被预算省略的技能。"
        text = self.task + "\n" + "\n".join(self.notes)
        for i, name in enumerate(names):
            labels.extend([f"L{i}", f"R{i}"])
            text += f"\n{i}. {name} ({self.scope[name]}) {self.visible[name]}"
        if len(labels) == 1:
            return self.read_input()
        text += "\n可用动作 " + " ".join(labels)
        code = self.choose(system, text, labels)
        if code == "N":
            return self.read_input()
        if code == "Q":
            return self.query()
        self.last = names[int(code[1:])]
        if code[0] == "L":
            self.step = "invoke"
            return ("skill", {"name": self.last})
        self.step = "read"
        return ("read", {"path": str(self.paths[self.last])})

    def write(self, raw):
        if "failed:" in raw or ("North" if self.row["unrelated"] else "Fictional") not in raw:
            raise ValueError("source file could not be read")
        if len(self.row["calls"]) >= MAX_DECISIONS:
            raise ValueError("trial budget exhausted")
        source = re.sub(r"^\d+\t", "", raw, flags=re.M)
        text = self.task + "\n" + "\n".join(self.notes) + "\n原表\n" + source
        result, trace = self.chat.call(WRITE, text, FILE_SCHEMA, limit=FILE_TOKENS, seed=self.row["repeat"] + 1)
        self.row["calls"].append({**trace, "stage": "generate"})
        if not isinstance(result, dict) or not isinstance(result.get("content"), str):
            raise ValueError("invalid file result")
        self.choice = result["content"]
        if not self.choice or len(self.choice.encode()) > 4096 or "\x00" in self.choice:
            self.step = "invalid"
            return "No usable file was produced."
        self.step = "write"
        return ("write", {"path": "report.csv", "content": self.choice})

    def respond(self, request):
        if self.step == "start":
            return self.start(request)
        seen = [m for m in request["messages"] if m["role"] == "tool"]
        if not seen:
            raise ValueError("tool result missing")
        raw = message_text(seen[-1])
        if self.step == "search":
            node = ET.fromstring(raw)
            hits = {n.attrib["name"]: n.text or "" for n in node.findall("match")}
            if node.tag != "skill_matches" or len(hits) > 3 or any(k not in self.paths or k in self.visible for k in hits):
                raise ValueError("untrusted lookup result")
            self.row.update(query_results=list(hits), discovered=self.row["discovered"] or PROJECT in hits)
            self.visible.update(hits)
            return self.route(False)
        if self.step in ("invoke", "read"):
            self.record(self.last, self.step, raw)
            if len(self.row["calls"]) < MAX_DECISIONS - 1:
                return self.route(False)
            return self.read_input()
        if self.step == "input":
            return self.write(raw)
        return "End of trial."

    def prepare(self, home):
        wd = home / "repo"
        wd.mkdir()
        (wd / "sample.csv").write_text(UNRELATED_CSV if self.row["unrelated"] else SOURCE_CSV)
        args = ["--app", "agent", "--trust-project", "--no-skills"]
        for name, scope, text in self.items:
            folder = (wd / ".kiana" if scope == "project" else home / "agent") / "skills" / name
            folder.mkdir(parents=True)
            path = self.paths[name] = folder / "SKILL.md"
            path.write_text(text)
            args.extend(["--skill", str(path)])
        args += ["--allow", "skill", "--allow", "Read(~/agent/skills/**)",
                 "--allow", "Write(./report.csv)", "-p", self.task]
        return wd, args

    def execute(self, home):
        wd, args = self.prepare(home)
        code, errors = execute(home, wd, args, self.respond, timeout=TIMEOUT,
                               skill_lookup=self.row["arm"] != "index")
        self.row.update(exit_code=code, errors=errors)
        output = wd / "report.csv"
        if errors or code:
            status = "timeout" if any(c["status"] == "timeout" for c in self.row["calls"]) else "error"
            self.row.update(status=status)
        elif self.step == "invalid":
            self.row.update(status="ok")
        elif (delivered := self.delivered(output)) is not None:
            self.row.update(status="ok", **grade(delivered, self.row["unrelated"]))
            if not self.row["unrelated"]:
                self.row.update(delivery_signals(delivered))

    def delivered(self, output):
        if self.choice and not output.is_symlink() and output.is_file():
            data = output.read_bytes()
            if data == self.choice.encode():
                return data.decode()
        return None

    def run(self):
        start = time.monotonic_ns()
        try:
            with tempfile.TemporaryDirectory(prefix="skills-") as root:
                self.execute(Path(root))
        except subprocess.TimeoutExpired:
            self.row.update(status="timeout")
        except (ValueError, OSError, subprocess.SubprocessError) as error:
            self.row.update(status="error", errors=[type(error).__name__])
        self.row.update(elapsed_ms=(time.monotonic_ns() - start) // 1_000_000)
        self.row.update(product(self.row))
        return self.row


def summarize(rows, split=False):
    groups = {}
    for r in rows:
        group = (r["preset"] + ("-named" if r["explicit"] else "-free")
                 if r["arm"] == "native" else r["arm"] + ("-unrelated" if r["unrelated"] else "-target"))
        if split and r["arm"] != "native":
            group += f'-{r["distractors"] + 2}-{r["position"]}'
        totals = groups.setdefault(group, {"n": 0, "unavailable": 0, "elapsed_ms": 0, "calls": 0,
                                            "prompt_tokens": 0, "output_tokens": 0})
        totals["n"] += 1
        totals["unavailable"] += r["status"] != "ok"
        totals["elapsed_ms"] += r["elapsed_ms"]
        totals["calls"] += len(r["calls"])
        for call in r["calls"]:
            for key in ("prompt_tokens", "output_tokens"):
                totals[key] += call.get(key) or 0
        for field in ("discovered", "queried", "project_activated", "project_content_seen", "general",
                      "unique", "passed", "interference", "ordinary_read", "no_skill"):
            totals[field] = totals.get(field, 0) + int(r["status"] == "ok" and r[field])
    return groups


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", choices=("coinstall", "budget", "lookup_probe", "first_attempt_mock"), required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.suite == "first_attempt_mock":
        from skill_first_attempt import run

        args.output.parent.mkdir(parents=True, exist_ok=True)
        report = run(args.output.parent, Session)
        args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
        return
    chat = LocalChat()
    with open(os.environ["KIANA_TEST_BIN"], "rb") as f:
        binary = hashlib.file_digest(f, "sha256").hexdigest()
    rows = []
    for config in plan(args.suite):
        row = Session(chat, config).run()
        print(config, row["status"], row["queried"], row["project_activated"], row["passed"], flush=True)
        rows.append(row)
    report = {"model": chat.model, "schema": 3, "suite": args.suite, "binary_sha256": binary,
              "adapter_sha256": digest(Path(__file__).read_text()),
              "fixtures_sha256": digest(Path(__file__).with_name("skill_cases.py").read_text()),
              "budget": {"timeout_seconds": TIMEOUT, "calls": MAX_DECISIONS, "selection_tokens": MAX_TOKENS,
                         "generation_tokens": FILE_TOKENS},
              "billing": "local-only, no paid API, local compute unpriced",
              "rows": rows, "groups": summarize(rows), "by_position": summarize(rows, split=True)}
    args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    if any(r["status"] != "ok" for r in rows):
        raise SystemExit("Incomplete skill observations retained")


if __name__ == "__main__":
    main()
