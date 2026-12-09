"""Read-only, content-minimized observations for an already claimed Kiana ablation trial."""
from collections import defaultdict
from datetime import datetime
from decimal import Decimal
import hashlib
import json
import math
import os
from pathlib import Path
import re
import stat
import uuid

from arms import BASE_TOOLS, DELEGATE, DELEGATION_TOOLS, PLAIN
from review_inference import trace_review
from wiretap_cost import TURN


def digest(data):
    return hashlib.sha256(data).hexdigest()


def session_id(value):
    try:
        canon = str(uuid.UUID(value))
        return canon if canon == value else None
    except (TypeError, ValueError, AttributeError):
        return None


def number(value):
    return value if type(value) in (int, float) and math.isfinite(value) and value >= 0 else None


def stamp(value):
    if isinstance(value, str):
        try:
            d = datetime.fromisoformat(value.replace("Z", "+00:00"))
            return d.isoformat() if d.tzinfo else None
        except ValueError:
            pass
    return None


def tool_name(value):
    if not isinstance(value, str) or not value:
        return None
    if value in BASE_TOOLS + DELEGATION_TOOLS:
        return value
    return "other-sha256:" + digest(value.encode())


def safe_tree(root, path):
    """The actor has exited. Reject links, other mounts, and non-regular evidence."""
    path = Path(path)
    current = root
    if not root.is_dir() or root.is_symlink():
        return False
    def mount_id(p):
        fd = os.open(p, os.O_PATH | os.O_NOFOLLOW)
        try:
            info = Path(f"/proc/self/fdinfo/{fd}").read_text()
            return re.search(r"^mnt_id:\s*(\d+)$", info, re.M).group(1)
        finally:
            os.close(fd)
    device, mount = root.stat().st_dev, mount_id(root)
    for part in path.relative_to(root).parts:
        current = current / part
        if not current.exists() or current.is_symlink():
            return False
        st = current.lstat()
        if st.st_dev != device or mount_id(current) != mount or (not stat.S_ISDIR(st.st_mode) and
                                 not (stat.S_ISREG(st.st_mode) and st.st_nlink == 1)):
            return False
    return True


def objects(path):
    with path.open(encoding="utf-8") as stream:
        for raw in stream:
            item = json.loads(raw)
            if not isinstance(item, dict):
                raise ValueError("unexpected JSONL entry")
            yield item


def file_hash(path):
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def attested_turns(trial, track):
    p = trial / ("strict-receipt.json" if track == "switch" else "actor-outcome.json")
    if not safe_tree(trial, p):
        return []
    obj = json.loads(p.read_bytes())
    turns = obj.get("turns", []) if track == "switch" else [obj.get("turn")]
    return [t for t in turns if isinstance(t, dict) and t.get("channel") == "main"
            and t.get("product") == "kiana" and session_id(t.get("session_id"))]


def transcript_files(trial, directory, unknown):
    if not safe_tree(trial, directory):
        unknown.add("native_transcripts_missing_or_unsafe")
        return
    for root, dirs, names in os.walk(directory, followlinks=False):
        base = Path(root)
        for name in list(dirs):
            if not safe_tree(trial, base / name):
                dirs.remove(name)
                unknown.add("unsafe_native_evidence")
        for name in sorted(names):
            p = base / name
            if p.suffix != ".jsonl":
                continue
            if safe_tree(trial, p):
                yield p
            else:
                unknown.add("unsafe_native_evidence")


