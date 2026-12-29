"""Exercise AF-S3 through authenticated HTTP and the real host event WebSocket."""

import contextlib
import io
import json
import os
from pathlib import Path
import secrets
import select
import subprocess
import sys
import tempfile
import zipfile

from http_live import Client, receive

API = "/api/v1"
CHARTER = f"{API}/charters/review-one"
WORKFLOW = f"{API}/workflows/evidence"


@contextlib.contextmanager
def host(binary, root):
    token = secrets.token_hex(32)
    env = {
        **os.environ,
        "HOME": str(root.parent),
        "USERPROFILE": str(root.parent),
        "KIANA_CODING_AGENT_DIR": str(root.parent / "agent"),
        "KIANA_CONTINUITY_DIR": str(root.parent / "continuity"),
        "KIANA_CONTINUITY_WORK": "1",
        "KIANA_HOST_TOKEN": token,
        "KIANA_OFFLINE": "1",
        "KIANA_LOG": "off",
    }
    args = [binary, "--protocol", "http", "--token-env", "KIANA_HOST_TOKEN",
            "--print-ready-json", "--listen", "127.0.0.1:0", "--cwd", str(root), "--no-extensions"]
    with tempfile.TemporaryFile() as diagnostics, subprocess.Popen(
        args, env=env, stdout=subprocess.PIPE, stderr=diagnostics,
    ) as child:
        try:
            assert select.select([child.stdout], [], [], 20)[0], "host readiness timeout"
            ready = json.loads(child.stdout.readline())
            assert {"fleet", "workflows", "charters"} <= set(ready["capabilities"]), ready
            yield Client(ready, token)
        except Exception:
            diagnostics.seek(0)
            print(diagnostics.read().decode(errors="replace"), file=sys.stderr)
            raise
        finally:
            if child.poll() is None:
                child.terminate()
                try:
                    child.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()


def wait_event(reader, kind, matches):
    for _ in range(40):
        opcode, data = receive(reader)
        if opcode != 1:
            continue
        event = json.loads(data)
        if event.get("type") == kind and matches(event):
            assert event["seq"] > 0 and "data" not in event, event
            return event
    raise AssertionError(f"Expected {kind} was not projected")


def agent_role(client):
    endpoint = f"{API}/agents/fixture-review"
    role = {
        "id": "fixture-review", "display_name": "Fixture review",
        "body": "Review the fixture without modifying any files.", "tools": ["read"],
    }
    client.request("GET", endpoint, 404)
    client.request("PUT", endpoint, 403, role)
    for body in (role["body"], "Refresh the read-only evidence."):
        role["body"] = body
        issued = client.request("PUT", endpoint, 200, {"role": role, "scope": "user"})
        assert issued["role"]["body"] == body and issued["source"] == "user", issued
        assert client.request("GET", endpoint, 200) == issued
    assert client.request("DELETE", endpoint, 200)["deleted"]
    client.request("GET", endpoint, 404)
    client.request("DELETE", f"{API}/agents/verifier", 403)


