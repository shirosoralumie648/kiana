import { createSignal } from "solid-js";
import type { CharterDocument, FleetAgent, WorkflowRun } from "../../api/fleet.ts";
import type { DaemonEvent } from "../../api/kianaWire.ts";

export function createLiveFleet() {
  const [tree, setTree] = createSignal<readonly FleetAgent[]>();
  const [charters, setCharters] = createSignal<ReadonlyMap<string, CharterDocument>>(new Map());
  const [runs, setRuns] = createSignal<ReadonlyMap<string, WorkflowRun>>(new Map());

  function reset() {
    setTree(undefined);
    setCharters(new Map());
    setRuns(new Map());
  }

  function onEvent(event: DaemonEvent) {
    // The latest-page response retains the feed envelope. Local WebSocket frames are flat.
    const data = event.data ?? event;
    switch (event.type) {
      case "fleet.tree_updated":
        if (Array.isArray(data.tree)) setTree(data.tree as readonly FleetAgent[]);
        break;
      case "charter.issued":
        if (typeof data.charter_id === "string" && data.charter && typeof data.estimated_tokens === "number"
          && typeof data.token_limit === "number") {
          const id = data.charter_id;
          const document = { charter: data.charter, estimated_tokens: data.estimated_tokens, token_limit: data.token_limit } as CharterDocument;
          setCharters(previous => new Map(previous).set(id, document));
        }
        break;
      case "workflow.node_updated":
        if (typeof data.workflow_id === "string" && data.run) {
          const id = data.workflow_id;
          setRuns(previous => new Map(previous).set(id, data.run as WorkflowRun));
        }
    }
  }

  return { tree, charters, runs, reset, onEvent };
}