def native_observations(trial, track, unknown):
    home = trial / "actor/home"
    root = home / ".kiana/agent"
    turns = attested_turns(trial, track)
    main = {t["session_id"] for t in turns}
    sessions, by_call, sources, links, compactions, focus, evidence = {}, defaultdict(set), [], set(), [], [], {}
    results = defaultdict(set)
    responses = defaultdict(list)
    def parse(path):
        entries = objects(path)
        header = next(entries, {})
        sid = session_id(header.get("id"))
        if header.get("type") != "session" or not sid:
            raise ValueError("unknown session header")
        rel = "/eval-home/" + path.relative_to(home).as_posix()
        evidence[rel] = sid
        sessions[sid] = session_id(header.get("parentSession"))
        for item in entries:
            typ, custom = item.get("type"), item.get("customType")
            data = item.get("data") or {}
            if typ == "message":
                message = item.get("message") or {}
                if message.get("role") == "assistant" and isinstance(message.get("content"), list):
                    reply_id, model = message.get("responseId"), message.get("model")
                    if isinstance(reply_id, str) and reply_id and isinstance(model, str):
                        responses[(reply_id, model)].append(sid)
                    for block in message["content"]:
                        if isinstance(block, dict) and block.get("type") == "toolCall" and isinstance(block.get("id"), str):
                            by_call[(block["id"], tool_name(block.get("name")))].add(sid)
                elif message.get("role") == "toolResult" and isinstance(message.get("toolCallId"), str):
                    results[(message["toolCallId"], tool_name(message.get("toolName")))].add(sid)
            elif typ == "custom" and custom in ("kiana.subagent.spawned", "kiana.subagent.link"):
                parent, child = session_id(data.get("parentSessionId")), session_id(data.get("childSessionId"))
                if parent and child and parent != child and sid == (parent if custom.endswith("spawned") else child):
                    links.add((parent, child))
                else:
                    unknown.add("invalid_child_link")
            elif typ == "compaction" or (typ == "custom" and custom == "kiana.work.context_checkpoint"):
                compactions.append({"session_id": sid, "type": custom or typ, "at": stamp(item.get("timestamp"))})
            elif typ == "custom" and custom == "kiana.work.focus":
                wid = data.get("workId")
                if re.fullmatch(r"[0-9]{1,19}", str(wid)):
                    focus.append({"session_id": sid, "work_id": str(wid), "at": stamp(item.get("timestamp"))})
        return sid
    for p in transcript_files(trial, root / "sessions", unknown):
        try:
            sid = parse(p)
            sources.append({"session_id": sid, "relative_path_sha256": digest(p.relative_to(trial).as_posix().encode()),
                            "sha256": file_hash(p)})
        except (OSError, ValueError, TypeError, AttributeError):
            unknown.add("unreadable_native_transcript")
    # parentSession also appears on user-created forks. A native spawn/link record
    # is required to identify a worker, and its header must agree if available.
    if any(sessions[c] not in (None, p) for p, c in links if c in sessions):
        unknown.add("inconsistent_child_session_header")
    links = {(p, c) for p, c in links if c not in sessions or sessions[c] in (None, p)}
    reachable = set(main)
    while True:
        new = {child for parent, child in links if parent in reachable} - reachable
        if not new:
            break
        reachable.update(new)
    if len(main) != 1 or not main <= sessions.keys():
        unknown.add("main_session_evidence_incomplete")
    if set(sessions) - reachable or reachable - sessions.keys():
        unknown.add("unlinked_or_missing_native_session")
    children = sorted((p, s) for p, s in links if p in reachable)
    return {"main": main, "turns": turns, "children": children, "reachable": reachable, "by_call": by_call, "paths": evidence,
            "compactions": compactions, "focus": focus, "sources": sources, "root": root,
            "tool_results": results, "responses": responses}


def apply_delta(doc, op):
    code, path, *rest = op
    if code not in ("s", "d") or not isinstance(path, list) or not path:
        raise ValueError("unsupported durable delta")
    dest = doc
    for k in path[:-1]:
        dest = dest[k]
    if code == "s" and len(rest) == 1:
        dest[path[-1]] = rest[0]
    elif code == "d" and not rest:
        del dest[path[-1]]
    else:
        raise ValueError("invalid durable delta")


