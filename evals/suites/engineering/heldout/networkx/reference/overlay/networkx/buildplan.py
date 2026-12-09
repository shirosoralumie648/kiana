"""Persistent revisioned dependency plans."""

from collections import deque
from contextlib import closing, contextmanager
import json
import sqlite3

import networkx as nx


def _target(name):
    if not isinstance(name, str) or not name:
        raise ValueError("expected a nonempty string target ID")
    return name


def _edge(pair):
    if isinstance(pair, str) or len(pair) != 2:
        raise ValueError("expected a pair of target IDs")
    return _target(pair[0]), _target(pair[1])


def _serialize(graph):
    return json.dumps([sorted(graph), sorted(graph.edges)], separators=(",", ":"))


def _deserialize(data):
    nodes, edges = json.loads(data)
    graph = nx.DiGraph()
    graph.add_nodes_from(nodes)
    graph.add_edges_from(edges)
    return graph


class BuildPlan:
    def __init__(self, path, graph=None):
        self.path = str(path)
        with self._write() as conn:
            conn.execute("CREATE TABLE IF NOT EXISTS versions (revision INTEGER PRIMARY KEY, data TEXT NOT NULL)")
            if self._head(conn) is None:
                graph = nx.DiGraph() if graph is None else graph
                if not graph.is_directed() or graph.is_multigraph():
                    raise ValueError("expected a simple directed graph")
                for node in graph:
                    _target(node)
                self._append(conn, 0, graph)

    @contextmanager
    def _write(self):
        with closing(sqlite3.connect(self.path, timeout=8)) as conn:
            with conn:
                conn.execute("BEGIN IMMEDIATE")
                yield conn

    @staticmethod
    def _head(conn):
        return conn.execute("SELECT MAX(revision) FROM versions").fetchone()[0]

    @staticmethod
    def _get(conn, revision):
        row = conn.execute("SELECT data FROM versions WHERE revision=?", (revision,)).fetchone()
        if row is None:
            raise ValueError("unknown revision")
        return _deserialize(row[0])

    @staticmethod
    def _append(conn, revision, graph):
        if not nx.is_directed_acyclic_graph(graph):
            raise nx.NetworkXUnfeasible("cyclic dependency plan")
        conn.execute("INSERT INTO versions VALUES(?, ?)", (revision, _serialize(graph)))
        return revision

    def _check_head(self, conn, expected_revision):
        current = self._head(conn)
        if current != expected_revision:
            raise ValueError("revision conflict")
        return current

    @property
    def revision(self):
        with closing(sqlite3.connect(self.path)) as conn:
            return self._head(conn)

    def snapshot(self, revision=None):
        with closing(sqlite3.connect(self.path)) as conn:
            return self._get(conn, self._head(conn) if revision is None else revision)

    def apply(self, expected_revision, *, add_nodes=(), remove_nodes=(), add_edges=(), remove_edges=()):
        with self._write() as conn:
            current = self._check_head(conn, expected_revision)
            graph = self._get(conn, current)
            for pair in remove_edges:
                u, v = _edge(pair)
                if not graph.has_edge(u, v):
                    raise ValueError("unknown edge")
                graph.remove_edge(u, v)
            for name in remove_nodes:
                if _target(name) not in graph:
                    raise ValueError("unknown target")
                graph.remove_node(name)
            graph.add_nodes_from(_target(node) for node in add_nodes)
            for pair in add_edges:
                u, v = _edge(pair)
                if u not in graph or v not in graph:
                    raise ValueError("unknown endpoint")
                graph.add_edge(u, v)
            return self._append(conn, current + 1, graph)

    def rollback(self, revision, *, expected_revision):
        with self._write() as conn:
            current = self._check_head(conn, expected_revision)
            return self._append(conn, current + 1, self._get(conn, revision))

    def batches(self, changed=None, *, batch_size=None, revision=None):
        if batch_size is not None and (type(batch_size) is not int or batch_size < 1):
            raise ValueError("batch_size must be a positive integer")
        graph = self.snapshot(revision)
        if changed is not None:
            selected = {_target(node) for node in changed}
            if not selected.issubset(graph):
                raise ValueError("unknown target")
            pending = deque(selected)
            while pending:
                for node in graph[pending.popleft()]:
                    if node not in selected:
                        selected.add(node)
                        pending.append(node)
            graph = graph.subgraph(selected)
        result = []
        for generation in nx.topological_generations(graph):
            nodes = sorted(generation)
            size = batch_size or len(nodes)
            result.extend(nodes[i:i+size] for i in range(0, len(nodes), size))
        return result