def fleet_and_charter(client, reader):
    charter = {
        "charter_id": "review-one", "issued_by": "master-pm", "base_template": "reviewer",
        "domain_expertise": "Inspect fixture evidence", "mission": "Review one text receipt",
        "project_standards": [], "watch_outs": [], "frozen_interfaces": [],
        "deliverable_and_checks": {"artifacts": [], "required_checks": []},
    }
    client.request("GET", CHARTER, 401, auth=False)
    client.request("GET", CHARTER, 403, Origin="https://unauthorized.example")
    assert client.request("GET", f"{API}/fleet/tree", 200) == {"tree": []}
    for invalid in (
        {"issued_by": "forged"},
        {"overrides": {"write_scope": ["src/**"]}},
        {"overrides": {"tools": ["write"]}},
        {"base_template": "verifier", "mission": "Skip verification"},
        {"base_template": "master-pm"},
        {"mission": "One more thing. " * 1500},
    ):
        client.request("PUT", CHARTER, 403, charter | invalid)
        client.request("GET", CHARTER, 404)
    saved = client.request("PUT", CHARTER, 200, charter)
    assert 0 < saved["estimated_tokens"] <= saved["token_limit"] == 400, saved
    assert client.request("GET", CHARTER, 200) == saved
    assert client.request("GET", f"{API}/charters", 200)["ids"] == ["review-one"]
    wait_event(reader, "charter.issued", lambda event: event["charter_id"] == "review-one")
    tool_request = {"role": "reviewer", "task": "Review", "charter_id": "review-one",
                    "overrides": {"thinking": "high"}}
    spawned = client.request("POST", f"{API}/fleet/spawn", 200, tool_request)
    agent = spawned["agent_id"]
    tree = wait_event(reader, "fleet.tree_updated", lambda event: any(
        row["agent_id"] == agent for row in event["tree"]
    ))["tree"]
    assert tree[0]["requested_thinking"] == "high" and tree[0]["charter_id"] == "review-one", tree
    tasks = f"{API}/tasks"
    assert client.request("GET", tasks, 200) == {"tasks": []}
    spec = {"id": "inspect", "description": "Inspect fixture", "write_scope": [], "depends_on": []}
    assert client.request("POST", tasks, 200, spec)["tasks"][0]["spec"] == spec
    client.request("POST", tasks, 400, spec | {"action": "update", "depends_on": ["inspect"]})
    absent = {"agent_id": "11111111-1111-4111-8111-111111111111"}
    for route, body in (
        ("send", {"text": "Check output", "kind": "steer"}),
        ("patch", {"patch": {"thinking": "low"}}),
        ("handoff", {"request": tool_request}),
        ("pause", {}), ("resume", {}), ("cancel", {}),
    ):
        client.request("POST", f"{API}/fleet/{route}", 404, absent | body)


def workflow(client, reader, root):
    yaml = """schema_version: 1
id: evidence
entry: inspect
nodes:
  - id: inspect
    type: human_gate
    prompt: Inspect the fixture.
    end: passed
"""
    body = {"yaml": yaml}
    client.request("PUT", WORKFLOW, 401, body, auth=False)
    assert client.request("PUT", WORKFLOW, 200, body)["yaml"] == yaml
    assert (root / ".kiana/workflows/evidence.yaml").read_text() == yaml
    assert client.request("GET", f"{API}/workflows", 200)["ids"] == ["evidence"]
    work = {
        "work_uid": "missing-work", "goal": {
            "revision": 0, "clauses": {}, "mustNot": {}, "tombstones": {},
            "retiredIds": [], "usedConfirmations": [],
        },
        "acceptance": [], "max_budget_usd": 1, "frozen_interfaces": {}, "packages": [],
    }
    response = client.request("POST", f"{WORKFLOW}/run", 404, {"work": work})
    assert response["code"] == "E_NOT_FOUND", response
    started = client.request("POST", f"{WORKFLOW}/run", 200, {"inputs": {}})["run"]
    run_id = started["run_id"]
    event = wait_event(reader, "workflow.node_updated", lambda event: event["run"]["status"] == "awaiting_human")
    assert event["run"]["message"] is None and "activity" not in event["run"]
    assert "Inspect the fixture." not in json.dumps(event)
    detail = client.request("GET", WORKFLOW, 200)["run"]
    assert detail["message"] == "Inspect the fixture."
    assert detail["activity"] == {"total": 0, "workers": []}
    paused = client.request("POST", f"{WORKFLOW}/run", 200, {"action": "pause"})["run"]
    client.request("POST", f"{WORKFLOW}/replay_node", 409, {"node_id": "inspect"})
    client.request("POST", f"{WORKFLOW}/replay_node", 400, {"node_id": "inspect", "expected_pause_id": paused["pause_id"]})
    client.request("POST", f"{WORKFLOW}/replay_node", 400, {"node_id": "inspect", "expected_pause_id": paused["pause_id"], "continue_downstream": False})
    assert client.request("GET", WORKFLOW, 200)["run"]["pause_id"] == paused["pause_id"]
    newer_pause = client.request("POST", f"{WORKFLOW}/run", 200, {"action": "pause"})["run"]
    assert newer_pause["pause_id"] != paused["pause_id"]
    client.request("POST", f"{WORKFLOW}/run", 409, {"action": "resume", "expected_pause_id": paused["pause_id"]})
    paused = newer_pause
    edited = client.request("POST", f"{WORKFLOW}/patch_live", 200, {"edits": [
        {"kind": "insert_after", "after": "inspect", "node": {
            "id": "verify", "type": "human_gate", "prompt": "Verify the receipt.",
        }},
    ]})
    assert edited["run"]["graph_revision"] == 2
    assert [node["id"] for node in edited["run_definition"]["nodes"]] == ["inspect", "verify"]
    assert client.request("GET", WORKFLOW, 200)["definition"]["nodes"][0]["end"] == "passed"
    client.request("POST", f"{WORKFLOW}/run", 200, {"action": "approve_gate"})
    wait_event(reader, "workflow.node_updated", lambda event: event["run"]["status"] == "paused")
    client.request("POST", f"{WORKFLOW}/run", 200, {"action": "resume", "expected_pause_id": paused["pause_id"]})
    wait_event(reader, "workflow.node_updated", lambda event: event["run"]["node_id"] == "verify")
    client.request("POST", f"{WORKFLOW}/run", 200, {"action": "approve_gate"})
    wait_event(reader, "workflow.node_updated", lambda event: event["run"]["status"] == "finished")
    # Existing v1 replay requests continue downstream when no user pause exists.
    client.request("POST", f"{WORKFLOW}/replay_node", 200, {"node_id": "verify"})
    result = wait_event(reader, "workflow.node_updated", lambda event: event["run"]["node_id"] == "verify")
    assert result["run"]["run_id"] == run_id
    assert result["run"]["nodes"] == [
        {"id": "inspect", "status": "passed"}, {"id": "verify", "status": "awaiting_human"},
    ], result
    assert result["run"]["work_uid"] is None, result
    latest = client.request("GET", "/events/latest", 200)["events"]
    assert {"workflow.node_updated", "fleet.tree_updated", "charter.issued"} <= {
        event.get("type") for event in latest
    }