def work_records(trial, native, unknown):
    """Replay only committed Work ledger documents. An unrecognized revision stays unknown."""
    ledger = native["root"] / "continuity/work"
    runs, files = {}, []
    if not safe_tree(trial, ledger):
        return runs, files
    for owner in sorted(ledger.iterdir()):
        index = owner / "main.jsonl"
        if not safe_tree(trial, index):
            unknown.add("work_ledger_missing_or_unsafe")
            continue
        try:
            commits = set()
            for row in objects(index):
                if row["format"] != 1 or row["type"] != "commit":
                    raise ValueError("unknown commit")
                for w in row["writes"]:
                    did = w.get("id", (w.get("record") or {}).get("id"))
                    if type(did) is int and w["type"] in ("document.create", "document.change"):
                        commits.add((did, row["seq"], w["ordinal"]))
            files.append(file_hash(index))
            applied = set()
            for p in sorted(owner.glob("doc-*.jsonl")):
                if not safe_tree(trial, p):
                    raise ValueError("unsafe document")
                doc = {}
                for row in objects(p):
                    q = row["payload"]
                    key = q["id"], row["seq"], row["ordinal"]
                    if key not in commits:
                        continue
                    if row["type"] != "record" or q["type"] != "document" or key in applied:
                        raise ValueError("invalid durable record")
                    applied.add(key)
                    content = q["content"]
                    if content["kind"] == "base":
                        doc = content["value"]
                    elif content["kind"] == "delta":
                        for op in content["ops"]:
                            apply_delta(doc, op)
                    else:
                        raise ValueError("unknown durable revision")
                files.append(file_hash(p))
                records = list(doc.get("records", {}).values())
                for work in doc.get("works", {}).values():
                    records.extend(work.get("runs", {}).values())
                for rec in records:
                    parent = session_id(rec.get("parentSessionId"))
                    run = str(rec.get("runId", ""))
                    if parent not in native["reachable"] or not run.startswith("run-") or not session_id(run[4:]):
                        unknown.add("unattributed_work_run")
                        continue
                    state = rec["state"]
                    result = state.get("result", {})
                    child = native["paths"].get(result.get("sessionFile") or state.get("sessionFile"))
                    valid = (state.get("status") == "terminal" and result.get("runId") == run and
                             str(result.get("workId")) == str(rec.get("workId")))
                    start, end = result.get("startedAtMs"), result.get("finishedAtMs")
                    if not(valid and type(start) is int and type(end) is int and 0 < start <= end):
                        start = end = None
                    item = {"run_id": run, "parent_session_id": parent, "child_session_id": child,
                            "work_run_started_at_ms": start, "work_run_finished_at_ms": end,
                            "started_at_ms": start if (parent, child) in native["children"] else None,
                            "finished_at_ms": end if (parent, child) in native["children"] else None}
                    if run in runs and runs[run] != item:
                        unknown.add("conflicting_work_run")
                        item["started_at_ms"] = item["finished_at_ms"] = None
                    runs[run] = item
            if commits != applied:
                unknown.add("incomplete_work_ledger")
        except (OSError, ValueError, KeyError, IndexError, TypeError, AttributeError):
            unknown.add("incomplete_work_ledger")
    return runs, files


