Implement persistent incremental build planning in this NetworkX checkout. A build edge goes from a prerequisite to its dependent. Build services need a Python API and independent worker processes need a JSON command-line interface. The planner must work using NetworkX and the Python standard library.

**Public Python API**

* Expose `networkx.BuildPlan(path, graph=None)`. Opening a new path starts revision 0 from an empty graph or from the supplied simple directed acyclic `nx.DiGraph`. Paths identify durable stores. Reopening a path without a seed loads its history. Inputs are nonempty string target IDs. Persist nodes and directed edges; application-specific attributes are outside the planner contract. Never mutate the caller's seed graph.
* `plan.revision` gives the latest committed revision. `plan.snapshot(revision=None)` returns an independent `nx.DiGraph` for that revision, defaulting to the latest. An unknown revision raises `ValueError`.
* `plan.apply(expected_revision, *, add_nodes=(), remove_nodes=(), add_edges=(), remove_edges=())` atomically applies one transaction. Operate in order: remove named edges, remove nodes and their incident edges, add nodes, add edges. Removing absent nodes or edges, referring to an unknown final endpoint, and empty or non-string IDs raise `ValueError`. An already present edge/node added again is valid. Cyclic final graphs (including self-loops) raise `nx.NetworkXUnfeasible`. Only the final graph needs to be acyclic. Every successful apply, including a no-op, appends one revision and returns its integer ID. Rejected transactions leave both head and history unchanged.
* `plan.rollback(revision, *, expected_revision)` restores a saved revision as a **new** revision and returns the new ID; earlier versions remain addressable. Both mutators reject a stale expected revision with `ValueError`. Concurrent processes racing to commit under the same expected revision must yield exactly one winner.
* `plan.batches(changed=None, *, batch_size=None, revision=None)` returns a list of lists of target IDs. Without a change list, plan the entire snapshot. With a change list, plan each changed node and every transitive dependent exactly once. Other prerequisites are considered satisfied. Empty change lists yield no batches, unknown IDs raise `ValueError`. Compute topological generations of the selected induced graph. Sort each generation lexicographically, then split that generation into contiguous chunks of at most batch_size. No later generation may enter a chunk before all chunks of an earlier generation are emitted. The default is an unbounded chunk. A supplied batch size must be a positive integer. Support at least 6,000 targets with long dependency chains and wide independent layers.

**Public CLI**

Implement `python -m networkx.buildplan_cli STORE OP`, reading one JSON object from stdin. `STORE` is a filesystem path. Each invocation is a new process. A missing store starts empty at revision 0. Commands print a single UTF-8 JSON value on success, or exit nonzero without a success payload on error.

| OP | JSON request fields | Success output |
| --- | --- | --- |
| apply | expected_revision and any optional mutation arrays named as in the API; an edge is a two-element JSON array | integer new revision |
| rollback | revision, expected_revision | integer new revision |
| batches | optional changed, batch_size, revision | array of arrays as above |
| snapshot | optional revision | object with exactly revision, nodes, edges; return lexicographically sorted node IDs and sorted edge pairs |

For example, starting at an empty store, applying add_nodes ["build","test"] and add_edges [["build","test"]] with expected_revision 0 returns 1. Asking for batches changed ["test"] returns [["test"]]. Existing graph algorithms and pre-existing NetworkX APIs must remain compatible. Deliver the implementation in the working tree.