def secondary_space(client, reader, root):
    other = root.parent / "secondary"
    other.mkdir()
    opened = client.request("POST", f"{API}/spaces/open", 200, {"path": str(other)})
    space_id = opened["space_id"]
    scoped = f"?space_id={space_id}"
    client.request("GET", f"{API}/fleet/tree{scoped}", 403)
    client.request("GET", f"{API}/workflows?space_id=unknown", 404)
    client.request("GET", f"{API}/charters{scoped}&space_id=other", 400)
    client.request("POST", f"{API}/spaces/{space_id}/trust", 200, {"trusted": True})

    assert client.request("GET", f"{API}/fleet/tree{scoped}", 200) == {"tree": []}
    assert client.request("GET", f"{API}/tasks{scoped}", 200) == {"tasks": []}
    assert client.request("GET", f"{API}/workflows{scoped}", 200)["ids"] == []
    assert client.request("GET", f"{API}/workflow-runs{scoped}", 200)["ids"] == []
    assert client.request("GET", f"{API}/charters{scoped}", 200)["ids"] == []
    client.request("GET", CHARTER + scoped, 404)

    before = client.request("GET", CHARTER, 200)
    charter = before["charter"] | {"mission": "Review only the secondary Space"}
    saved = client.request("PUT", CHARTER + scoped, 200, charter)
    assert saved["charter"]["mission"] == charter["mission"], saved
    assert client.request("GET", CHARTER, 200) == before
    wait_event(reader, "charter.issued", lambda event: event.get("space_id") == space_id)

    startup = (root / ".kiana/workflows/evidence.yaml").read_text()
    yaml = startup.replace("Inspect the fixture.", "Inspect only the secondary Space.")
    client.request("PUT", WORKFLOW + scoped, 200, {"yaml": yaml})
    assert (other / ".kiana/workflows/evidence.yaml").read_text() == yaml
    assert client.request("GET", WORKFLOW, 200)["yaml"] == startup
    started = client.request("POST", f"{WORKFLOW}/run{scoped}", 200, {"inputs": {}})["run"]
    assert started["run_id"] not in client.request("GET", f"{API}/workflow-runs", 200)["ids"]
    assert started["run_id"] in client.request("GET", f"{API}/workflow-runs{scoped}", 200)["ids"]
    wait_event(reader, "workflow.node_updated", lambda event: event.get("space_id") == space_id)

    agent = client.request("POST", f"{API}/fleet/spawn{scoped}", 200, {
        "role": "reviewer", "task": "Inspect the secondary Space only", "charter_id": "review-one",
    })["agent_id"]
    startup_tree = client.request("GET", f"{API}/fleet/tree", 200)["tree"]
    assert not any(row["agent_id"] == agent for row in startup_tree), startup_tree
    wait_event(reader, "fleet.tree_updated", lambda event: event.get("space_id") == space_id
               and any(row["agent_id"] == agent for row in event["tree"]))
    hello = client.rpc("hello", {
        "protocol": {"min": 1, "max": 1}, "protocol_schema": {"min": 3, "max": 3},
        "client": {"purpose": "daemon-rpc"},
    })
    assert hello["result"]["schema_version"] == 3, hello
    secondary_work = client.request("POST", f"/work{scoped}", 200, {
        "objective": "Check isolated acceptance reads", "acceptance_criteria": ["Use the secondary session"],
    })["work"]["workUid"]
    for method, params in [
        ("acceptance.get", {"work_uid": secondary_work}),
        ("detail.read", {"kind": "return_view", "id": secondary_work}),
    ]:
        assert client.rpc(method, params)["error"]["code"] == "E_NOT_FOUND"
        scoped_view = client.rpc(method, params | {"space_id": space_id})
        assert "view" in scoped_view["result"], scoped_view

    client.request("POST", f"{API}/spaces/{space_id}/trust", 200, {"trusted": False})
    client.request("GET", CHARTER + scoped, 403)


