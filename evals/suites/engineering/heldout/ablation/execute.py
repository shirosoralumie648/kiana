"""Dry-audit or resume the separately preregistered 360 Kiana ablation cells."""
import argparse
from collections import Counter
from contextlib import contextmanager
from datetime import datetime, timezone
import fcntl
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace

import register
import primary_gate as gate
import seal_formal
from engineering_runner import run_cell as run_engineering
from switch_runner import run_cell as run_switch

HERE=Path(__file__).resolve().parent
PIN="85d89b170fe37901d6fde0352b41a3e7cd947d28ee7b64efffe9bd08bbda3384"
TRACKS=("switch","engineering")
STATUSES={"completed","checkpoint_failed","agent_timeout","unclassified_error","infra_error"}


def frozen_module(path):
    spec=importlib.util.spec_from_file_location("kiana_ablation_frozen_native",path)
    module=importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def inputs(data,binary):
    path=HERE/"registration.json"
    gate.require(gate.sha(path)==PIN,"original preregistration differs")
    reg=register.read(path)
    gate.require(register.build(data,binary,reg["registered_at"])==reg,"offline preregistration inputs differ")
    eng=data/register.ENGINEERING
    native=eng/"frozen/tools/native_work.py"
    gate.require(gate.sha(native)==reg["helpers"]["common_native_work_sha256"],"native host differs")
    ep=register.read(eng/"plan.json")
    return SimpleNamespace(data_root=data,registration=reg,base_url=reg["gateway"],network=reg["network"],
        image=reg["image_id"],binary_sha256=reg["actor_cli"]["expected_sha256"],trace_root=Path(ep["wiretap_root"]),
        native=frozen_module(native))


def authoritative(context):
    return gate.formal_report.build(context.data_root/"runs","swe-pro-six-high-suite-dec01",
        Path(register.SWITCH).name,Path(register.ENGINEERING).name,
        "evo-dvc-high-formal-dec01-a","evo-dask-high-formal-dec01-a",wiretap_root=context.trace_root)


def validated_seal(path,current):
    path=Path(path).resolve()
    if "public_matrices" in register.read(path):
        gate.require(gate.sha(path)==gate.sha(path.parent/"seal.json"),"published public matrix package entry differs")
        return seal_formal.verify(path.parent,current)
    seal=gate.validate(path,current)
    matrices,waiting=seal_formal.public_matrices(current)
    gate.require(not waiting and set(matrices)=={gate.formal_report.DVC,gate.formal_report.DASK},
                 "both original public engineering matrices must be final before ablation")
    return seal


def runtime_preflight(context):
    def output(argv):
        return subprocess.check_output(argv,stderr=subprocess.PIPE,text=True,timeout=60).strip()
    image=output(["docker","image","inspect","--format","{{.Id}}",context.image])
    internal=output(["docker","network","inspect","--format","{{.Internal}}",context.network])
    gate.require(image==context.image and internal=="true","wrong actor image or actor network is not internal")
    # Check only the release binary baked into the immutable base; no model or gateway credential is supplied.
    cmd='set -eu; command -v kiana; sha256sum "$(command -v kiana)"; kiana --version'
    values=output(["docker","run","--rm","--pull=never","--network","none","--read-only","--cap-drop","ALL",
                   "--security-opt","no-new-privileges","--tmpfs","/tmp","--env","HOME=/tmp","--entrypoint",
                   "/bin/sh",context.image,"-c",cmd]).splitlines()
    gate.require(len(values)==3 and values[1].split()[0]==context.binary_sha256 and
                 values[2]==context.registration["actor_cli"]["expected_version"],"wrong in-image Kiana release")
    gate.require(context.trace_root.is_dir(),"primary tagged wiretap directory missing")
    return {"image":image,"binary_sha256":context.binary_sha256,"binary_version":values[2],"internal_network":context.network}


