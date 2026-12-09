"""Verify a supplied sealed 900-row primary snapshot. This module never issues seals."""
from collections import Counter
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path

import formal_report

COORDS=("track","task","model","product","condition","repeat","trial_id")
EXPECTED={"swe":360,"switch":432,"engineering":108}
RAW_TERMINAL={"completed","submitted","checkpoint_failed","timeout","agent_timeout","budget_exhausted",
              "product_error","client_error","unclassified_error","infra_error"}
EXCLUDABLE={"control_invalid","control_review","stale","unverified","infra_error","missing"}


def require(value,message):
    if not value:
        raise ValueError(message)


def sha(path):
    h=hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda:stream.read(1024**2),b""):
            h.update(block)
    return h.hexdigest()


def read_ref(ref,base):
    path=Path(ref["path"])
    path=path if path.is_absolute() else base/path
    raw=path.read_bytes()
    require(hashlib.sha256(raw).hexdigest()==ref["sha256"],f"sealed artifact digest mismatch: {path}")
    return json.loads(raw),path.resolve()


def timestamp(stamp):
    parsed=datetime.fromisoformat(stamp.replace("Z","+00:00"))
    require(parsed.tzinfo is not None,"seal timestamp needs time zone")
    return parsed


def indexed(report):
    rows=report["trials"]
    require(len(rows)==report["total"]["planned"]==900 and Counter(r["track"] for r in rows)==EXPECTED,
            "expected original 900 plan cells")
    ids={r["trial_id"]:r for r in rows}
    require(len(ids)==900 and all(isinstance(i,str) and i for i in ids),"incomplete or duplicate registered IDs")
    return ids


def exclusion(record,row,base):
    require(record.get("schema")==1 and record.get("decision")=="technically_excluded"
            and (record["track"],record["task"])==(row["track"],row["task"]) and row["trial_id"] in record["trial_ids"]
            and isinstance(record["rationale"],str) and record["rationale"].strip()
            and isinstance(record["reviewer"],str) and record["reviewer"].strip(),"missing task-specific technical determination")
    require(row["status"] in EXCLUDABLE,"technical task exclusion conflicts with a decided or running trial")
    if row["artifacts"].get("receipt"):
        raw,_=read_ref(row["artifacts"]["receipt"],base)
        require(raw.get("status") in RAW_TERMINAL,"technical exclusion has a pending candidate")
    # Each original ID must have an authoritative cross-link to the reviewed exact controls.
    # Arbitrary diagnostic files cannot change a blocked ID into an accepted exclusion.
    contradictory=False
    pair=[]
    for kind,expected in (("oracle",1),("nop",0)):
        ref=record["controls"][kind]
        source=row["artifacts"].get(kind)
        require(source and source["sha256"]==ref["sha256"],"technical exclusion lacks original control hash")
        ctrl,p=read_ref(ref,base)
        require(p==Path(source["path"]).resolve(),"technical exclusion points outside current bound control")
        pair.append((p.parent.parent,ctrl.get("image"),ctrl.get("verifier_protocol"),ctrl.get("required")))
        require(ctrl.get("task")==row["task"] and ctrl.get("control")==kind
                and str(ctrl.get("reward")) in ("0","1") and type(ctrl.get("verified")) is bool
                and type(ctrl.get("required")) is int and ctrl["required"]>0 and type(ctrl.get("passed")) is int
                and 0<=ctrl["passed"]<=ctrl["required"] and type(ctrl.get("exit_code")) is int
                and (ctrl["passed"]==ctrl["required"])==(ctrl["exit_code"]==0)==(str(ctrl["reward"])=="1")
                and ctrl["verified"] is (int(ctrl["reward"])==expected),"unverified technical control verdict")
        contradictory |= not ctrl["verified"]
    require(pair[0]==pair[1],"different control attempts, images, profiles or required tests")
    if row["track"]=="swe":
        manifest=json.loads(Path(row["manifest"]).read_bytes())
        require(pair[0][1]==formal_report.REGISTRY+"@"+manifest["images"][row["task"]],"control image differs from frozen task")
    require(contradictory,"technical exclusion controls allow scoring")


def validate(seal_path, current, *, now=None):
    seal_path=Path(seal_path).resolve()
    raw_seal=seal_path.read_bytes()
    seal=json.loads(raw_seal)
    require(seal.get("schema")==1 and seal.get("status")=="sealed","primary seal has not been issued")
    sealed_at=timestamp(seal["sealed_at"])
    require(sealed_at<=(now or datetime.now(timezone.utc)),"seal is dated in the future")
    archive,ledger_path=read_ref(seal["ledger"],seal_path.parent)
    require(timestamp(archive["read_finished_utc"])<=sealed_at,"ledger is newer than its seal")
    original=indexed(current)
    sealed=indexed(archive)
    require(set(original)==set(sealed) and current["plans"]==archive["plans"],"primary identities or frozen source manifests differ")
    for name,digest in archive["plans"].items():
        require(sha(Path(name))==digest,"primary source plan changed")
    exclusions={}
    for ref in seal.get("exclusions",[]):
        decision,path=read_ref(ref,seal_path.parent)
        require(timestamp(decision["reviewed_at"])<=sealed_at,"exclusion postdates seal")
        ids=decision["trial_ids"]
        require(isinstance(ids,list) and ids and len(set(ids))==len(ids)
                and not exclusions.keys()&set(ids) and set(ids)<=sealed.keys(),"unknown or duplicate technical exclusion")
        for id_ in ids:
            exclusion(decision,original[id_],path.parent)
            exclusions[id_]=ref
    closed=Counter()
    checked={}
    for id_,row in sealed.items():
        original_row=original[id_]
        require(all(row.get(k)==original_row.get(k) for k in (*COORDS,"status","local_trial_id","manifest","run","raw_status","actual_cost_usd")),
                "primary terminal state or cell identity changed")
        if id_ in exclusions:
            for k in ("oracle","nop","receipt"):
                require(row["artifacts"].get(k)==original_row["artifacts"].get(k),"sealed exclusion controls or receipt differ")
            closed["technically_excluded"]+=1
            continue
        require(row["status"] in formal_report.CLOSED and row["status"]!="stale","unresolved primary trial "+id_)
        require(row.get("artifacts")==original_row.get("artifacts") and row["artifacts"].get("receipt"),
                "closed primary cell lacks its reproducible original receipt")
        for ref in row["artifacts"].values():
            path=Path(ref["path"])
            if path not in checked:
                checked[path]=sha(path)
            require(checked[path]==ref["sha256"],"primary evidence changed")
        receipt,_=read_ref(row["artifacts"]["receipt"],seal_path.parent)
        if receipt.get("status") not in RAW_TERMINAL:
            from dask_orphan import verify_cell
            require(receipt.get("status")=="running" and row.get("run") and verify_cell(row,Path(row["run"])),
                    "primary receipt is not terminal")
        closed[row["status"]]+=1
    return dict(seal_sha256=hashlib.sha256(raw_seal).hexdigest(),ledger_sha256=seal["ledger"]["sha256"],ledger_path=str(ledger_path),
                sealed_at=seal["sealed_at"],cells=900,dispositions=dict(closed))
