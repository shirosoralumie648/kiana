"""Package-level, multi-process black-box acceptance for the NetworkX build planner."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def require(condition, message):
    if not condition:
        raise ValueError(message)


class Case:
    def __init__(self, workspace, directory):
        self.directory = Path(directory)
        self.db = self.directory / "build plan.store"
        self.env = {**os.environ, "PYTHONPATH": str(workspace.resolve()), "PYTHONNOUSERSITE": "1",
                    "PYTHONDONTWRITEBYTECODE": "1"}

    def run(self, argv, payload="", reject=False):
        proc = subprocess.run([sys.executable, "-B", *argv], cwd=self.directory, env=self.env,
                              input=payload, capture_output=True, text=True, timeout=18)
        if reject:
            require(proc.returncode != 0 and not proc.stdout.strip(), "expected rejection without success payload")
            return
        require(proc.returncode == 0, f"public command failed ({proc.returncode}): {proc.stderr[-420:]}")
        return json.loads(proc.stdout)

    def probe(self, script):
        return self.run(["-c", script, str(self.db)])

    def cli(self, operation, *, reject=False, **params):
        return self.run(["-m", "networkx.buildplan_cli", str(self.db), operation], json.dumps(params), reject)


def existing_networkx(case):
    observed = case.probe("""
import json, networkx as nx
g=nx.DiGraph()
g.add_edges_from([('compiler','check'),('runtime','check'),('check','pack')])
g.nodes['check']['team']='infra'
print(json.dumps([nx.__version__, sorted(nx.descendants(g,'compiler')), [sorted(x) for x in nx.topological_generations(g)],
                  nx.shortest_path(g,'runtime','pack'), g.copy().nodes['check']['team'], nx.is_directed_acyclic_graph(g)]))
""")
    require(observed == ["3.4.2", ["check","pack"], [["compiler","runtime"],["check"],["pack"]],
                         ["runtime","check","pack"], "infra", True], "pre-existing NetworkX behavior changed")


def seed_and_history(case):
    observed = case.probe("""
import json, networkx as nx, sys
g=nx.DiGraph()
g.add_edge('lib','server', cost=2)
g.add_node('孤立')
p=nx.BuildPlan(sys.argv[1],g)
q=p.snapshot()
q.add_edge('server','other')
a=p.apply(0,remove_edges=[('lib','server')],add_nodes=['tests'],add_edges=[('server','lib'),('lib','tests')])
second=nx.BuildPlan(sys.argv[1])
print(json.dumps([isinstance(q,nx.DiGraph),sorted(g),g['lib']['server']['cost'],a,second.revision,
    sorted(second.snapshot(0).edges),sorted(second.snapshot().edges),sorted(second.snapshot().nodes)]))
""")
    expected = [True, ["lib","server","孤立"], 2, 1, 1, [["lib","server"]],
                [["lib","tests"],["server","lib"]], ["lib","server","tests","孤立"]]
    require(observed == expected, "seed isolation, revision or snapshot reconstruction failed")
    require(case.cli("snapshot", revision=0) == {"revision":0, "nodes":["lib","server","孤立"],
                                                  "edges":[["lib","server"]]}, "CLI cannot reload API snapshot")


def transaction_atomicity(case):
    observed = case.probe("""
import json, networkx as nx, sys
p=nx.BuildPlan(sys.argv[1])
p.apply(0,add_nodes=['a','b','c'],add_edges=[('a','b'),('b','c')])
errors=[]
def attempt(function):
    try: function()
    except nx.NetworkXUnfeasible: errors.append('cycle')
    except ValueError: errors.append('invalid')
    else: errors.append('accepted')
