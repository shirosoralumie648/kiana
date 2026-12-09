"""Read-only identity and wiretap bindings for the named December 1 pre-study runs."""
from datetime import datetime
import hashlib
import itertools
import json
from pathlib import Path
from urllib.parse import urlsplit

from eval_manifest import index_plan, trial_id
from harbor_receipts import terminal_status

PRODUCTS = ("kiana", "codex", "claude-code")
MODELS = ("workbuddy/deepseek-v4.1-flash", "workbuddy/glm-5.3-flash")
PROBE = "model-effort-probe-dec01-a"
HARBOR = "frozen-harbor-probe-dec01-a"
CONNECT = "connectivity-v11-dec01-a"
PYDANTIC = "evo-pydantic-three-way-dec01"
QUEUE = {"queue-native-session-v1": "native-session", "queue-product-work-cal-a": "product-work"}
SWITCH = {
    "switch-export-import-cal-a": "work-switch-export-import-v1",
    "switch-schema-update-cal-a": "work-switch-schema-update-v1",
    "switch-schema-update-cal-b": "work-switch-schema-update-v2",
    "switch-incident-deepseek-high-a": "work-switch-incident-research-v1",
    "switch-incident-glm-high-a": "work-switch-incident-research-v1",
}
# These historical, completed cohorts have immutable inputs. New directories do
# not enter the campaign as a side effect of an unscoped discovery glob.
PINS = {
    PROBE: {"plan.json": "ff9ed964bea1c1f0f292972f63a87bc622d1903e08532ef219c9c419475f7013"},
    CONNECT: {"run_manifest.json": "e0adf2f0d2786242ccce792ec48dbe8cd16162ae0138326f7b79a9700a91ff1d",
              "trial_plan.json": "e36382f2ccb0f66cc88de9f201cb8cb7ed4bbd1a480b7be076162587634bc7cc"},
    HARBOR: {"run_manifest.json": "1de330cf5b697475369a076d21bf9c7232f103912afa43b03778f50f8550fd30",
             "trial_plan.json": "56bf048b13cefff222ad80c0b24c3c5f0d268816db8bac79153806e9c413c84d"},
    "queue-native-session-v1": {"manifest.json": "71c8dad1bfc5701da7b792ef84d30d40c6e4fe818f27471dd129ad5cf9b3589f"},
    "queue-product-work-cal-a": {"manifest.json": "fcdc3ac1f6410dc853a39bf7a8d5ff5f65182ba43fc6fdca8aab1e4d608cf66b"},
    "switch-export-import-cal-a": {"plan.json": "e53cf3f6ef2cf37ecbe261c6734122a7b9f6a5cb7978432346a64c73e5c31c28"},
    "switch-schema-update-cal-a": {"plan.json": "c31adb130c0b8b19c593d0283af1d971b8d5ee1bed024d6f2dd70286dd4ecf7a"},
    "switch-schema-update-cal-b": {"plan.json": "a3cf564d25361bc199f0c3bd31b12de65116481162b009fa5e9e462be1c017b6"},
    "switch-incident-deepseek-high-a": {"plan.json": "2bf0a3c36e6e00e9817f7ef1f1f43cac17725d95dc8298782d9e095ff1518cf0"},
    "switch-incident-glm-high-a": {"plan.json": "896db51b2ff6850d2b1dbc6772893ef3345efdc9ed3bf54deb476434ad9b68bf"},
    PYDANTIC: {"protocol.json": "62251a28d0e5b2214cd24375ea76a62c447c81f9b0a482b5351c72eb7c96d94e"},
}


def need(ok, reason):
    if not ok:
        raise ValueError(reason)


def read(path, refs, *, sha=None, lines=False):
    need(path.is_file() and path.resolve() == path, "missing_or_redirected_source")
    data = path.read_bytes()
    digest = hashlib.sha256(data).hexdigest()
    refs.append({"path": str(path), "sha256": digest})
    need(sha is None or digest == sha, "frozen_plan_sha_mismatch")
    try:
        return [json.loads(line) for line in data.splitlines() if line] if lines else json.loads(data)
    except ValueError:
        raise ValueError("invalid_source_json") from None