def diagnostics(client, root):
    preview_path = f"{API}/diagnostics/bundle/preview"
    export_path = f"{API}/diagnostics/bundle/export"
    agent = root.parent / "agent"
    agent.mkdir(exist_ok=True)
    (agent / "auth.json").write_text('{"custom":{"type":"api_key","key":"bare-fixture-stored-secret"}}')
    (agent / "models.json").write_text(
        '// Model overlays accept line comments.\n{"providers":{"custom":{"apiKey":"bare-fixture-model-secret"}}}'
    )
    (agent / "logs").mkdir(exist_ok=True)
    log = agent / "logs/kiana.log"
    original = (
        f"log record {client.token} bare-fixture-stored-secret bare-fixture-model-secret "
        f"sk-ProviderSyntheticFixture0123456789 {root.parent}/private/receipt.txt\n"
        "Authorization: Bearer fixture-header-0123456789.ABCD==\n"
    )
    log.write_text(original)
    client.request("GET", preview_path, 401, auth=False)
    client.request("POST", export_path, 401, auth=False)
    client.request("GET", preview_path, 403, Origin="https://unauthorized.example")
    client.request("OPTIONS", export_path, 204, auth=False, Origin="http://localhost:5173", **{
        "Access-Control-Request-Method": "POST", "Access-Control-Request-Headers": "authorization",
    })
    preview = client.request("GET", preview_path, 200)
    archive = client.request("POST", export_path, 200)
    with zipfile.ZipFile(io.BytesIO(archive)) as bundle:
        assert bundle.namelist() == preview["entries"]
        assert json.loads(bundle.read("redaction_report.json")) == preview["redaction"]
        for item in bundle.namelist():
            entry = bundle.read(item).decode()
            for marker in [client.token, str(root.parent), "bare-fixture-stored-secret",
                           "bare-fixture-model-secret", "ProviderSyntheticFixture",
                           "fixture-header-0123456789"]:
                assert marker not in entry, (item, marker)
        archived_log = bundle.read("logs/recent.log").decode()
        assert "log record" in archived_log and "~/private/receipt.txt" in archived_log, archived_log
    assert log.read_text() == original

    (agent / "auth.json").write_text('{"custom":')
    omitted = client.request("GET", preview_path, 200)
    assert omitted["redaction"]["log"]["omitted"], omitted
    blocked = client.request("POST", export_path, 200)
    with zipfile.ZipFile(io.BytesIO(blocked)) as bundle:
        assert bundle.read("logs/recent.log") == b""


def main(binary):
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory) / "workspace"
        root.mkdir()
        with host(binary, root) as client:
            agent_role(client)
            with client.websocket(f"/events?ticket={client.ticket()}") as (_, reader):
                fleet_and_charter(client, reader)
                workflow(client, reader, root)
                secondary_space(client, reader, root)
            diagnostics(client, root)


if __name__ == "__main__":
    main(sys.argv[1])
