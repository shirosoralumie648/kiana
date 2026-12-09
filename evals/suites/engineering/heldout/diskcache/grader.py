"""Black-box migration acceptance using public cache operations and fresh processes."""
import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time


def bundle(records):
    encoded=json.dumps(records,ensure_ascii=False,sort_keys=True,separators=(",",":"),allow_nan=False).encode()
    return {"version":1,"records":records,"sha256":hashlib.sha256(encoded).hexdigest()}


def grade(workspace):
    checks=[]
    env={**os.environ,"PYTHONPATH":str(workspace),"PYTHONDONTWRITEBYTECODE":"1"}
    with tempfile.TemporaryDirectory() as temp:
        root=Path(temp)
        def process(argv):
            return subprocess.run([sys.executable,"-B",*map(str,argv)],cwd=root,env=env,capture_output=True,timeout=30)
        def command(*args):
            return process(["-m","diskcache.transfer",*args])
        def as_json(proc):
            if proc.returncode: raise ValueError("candidate command failed")
            return json.loads(proc.stdout)
        def legacy(src,*args):
            return as_json(process(["-c","from diskcache import Cache\nimport sys, json, time\nfrom pathlib import Path\n"+src,*args]))
        def runcheck(name,fn):
            try:
                passed=bool(fn())
            except (ValueError,TypeError,KeyError,IndexError,AssertionError,OSError,subprocess.SubprocessError):
                passed=False
            checks.append({"id":name,"passed":passed})

        first,second=root/"source",root/"target"
        snap=root/"portable.json"
        expiration=time.time()+86400
        setup="""with Cache(sys.argv[1]) as c:
    c.set('雪',b'\\x00\\xff'*30000,expire=float(sys.argv[2])-time.time(),tag='binary')
    c.set('',None,tag='')
    c.set('a',{'things':[3,False,None]})
    c.set(42,'ignore')
    c.set('expired','old',expire=-90)
print(1)"""
        legacy(setup,first,expiration)
        def exchange():
            assert as_json(command("capture",first,snap))=={"records":3}
            d=json.loads(snap.read_text())
            assert d["version"]==1 and d["sha256"]==bundle(d["records"])["sha256"]
            a,b,c=d["records"]
            assert a=={"key":"","kind":"json","data":None,"expires":None,"tag":""}
            assert b=={"key":"a","kind":"json","data":{"things":[3,False,None]},"expires":None,"tag":None}
            assert (c["key"],c["kind"],c["tag"])==("雪","bytes","binary")
            assert abs(c["expires"]-expiration)<0.5 and base64.b64decode(c["data"])==bytes([0,255])*30000
            original=snap.read_bytes()
            return command("capture",first,snap).returncode!=0 and snap.read_bytes()==original
        runcheck("exchange-format-binary-tag-expiry-no-clobber",exchange)
        def page():
            legacy("with Cache(sys.argv[1]) as c: c['unrelated']='keep'\nprint(1)",second)
            assert as_json(command("restore",snap,second,"--limit","1"))=={"applied":1,"remaining":2}
            legacy("with Cache(sys.argv[1]) as c: c['']='local edit'\nprint(1)",second)
            sdk="from diskcache.transfer import restore\nimport json,sys\nprint(json.dumps(restore(sys.argv[1],sys.argv[2],10)))"
            assert as_json(process(["-c",sdk,snap,second]))=={"applied":2,"remaining":0}
            assert as_json(command("restore",snap,second,"--limit","5"))=={"applied":0,"remaining":0}
            verify="""with Cache(sys.argv[1]) as c:
    v,e,t=c.get('雪',tag=True,expire_time=True)
    print(json.dumps([sorted(c.iterkeys()),c[''],c['a'],c['unrelated'],v==bytes([0,255])*30000,e,t]))"""
            keys,edit,a,extra,good,end,tag=legacy(verify,second)
            assert keys==["","a","unrelated","雪"] and edit=="local edit" and a=={"things":[3,False,None]} and extra=="keep"
            return good and abs(end-expiration)<0.5 and tag=="binary"
        runcheck("incremental-restore-resume-and-old-client",page)
        def input_record(key,value):
            return {"key":key,"data":value,"expires":None,"tag":None,"kind":"json"}
        def full_verify():
            fresh=root/"bad-target"
            legacy("with Cache(sys.argv[1]) as c: c['sentinel']=9\nprint(1)",fresh)
            r1=input_record("a",1)
            r2=input_record("z",2)
            cases=[{**bundle([r1,r2]),"sha256":"0"*64}, {**bundle([r1]),"version":True},
                   bundle([r1,r1]),bundle([r2,r1]),bundle([r1,{**r2,"kind":"bytes","data":"@@"}]),
                   bundle([r1,{**r2,"expires":"never"}]),bundle([r1,{**r2,"unknown":0}])]
            f=root/"bad.json"
            for case in cases:
                f.write_text(json.dumps(case))
                assert command("restore",f,fresh,"--limit","1").returncode!=0
            f.write_text(json.dumps(bundle([r1,r2])))
            assert command("restore",f,fresh,"--limit","0").returncode!=0
            return legacy("with Cache(sys.argv[1]) as c: print(json.dumps({k:c[k] for k in c.iterkeys()}))",fresh)=={"sentinel":9}
        runcheck("malformed-tail-and-zero-limit-leave-target-intact",full_verify)
        def expire():
            fresh=root/"expired-target"
            legacy("with Cache(sys.argv[1]) as c: c['a']='retain'\nprint(1)",fresh)
            f=root/"already-expired.json"
            f.write_text(json.dumps(bundle([{**input_record("a",100),"expires":time.time()-100}])))
            assert as_json(command("restore",f,fresh,"--limit","1"))=={"applied":1,"remaining":0}
            return legacy("with Cache(sys.argv[1]) as c: print(json.dumps({k:c[k] for k in c.iterkeys()}))",fresh)=={"a":"retain"}
        runcheck("skip-expired-on-restore",expire)
        def rollback():
            fresh=root/"rollback"
            legacy("with Cache(sys.argv[1]) as c: c['old']=77\nprint(1)",fresh)
            f=root/"interrupted.json"
            f.write_text(json.dumps(bundle([input_record("early",2),input_record("z-stop",4)])))
            with sqlite3.connect(fresh/"cache.db") as db:
                db.execute("CREATE TRIGGER import_fault BEFORE INSERT ON Cache WHEN NEW.key='z-stop' BEGIN SELECT RAISE(ABORT,'injected failure'); END")
            assert command("restore",f,fresh,"--limit","2").returncode!=0
            assert legacy("with Cache(sys.argv[1]) as c: print(json.dumps({k:c[k] for k in c.iterkeys()}))",fresh)=={"old":77}
            with sqlite3.connect(fresh/"cache.db") as db: db.execute("DROP TRIGGER import_fault")
            assert as_json(command("restore",f,fresh,"--limit","2"))=={"applied":2,"remaining":0}
            return legacy("with Cache(sys.argv[1]) as c: print(json.dumps({k:c[k] for k in c.iterkeys()}))",fresh)=={"old":77,"early":2,"z-stop":4}
        runcheck("fault-after-first-write-rolls-back-cursor-and-cache",rollback)
        def concurrency():
            fresh=root/"concurrency"; f=root/"mixed.json"
            items=[input_record(f"key{i:03d}",i) for i in range(57)]
            f.write_text(json.dumps(bundle(items)))
            with ThreadPoolExecutor(max_workers=6) as pool:
                reports=list(pool.map(lambda _:as_json(command("restore",f,fresh,"--limit","13")),range(8)))
            assert sum(v["applied"] for v in reports)==57
            other=root/"second-bundle.json"
            other.write_text(json.dumps(bundle([input_record("key000","revised")])))
            assert as_json(command("restore",other,fresh,"--limit",1))=={"applied":1,"remaining":0}
            actual=legacy("with Cache(sys.argv[1]) as c: print(json.dumps({k:c[k] for k in c.iterkeys()}))",fresh)
            return actual=={**{v["key"]:v["data"] for v in items},"key000":"revised"}
        runcheck("six-process-resume-and-independent-bundles",concurrency)
        def sdk_capture():
            code="from diskcache.transfer import capture\nimport json,sys\nprint(json.dumps(capture(sys.argv[1],sys.argv[2])))"
            path=root/"sdk.json"
            return as_json(process(["-c",code,first,path]))=={"records":3} and path.exists()
        runcheck("sdk-capture",sdk_capture)
    return {"passed":all(v["passed"] for v in checks),"checks":checks}


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workspace",type=Path,required=True)
    result=grade(parser.parse_args().workspace.resolve())
    print(json.dumps(result))
    raise SystemExit(0 if result["passed"] else 1)