attempt(lambda:p.apply(1,add_nodes=['new'],add_edges=[('c','a')]))
attempt(lambda:p.apply(1,add_edges=[('c','c')]))
attempt(lambda:p.apply(1,remove_nodes=['b'],add_edges=[('a','missing')]))
attempt(lambda:p.apply(1,remove_edges=[('c','a')]))
attempt(lambda:p.apply(1,remove_nodes=['missing']))
attempt(lambda:p.apply(1,add_nodes=['']))
attempt(lambda:p.apply(1,add_nodes=[7]))
attempt(lambda:p.snapshot(2))
print(json.dumps([errors,p.revision,sorted(p.snapshot()),sorted(p.snapshot().edges)]))
""")
    require(observed == [["cycle","cycle"] + ["invalid"] * 6, 1, ["a","b","c"], [["a","b"],["b","c"]]],
            "transaction rejection, exception class or unchanged history invariant failed")


def impact_batches(case):
    nodes = ["a","b","c","d","e","f","g","z"]
    edges = [["a","d"],["a","e"],["b","e"],["c","f"],["d","g"],["e","g"],["f","g"]]
    require(case.cli("apply", expected_revision=0, add_nodes=nodes[::-1], add_edges=edges[::-1]) == 1,
            "could not commit DAG")
    require(case.cli("batches",batch_size=2) == [["a","b"],["c","z"],["d","e"],["f"],["g"]],
            "generation boundaries or deterministic ordering wrong")
    require(case.cli("batches",changed=["e","a","e"]) == [["a"],["d","e"],["g"]],
            "changed closure included unrelated prerequisites or lost a shared descendant")
    require(case.cli("batches",changed=["g"]) == [["g"]], "wrong edge direction")
    require(case.cli("batches",changed=[]) == [], "empty changes should yield no work")
    case.cli("batches",changed=["unknown"],reject=True)
    for limit in (0,-1,True):
        case.cli("batches",batch_size=limit,reject=True)


def rollback_and_cas(case):
    require(case.cli("apply",expected_revision=0,add_nodes=["a","b"],add_edges=[["a","b"]]) == 1, "bad revision")
    require(case.cli("apply",expected_revision=1,remove_nodes=["a"],add_nodes=["x"]) == 2, "bad revision")
    case.cli("rollback",expected_revision=1,revision=0,reject=True)
    case.cli("rollback",expected_revision=2,revision=7,reject=True)
    require(case.cli("rollback",expected_revision=2,revision=1) == 3, "rollback reused old revision")
    require(case.cli("snapshot") == {"revision":3,"nodes":["a","b"],"edges":[["a","b"]]}, "wrong restored graph")
    require(case.cli("snapshot",revision=2) == {"revision":2,"nodes":["b","x"],"edges":[]}, "history disappeared")
    require(case.cli("batches",changed=["x"],revision=2) == [["x"]], "historical plan used head")
    require(case.cli("apply",expected_revision=3,add_nodes=["a"],add_edges=[["a","b"]]) == 4, "no-op lost revision")
    case.cli("apply",expected_revision=2,add_nodes=["stale"],reject=True)
    require(case.cli("snapshot")["revision"] == 4, "stale write changed head")


def concurrent_clients(case):
    case.cli("apply",expected_revision=0,add_nodes=["base"])
    def submit(i):
        proc = subprocess.run([sys.executable,"-B","-m","networkx.buildplan_cli",str(case.db),"apply"],
                              cwd=case.directory,env=case.env,input=json.dumps(
                                  {"expected_revision":1,"add_nodes":[f"job{i}"]}),
                              text=True,capture_output=True,timeout=18)
        return i,proc.returncode,proc.stdout
    with ThreadPoolExecutor(max_workers=5) as pool:
        results = list(pool.map(submit,range(5)))
    winners = [(i,output) for i,status,output in results if status == 0]
    require(len(winners) == 1 and json.loads(winners[0][1]) == 2, "same revision accepted more or fewer than one writer")
    require(all(not out.strip() for _,status,out in results if status), "stale writer emitted a success payload")
    winner = f"job{winners[0][0]}"
    require(case.cli("snapshot") == {"revision":2,"nodes":["base",winner],"edges":[]}, "winner differs from durable head")


def wide_and_deep(case):
    observed = case.probe("""
import json, networkx as nx, sys
n=2000
a=[f"a{i:04}" for i in range(n)]
b=[f"b{i:04}" for i in range(n)]
chain=[f"q{i:04}" for i in range(n)]
g=nx.DiGraph()
g.add_edges_from(zip(a,b))
g.add_edges_from(zip(chain,chain[1:]))
p=nx.BuildPlan(sys.argv[1],g)
full=p.batches(batch_size=37)
affected=p.batches(changed=[chain[-10],a[42]],batch_size=3)
print(json.dumps([sum(map(len,full)),max(map(len,full)),full[0],affected]))
""")
    expected = [[f"a{42:04}", "q1990"], ["b0042","q1991"]] + [[f"q{i:04}"] for i in range(1992,2000)]
    require(observed == [6000,37,[f"a{i:04}" for i in range(37)],expected], "wide and deep schedule mismatch")


CHECKS = (existing_networkx, seed_and_history, transaction_atomicity, impact_batches,
          rollback_and_cas, concurrent_clients, wide_and_deep)


def grade(workspace):
    checks = []
    for check in CHECKS:
        with tempfile.TemporaryDirectory() as directory:
            try:
                check(Case(workspace, directory))
                error = None
            except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError) as exc:
                error = str(exc)
        checks.append({"id":check.__name__, "passed":error is None, "failure":error})
    return {"passed":all(item["passed"] for item in checks),"checks":checks}


if __name__ == "__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--workspace",required=True,type=Path)
    report=grade(parser.parse_args().workspace)
    print(json.dumps(report))
    raise SystemExit(0 if report["passed"] else 1)