def read_wire(cell, context, wire, native, unknown, deviations):
    tag = wire["tag"]
    folder = context.trace_root / tag
    if not safe_tree(context.trace_root, folder):
        unknown.add("wiretap_missing_or_unsafe")
        return wire
    for p in sorted(folder.iterdir()):
        if not TURN.fullmatch(p.name):
            continue
        if not safe_tree(context.trace_root, p):
            unknown.add("unsafe_wiretap_artifact")
            return wire
        wire["artifacts"].append({"name": p.name, "bytes": p.stat().st_size, "sha256": file_hash(p)})
    catalog = context.native.MODEL_CATALOG
    raw = catalog.read_bytes()
    if digest(raw) != context.registration["helpers"]["switch_primary"]["adapters/harbor/gateway_models.json"]:
        raise ValueError("registered profile catalog changed")
    profiles = json.loads(raw, parse_float=Decimal, parse_int=Decimal)
    rev = trace_review(folder, cell["model"], "high", profiles)
    wire["profile_review"] = {k: rev[k] for k in ("review_issues", "generation", "count_tokens", "unknown_endpoint_requests")}
    if not rev["generation"]["requests"]:
        unknown.add("no_generation_request")
    for row in rev["requests"]:
        turn = row["turn"]
        def obj(ext):
            f = folder / (turn + ext)
            return json.loads(f.read_bytes()) if f.exists() else {}
        req, meta = obj(".req.json"), obj(".meta.json")
        resp = meta.get("response_summary") or obj(".resp.summary.json")
        calls = resp.get("tool_calls")
        offers = req.get("tools")
        names = [tool_name(t.get("name") or (t.get("function") or {}).get("name")) for t in offers
                 if isinstance(t, dict)] if isinstance(offers, list) else None
        called = [tool_name(t.get("name")) for t in calls if isinstance(t, dict)] if isinstance(calls, list) else None
        owners, methods = set(), []
        if calls:
            matches = [native["by_call"].get((t.get("id"), tool_name(t.get("name"))), set())
                       for t in calls if isinstance(t, dict)]
            if matches and len(matches) == len(calls) and all(len(m) == 1 for m in matches):
                owners = set.union(*matches)
                methods.append("transcript_tool_call_ids")
        # Some providers include an exact message/response ID. The original gateway
        # usually retains only an unrelated HTTP request ID and character counts.
        # Neither a time window nor those counts establishes ownership.
        if row["kind"] == "generation":
            response_ids = [resp.get(k) for k in ("id", "response_id")]
            response_ids.extend(v for k, v in (meta.get("response_headers") or {}).items()
                                if k.lower() in ("x-request-id", "request-id"))
            exact = {owner for value in response_ids if isinstance(value, str) and value
                     for found in [native["responses"].get((value, resp.get("model")), [])]
                     if len(found) == 1 for owner in found}
            if exact:
                owners.update(exact)
                methods.append("transcript_response_id")
        sid = next(iter(owners)) if len(owners) == 1 and owners <= native["reachable"] else None
        role = ("main" if sid in native["main"] else "child") if sid else None
        if row["kind"] == "generation":
            if not role:
                unknown.add("generation_session_unattributed")
            if not row["request_model_match"] and req.get("model"):
                deviations.add("generation_requested_different_model")
            if not row["returned_model_match"] and resp.get("model"):
                deviations.add("generation_returned_different_model")
            if role == "main" and row["effort"] not in ("high", None):
                deviations.add("main_effort_mismatch")
            if role == "main" and row["effort"] is None:
                unknown.add("main_effort_missing")
            if names is None or None in names or called is None or None in called:
                unknown.add("tool_evidence_incomplete")
            if cell["arm"] != DELEGATE and set(DELEGATION_TOOLS) & set((names or []) + (called or [])):
                deviations.add("native_delegation_offered_or_called_while_disabled")
            if role == "main" and names is not None:
                expected = set(BASE_TOOLS + (DELEGATION_TOOLS if cell["arm"] == DELEGATE else ()))
                if expected != set(names):
                    deviations.add("main_offered_tools_mismatch")
        issues = set(row["issues"]) - {"generation_effort_missing_or_mismatch"}
        if issues:
            unknown.add("incomplete_or_deviant_gateway_record")
        end, ms = number(meta.get("timestamp_unix")), number(meta.get("duration_ms"))
        usage = resp.get("reported_usage") or {}
        counters = {k: number(usage[k]) for k in ("input_tokens", "output_tokens", "cache_read_input_tokens",
                    "cache_creation_input_tokens", "total_tokens") if k in usage}
        executed = [tool_name(t.get("name")) for t in calls or [] if isinstance(t, dict) and sid
                    and sid in native["tool_results"].get((t.get("id"), tool_name(t.get("name"))), set())]
        wire["requests"].append({**row, "http_status": row["http_status"] if type(row["http_status"]) is int else None,
                                 "request_model": req.get("model") if req.get("model") in profiles else None,
                                 "returned_model": resp.get("model") if resp.get("model") in profiles else None,
                                 "ended_unix": end, "duration_ms": ms, "ttft_ms": number(meta.get("ttft_ms")),
                                 "provider_tokens": counters or None, "offered_tools": names,
                                 "called_tools": called, "native_tool_results_observed": executed if sid else None,
                                 "session_id": sid, "session_role": role,
                                 "attribution": "+".join(methods) if sid else None})
    current = {p.name for p in folder.iterdir() if TURN.fullmatch(p.name)}
    if current != {a["name"] for a in wire["artifacts"]} or any(
        not safe_tree(context.trace_root, folder / a["name"]) or file_hash(folder / a["name"]) != a["sha256"]
        for a in wire["artifacts"]
    ):
        unknown.add("wiretap_changed_during_observation")
    if not any(r["kind"] == "generation" and r["session_role"] == "main" for r in wire["requests"]):
        unknown.add("no_attributed_main_generation")
    return wire