def wire_meta(trace, refs, *, full_window=None):
    need(trace.resolve() == trace and trace.is_dir(), "missing_or_redirected_trace")
    leaves = list(trace.glob("turn-*"))
    need(all(path.is_file() and not path.is_symlink() for path in leaves), "redirected_trace_artifact")
    reqs = {path.name.split(".")[0] for path in leaves if path.name.endswith((".req.json", ".req.raw"))}
    metas = sorted(trace.glob("turn-*.meta.json"))
    need(bool(metas), "missing_tag_witness")
    turns = []
    for path in metas:
        value = read(path, refs)
        stem = path.name[:-len(".meta.json")]
        need(type(value.get("turn")) is int and f"turn-{value['turn']:04d}" == stem
             and value["trial_id"] == trace.name and (stem in reqs or
                 value.get("method") in ("GET", "HEAD") and value.get("request_bytes") == 0), "wiretap_identity_mismatch")
        if full_window is not None:
            need(full_window[0] <= value["timestamp_unix"] <= full_window[1], "generic_trace_outside_actor_window")
        turns.append((stem, value.get("status_code")))
    if full_window is not None:
        need(reqs <= {stem for stem, _ in turns}, "generic_trace_has_unattributable_request")
    return turns


def one_product_plan(run, product, *, suite, task, condition):
    cell = dict(suite=suite, task=task, product=product, condition=condition, repeat=1)
    return {**cell, "trial_id": trial_id(run, cell)}


def harbor(run, product):
    early = run == CONNECT
    return one_product_plan(run, product, suite="frontier-harness-eval-v1.1.0" if early else "harbor-connectivity",
                            task="cancel-async-tasks" if early else "write-probe", condition="standard")


def slots(name):
    if name == PROBE:
        for level, model, product in itertools.product(("low", "high", "ultra"), MODELS, PRODUCTS):
            tag = "__".join([name, model.split("/")[-1], product, level])
            yield "effort_probe", tag, dict(product=product, level=level, model=model)
    elif name in SWITCH:
        for product, order in itertools.product(PRODUCTS, ("serial", "switch")):
            yield "early_switch", "__".join([name, product, order]), dict(product=product, condition=order)
    else:
        for product in PRODUCTS:
            if name in QUEUE:
                row = one_product_plan(name, product, suite="engineering-calibration",
                                       task="engineering-durable-queue-calibration-v1", condition=QUEUE[name])
                yield "early_queue", row["trial_id"], row
            elif name in (HARBOR, CONNECT):
                row = harbor(name, product)
                yield "harbor_connectivity", row["trial_id"], row
            else:
                yield "early_pydantic", "pydantic-dec01-" + product, dict(product=product)


def utc(value):
    return datetime.fromisoformat(value.replace("Z", "+00:00")).timestamp()


def bind_harbor(run, plans, cell, refs):
    name, product, cid = run.name, cell["product"], cell["trial_id"]
    early = name == CONNECT
    config, plan = plans["run_manifest.json"], plans["trial_plan.json"]
    need(config["run_id"] == plan["run_id"] == name and config["trial_plan"] == "trial_plan.json"
         and config["k"] == 1 and len(plan["trials"]) == 3 and index_plan(plan).get(cid) == cell,
         "harbor_plan_identity_mismatch")
    job = run/"jobs"/product
    if not early:
        job = job/cid
    found = sorted(job.glob("*/*/result.json"))
    need(len(found) == 1, "nonunique_harbor_result")
    result = read(found[0], refs)
    need(result["task_id"]["path"] == str(Path(config["dataset"])/cell["task"])
         and result["agent_info"]["name"] == product and result["trial_name"] == found[0].parent.name,
         "harbor_result_identity_mismatch")
    window = (utc(result["started_at"]), utc(result["finished_at"]))
    agent_result = result.get("agent_result") or {}
    status = terminal_status((result.get("exception_info") or {}).get("exception_type"),
                             (agent_result.get("metadata") or {}).get("termination_reason"))
    if early:
        # This version used one private run-local proxy. Stock products used
        # product-only tags. Their one planned + one realized job and every
        # request's timestamp must all agree with the result's own endpoint.
        tag = product if product != "kiana" else "kiana__" + result["trial_name"]
    else:
        tag = product + "__" + cid
        recs = [r for r in read(run/"attempts.jsonl", refs, lines=True) if r["trial_id"] == cid]
        need(len(recs) == 1 and recs[0]["attempt"] == 1 and recs[0]["wiretap_tag"] == tag
             and recs[0]["evidence"] == str(found[0]) and recs[0]["harbor_id"] == result["id"]
             and recs[0]["status"] == status, "harbor_receipt_identity_mismatch")
    if not (early and product == "kiana"):
        expected = "/trial/" + tag + ("/v1" if product == "codex" else "")
        need(urlsplit(result["config"]["agent"]["base_url"]).path == expected, "harbor_endpoint_identity_mismatch")
    trace = run/"wiretap"/tag
    wire_meta(trace, refs, full_window=window)
    return status, trace


