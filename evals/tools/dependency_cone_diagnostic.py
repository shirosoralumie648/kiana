"""Offline dependency-cone freshness diagnostic for receipt claims."""
from dataclasses import dataclass
from pathlib import Path
import hashlib, json

@dataclass
class Fixture:
    files: dict
    subject: str
    deps: dict

def digest(paths, files):
    h=hashlib.sha256()
    for p in sorted(paths):
        h.update(p.encode()+b'\0'+files[p].encode()+b'\0')
    return h.hexdigest()

def classify(fixture, changed):
    changed=set(changed)
    whole={*fixture.files}
    subject={fixture.subject}
    cone={fixture.subject, *fixture.deps.get(fixture.subject, ())}
    unknown = bool(changed & {"Cargo.toml", "Cargo.lock", "build.rs", "dynamic.py"})
    return {"whole":bool(changed & whole), "subject":bool(changed & subject), "cone":bool(changed & cone),
            "unknown":unknown, "status":"unknown" if unknown else ("stale" if changed & cone else "fresh")}

def run():
    base=Fixture({"app.py":"v1","lib.py":"v1","unrelated.txt":"v1"},"app.py",{"app.py":{"lib.py"}})
    cases={"direct":{"app.py":"v2"},"indirect":{"lib.py":"v2"},"unrelated":{"unrelated.txt":"v2"},"deleted":{"lib.py":None},"manifest":{"Cargo.lock":"v2"},"cycle":{"app.py":"v2","lib.py":"v2"},"parse_failure":{"dynamic.py":"v2"}}
    rows=[]
    for name, edits in cases.items():
        changed=set(edits)
        got=classify(base,changed)
        expected=name in {"direct","indirect","deleted","cycle"}
        expected_unknown=name in {"manifest","parse_failure"}
        rows.append({"case":name,**got,"expected_stale":expected,"expected_unknown":expected_unknown,
                     "cone_correct":got["cone"]==expected and got["unknown"]==expected_unknown})
    return rows

if __name__ == '__main__':
    print(json.dumps(run(),ensure_ascii=False,indent=2))