def collect(cell, context, trial_dir):
    trial = Path(trial_dir)
    tag = "kiana__" + cell["trial_id"]
    if (not re.fullmatch(r"[0-9a-f]{64}", cell["trial_id"]) or trial.name != cell["trial_id"]
            or cell not in context.registration["ledger"]["trials"]):
        raise ValueError("wrong observation identity")
    if trial.resolve() != (context.data_root / context.registration["result_root"] / cell["result_dir"]).resolve():
        raise ValueError("wrong observation directory")
    unknown, deviations = set(), set()
    native = native_observations(trial, cell["track"], unknown)
    if len(native["main"]) > 1:
        deviations.add("native_main_session_changed")
    turns = native["turns"]
    ids = defaultdict(set)
    for i, t in enumerate(turns):
        if type(t.get("resumed")) is not bool:
            unknown.add("main_resume_evidence_missing")
        elif t["resumed"] != (i > 0):
            deviations.add("native_resume_changed")
        if "work_id" not in t:
            unknown.add("native_work_focus_unobserved")
        elif t["work_id"] is None:
            if cell["arm"] != PLAIN:
                deviations.add("native_work_focus_absent")
        elif type(t["work_id"]) is int and t["work_id"] > 0:
            if cell["arm"] == PLAIN:
                deviations.add("native_work_focus_in_plain_arm")
            ids[t.get("work") if cell["track"] == "switch" else "A"].add(t["work_id"])
        else:
            unknown.add("native_work_focus_unobserved")
    if any(len(s) > 1 for s in ids.values()) or (ids.get("A", set()) & ids.get("B", set())):
        deviations.add("native_work_identity_changed_or_collapsed")
    runs, ledger_files = work_records(trial, native, unknown)
    wire = {"tag": tag, "artifacts": [], "requests": [], "profile_review": None, "paid_total_usd": None}
    try:
        read_wire(cell, context, wire, native, unknown, deviations)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, ArithmeticError):
        # Malformed third-party metadata may include credentials in exception strings.
        unknown.add("unusable_wiretap_or_catalog")
    children = {c for _, c in native["children"]}
    if cell["arm"] != DELEGATE and (children or runs):
        deviations.add("native_child_or_run_in_disabled_arm")
    parent_run = defaultdict(set)
    for r in runs.values():
        parent_run[r["child_session_id"]].add(r["run_id"])
    for r in runs.values():
        ids = parent_run[r["parent_session_id"]]
        r["parent_run_id"] = next(iter(ids)) if len(ids) == 1 else None
    complete = [r for r in runs.values() if r["started_at_ms"] is not None]
    edges = sorted((t, n) for r in complete if r["started_at_ms"] < r["finished_at_ms"]
                   for t, n in ((r["started_at_ms"], 1), (r["finished_at_ms"], -1)))
    active = peak = 0
    for _, delta in edges:
        active += delta
        peak = max(active, peak)
    gen = [r for r in wire["requests"] if r["kind"] == "generation"]
    launches = sum((r["called_tools"] or []).count("task") for r in gen)
    if (len(complete) != len(runs) or {r["child_session_id"] for r in complete} != children or
            launches > len(runs)):
        unknown.add("worker_interval_coverage_incomplete")
    journal = trial / (cell["track"] + "-events.jsonl")
    descriptive = {"worker_interval_coverage_incomplete"}
    if cell["arm"] == DELEGATE:
        descriptive |= {"work_ledger_missing_or_unsafe", "unattributed_work_run", "conflicting_work_run", "incomplete_work_ledger"}
    protocol_unknown = unknown - descriptive
    return {"schema_version": 1, "trial_id": cell["trial_id"], "arm": cell["arm"],
            "protocol_status": "deviation" if deviations else "unverified" if protocol_unknown else "verified",
            "protocol_deviations": sorted(deviations), "unknowns": sorted(unknown),
            "protocol_unknowns": sorted(protocol_unknown), "descriptive_unknowns": sorted(unknown & descriptive),
            "generation_session_attribution": {"observed": len(gen), "unique_session": sum(bool(r["session_id"]) for r in gen)},
            "wiretap": wire,
            "main_session_ids": sorted(native["main"]), "session_artifacts": native["sources"],
            "cli_journal_sha256": file_hash(journal) if safe_tree(trial, journal) else None,
            "work_ledger_artifacts_sha256": sorted(ledger_files), "work_focus": native["focus"],
            "child_sessions": [{"parent_session_id": p, "child_session_id": c} for p, c in native["children"]],
            "worker_runs": list(runs.values()), "observed_child_count": len(children) if children or native["sources"] else None,
            "complete_interval_peak": peak if complete else None, "worker_peak": peak if not unknown else None,
            "compactions": native["compactions"], "observed_compaction_count":
                len(native["compactions"]) if native["sources"] else None}