def bind(root, run, plans, cid, cell, refs):
    name, product = run.name, cell["product"]
    trace = root/"wiretap"/"isolated-actors-dec01"/cid
    if name in (HARBOR, CONNECT):
        return bind_harbor(run, plans, cell, refs)
    if name == PROBE:
        key = [cell["level"], cell["model"], product]
        need(plans["plan.json"]["cells"].count(key) == 1, "probe_plan_identity_mismatch")
        rec = read(run/cid/"probe.json", refs)
        need([rec["requested"], rec["model"], rec["product"]] == key, "probe_receipt_identity_mismatch")
        turns = wire_meta(trace, refs)
        need([(r["turn"], r["http_status"]) for r in rec["requests"]] == turns, "probe_turn_mismatch")
        return rec["status"], trace
    if name in SWITCH:
        plan = plans["plan.json"]
        need(plan["trials"].count(cell) == 1 and plan.get("task", SWITCH[name]) == SWITCH[name],
             "switch_plan_identity_mismatch")
        rec = read(run/product/cell["condition"]/"receipt.json", refs)
        need(all(rec[k] == v for k, v in cell.items()) and rec["task"] == SWITCH[name] and rec["wiretap_tag"] == cid
             and (rec["model"], rec["image"]) == (plan["model"], plan["image"]), "switch_receipt_identity_mismatch")
    elif name in QUEUE:
        plan = plans["manifest.json"]["plan"]
        need(plan["run_id"] == name and index_plan(plan).get(cid) == cell, "queue_plan_identity_mismatch")
        rec = read(run/(cid+".json"), refs)
        aux = run/(cid+".wiretap.json")
        trace = root/"wiretap"/"native-cal-dec01"/(product+"__"+cid)
        need(rec["trial_id"] == cid and rec["attempt"] == 1 and rec["wiretap_evidence"] == str(aux)
             and rec.get("evidence") == str(run/cid/"external_grade.json"), "queue_receipt_identity_mismatch")
        need(read(aux, refs)["trial_dir"] == str(trace), "queue_wire_pointer_mismatch")
    else:
        plan = plans["protocol.json"]
        rec = read(run/cid/"receipt.json", refs)
        need(plan["products"].count(product) == 1 and plan["repeats"] == 1 and rec["wiretap_tag"] == cid
             and (rec["product"], rec["task"], rec["model"]) == (product, plan["task"], plan["model"]),
             "pydantic_receipt_identity_mismatch")
    wire_meta(trace, refs)
    return rec["status"], trace


def claims(data_root: Path) -> list[dict]:
    root = Path(data_root).absolute()
    rows = []
    for name, pins in PINS.items():
        run = root/"runs"/name
        plans, common = {}, []
        error = None
        try:
            for file, sha in pins.items():
                plans[file] = read(run/file, common, sha=sha)
        except (OSError, ValueError) as exc:
            error = str(exc) if isinstance(exc, ValueError) else "unreadable_source"
        for subgroup, cid, cell in slots(name):
            refs = list(common)
            row = dict(group="pilots", subgroup=subgroup, cell_id=cid, status="unverified",
                       trace=None, sources=refs, in_progress=True, binding_status="unbound")
            try:
                need(error is None, error)
                status, trace = bind(root, run, plans, cid, cell, refs)
                need(isinstance(status, str) and status in {"completed", "checkpoint_failed", "running", "timeout",
                     "submitted", "agent_timeout", "product_error", "unclassified_error", "infra_error",
                     "budget_exhausted"}, "unknown_source_status")
                row.update(status=status, trace=str(trace), binding_status="bound", in_progress=status=="running")
            except ValueError as exc:
                row["reason"] = str(exc)
            except (OSError, KeyError, IndexError, TypeError, AttributeError):
                row["reason"] = "missing_or_invalid_evidence"
            rows.append(row)
    return rows