def publish_bytes(path,content):
    with tempfile.NamedTemporaryFile(dir=path.parent,delete=False) as temp:
        name=Path(temp.name)
        temp.write(content);temp.flush();os.fsync(temp.fileno())
    try:
        os.link(name,path)
    finally:
        name.unlink()
    fd=os.open(path.parent,os.O_RDONLY|os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def publish_new(path,data):
    publish_bytes(path,(json.dumps(data,indent=2,ensure_ascii=False,allow_nan=False)+"\n").encode())


def runtime_sources():
    import observation
    paths=[Path(m.__file__).resolve() for m in (observation,gate,gate.formal_report,register)]
    paths += [HERE/f for f in ("execute.py","engineering_runner.py","switch_runner.py","arms.py")]
    paths += [register.TOOLS/f for f in ("review_inference.py","wiretap_cost.py","formal_usage.py","swe_native_outcome.py",
              "swe_preparation.py","harbor_snapshot.py","eval_manifest.py","seal_formal.py","compare_formal.py",
              "evo_grade_review.py","engineering_overlap.py")]
    paths += [register.TOOLS.parent/"suites/swe-pro"/f for f in (
        "public_verifier.py","controls.py","pull_retry.py","image_acquisition.py","prepare.py","cache_import.py","probe_prefetch.py")]
    return {str(p.relative_to(register.TOOLS.parent)):p for p in set(paths)}


def freeze_execution(root,context,seal,preflight):
    sources=runtime_sources()
    hashes={name:gate.sha(p) for name,p in sources.items()}
    protocol={"schema":1,"run_id":register.RUN_ID,"registration_sha256":PIN,"primary":seal,"runtime":preflight,
              "wiretap_root":str(context.trace_root),"runtime_sources":hashes}
    path=root/"execution-protocol.json"
    if path.exists():
        gate.require(register.read(path)==protocol,"frozen execution or primary seal changed")
    for name,src in sources.items():
        dest=root/"execution-code"/name
        if not dest.exists():
            dest.parent.mkdir(parents=True,exist_ok=True)
            publish_bytes(dest,src.read_bytes())
        gate.require(gate.sha(dest)==hashes[name],"execution source copy differs")
    if not path.exists():
        publish_new(path,protocol)
    return gate.sha(path)


def known_terminal(directory,cell,protocol_sha):
    receipt=directory/"receipt.json"
    if not receipt.is_file() or receipt.is_symlink():
        return False
    try:
        r=register.read(receipt)
        marker=register.read(directory/"dispatch.json")
        return (all(r.get(k)==v for k,v in cell.items()) and r.get("status") in STATUSES
                and all(marker.get(k)==v for k,v in cell.items())
                and marker.get("registration_sha256")==PIN and marker.get("execution_protocol_sha256")==protocol_sha
                and r["execution_protocol_sha256"]==protocol_sha and r["dispatch_sha256"]==gate.sha(directory/"dispatch.json")
                and r["observation_sha256"]==gate.sha(directory/"evidence.json")
                and (not r.get("evidence") or Path(r["evidence"]).resolve().parent==directory.resolve()
                     and not Path(r["evidence"]).is_symlink()
                     and r.get("raw_result_sha256")==gate.sha(Path(r["evidence"]))))
    except (ValueError,TypeError,OSError,KeyError):
        return False


def dispatch(context,root,track,limit,protocol_sha,*,handlers=None,collector=None):
    if handlers is None:
        handlers={"switch":run_switch,"engineering":run_engineering}
    if collector is None:
        from observation import collect as collector
    blocked=set()
    counts=Counter()
    for cell in context.registration["ledger"]["trials"]:
        if track is not None and cell["track"]!=track:
            continue
        if limit is not None and counts["started"]>=limit:
            break
        group=(cell["track"],cell["primary_trial_id"])
        if group in blocked:
            counts["later_arms_held"]+=1
            continue
        directory=root/cell["result_dir"]
        gate.require(directory.resolve()==root.resolve()/cell["track"]/cell["trial_id"],"unbound result directory")
        if os.path.lexists(directory):
            if directory.is_dir() and not directory.is_symlink() and known_terminal(directory,cell,protocol_sha):
                counts["existing_terminal"]+=1
            else:
                counts["interrupted_or_ambiguous"]+=1
                blocked.add(group)
            continue
        tag="kiana__"+cell["trial_id"]
        if os.path.lexists(context.trace_root/tag):
            counts["prior_wire_without_receipt"]+=1
            blocked.add(group)
            continue
        fixture=context.registration["fixtures"][cell["track"]][cell["task"]]
        directory.parent.mkdir(exist_ok=True)
        directory.mkdir(mode=0o700)
        context.dispatch_started_unix=time.time()
        marker={**cell,"registration_sha256":PIN,"execution_protocol_sha256":protocol_sha,
                "started_unix":context.dispatch_started_unix,"wiretap_tag":tag}
        publish_new(directory/"dispatch.json",marker)
        counts["started"]+=1
        try:
            row=handlers[cell["track"]](cell,fixture,context,directory)
            gate.require(row["status"] in STATUSES and (row.get("reward") in (0,1,None)),"unsupported handler outcome")
        except (ValueError,RuntimeError,TypeError,KeyError,OSError,subprocess.SubprocessError) as exc:
            row={"status":"unclassified_error","error_type":type(exc).__name__,"reward":None,"on_time_full":None}
        try:
            observed=collector(cell,context,directory)
            gate.require(observed.get("protocol_status") in ("verified","unverified","deviation"),"incomplete profile review")
        except (ValueError,RuntimeError,TypeError,KeyError,OSError) as exc:
            observed={"schema":1,"error_type":type(exc).__name__,"capture_complete":False,"protocol_status":"unverified",
                      "unknowns":["observation could not be completed"]}
        if row.get("protocol_deviations"):
            observed["protocol_deviations"]=sorted(set(row["protocol_deviations"])|set(observed.get("protocol_deviations",[])))
            observed["protocol_status"]="deviation"
        publish_new(directory/"evidence.json",observed)
        raw=row.get("evidence")
        if raw:
            raw=Path(raw)
            gate.require(raw.resolve().parent==directory.resolve() and not raw.is_symlink(),"raw result outside trial")
            row["raw_result_sha256"]=gate.sha(raw)
        receipt={**row,**cell,"attempt":1,"requested_effort":"high","wiretap_tag":tag,
                 "cost_usd":None,"actual_cost_usd":None,"finished_unix":time.time(),
                 "protocol_status":observed["protocol_status"],
                 "profile_reviewed_on_time_full":row.get("on_time_full") if observed["protocol_status"]=="verified" else None,
                 "execution_protocol_sha256":protocol_sha,"dispatch_sha256":gate.sha(directory/"dispatch.json"),
                 "observation_sha256":gate.sha(directory/"evidence.json")}
        publish_new(directory/"receipt.json",receipt)
        counts["new_terminal"]+=1
    return dict(counts)


@contextmanager
def coordinator(root):
    with (root/".execution.lock").open("a") as lock:
        fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        yield


def run(a):
    data=a.data_root.resolve()
    context=inputs(data,a.binary)
    selected=[c for c in context.registration["ledger"]["trials"] if a.track is None or c["track"]==a.track]
    summary={"mode":"execute" if a.execute else "dry_run","registered":360,"selected":len(selected),
             "track":a.track,"registration_sha256":PIN,"result_root":str(data/register.RESULTS),"seal_valid":False}
    if a.primary_seal:
        seal=validated_seal(a.primary_seal,authoritative(context))
        summary["seal_valid"]=True
    if not a.execute:
        summary["execution_source_sha256"]={name:gate.sha(path) for name,path in sorted(runtime_sources().items())}
        return summary
    gate.require(a.primary_seal and summary["seal_valid"],"a fully reconciled, immutable primary-900 seal is required")
    # The live gateway credential is first accessed after the primary seal has passed independent verification.
    envfile=a.env_file or data/"eval.env"
    key="ANTHROPIC_AUTH_TOKEN"
    values=[v.strip() for ln in envfile.read_text().splitlines() for k,sep,v in [ln.partition("=")] if sep and k.strip()==key]
    gate.require(len(values)==1 and values[0],"missing registered gateway credential")
    os.environ[key]=values[0]
    root=data/register.RESULTS
    gate.require(root.resolve()==root and not root.is_symlink(),"result root resolves outside registered location")
    root.mkdir(parents=True,exist_ok=True,mode=0o700)
    with coordinator(root):
        if not (root/"execution-protocol.json").exists():
            gate.require(not any(root.glob("*/*/dispatch.json")),"existing trials without frozen execution protocol")
        protocol=freeze_execution(root,context,seal,runtime_preflight(context))
        summary["dispatch"]=dispatch(context,root,a.track,a.limit,protocol)
    return summary


def main():
    p=argparse.ArgumentParser(description=__doc__)
    mode=p.add_mutually_exclusive_group()
    mode.add_argument("--dry-run",action="store_true",help="verify preregistration; no container, credentials, or output directory")
    mode.add_argument("--execute",action="store_true",help="run original IDs in registered order after verified primary seal")
    p.add_argument("--primary-seal",type=Path)
    p.add_argument("--track",choices=TRACKS)
    p.add_argument("--limit",type=int,help="maximum number of newly started cells this invocation")
    p.add_argument("--data-root",type=Path,default=Path("/data/kiana-evals"))
    p.add_argument("--binary",type=Path,default=Path("/data/cargo-target/release/kiana"))
    p.add_argument("--env-file",type=Path)
    a=p.parse_args()
    if a.limit is not None and a.limit<1:
        p.error("limit must be positive")
    os.umask(0o077)
    try:
        print(json.dumps(run(a),ensure_ascii=False,indent=2))
    except (KeyError,ValueError,RuntimeError,OSError,subprocess.SubprocessError) as error:
        p.exit(2,"Ablation admission stopped: "+str(error)+"\n")


if __name__=="__main__":
    main()
