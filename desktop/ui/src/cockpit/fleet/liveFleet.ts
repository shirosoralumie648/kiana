import { createSignal } from "solid-js";
import type { CharterDocument, FleetAgent, WorkflowRun } from "../../api/fleet.ts";
import type { DaemonEvent } from "../../api/kianaWire.ts";

const emptyCharters: ReadonlyMap<string, CharterDocument> = new Map();
const emptyRuns: ReadonlyMap<string, WorkflowRun> = new Map();

export function createLiveFleet() {
  const [trees, setTrees] = createSignal(new Map<string | undefined, readonly FleetAgent[]>());
  const [charters, setCharters] = createSignal(new Map<string | undefined, ReadonlyMap<string, CharterDocument>>());
  const [runs, setRuns] = createSignal(new Map<string | undefined, ReadonlyMap<string, WorkflowRun>>());

  function reset() {
    setTrees(new Map());
    setCharters(new Map());
    setRuns(new Map());
  }

  function onEvent(event: DaemonEvent) {
    // The latest-page response retains the feed envelope. Local WebSocket frames are flat.
    const data = event.data ?? event;
    const scope = data.space_id ?? event.space_id;
    const spaceId = typeof scope === "string" ? scope : undefined;
    switch (event.type) {
      case "fleet.tree_updated":
        if (Array.isArray(data.tree)) setTrees(previous => new Map(previous).set(spaceId, data.tree as readonly FleetAgent[]));
        break;
      case "charter.issued":
        if (typeof data.charter_id === "string" && data.charter && typeof data.estimated_tokens === "number"
          && typeof data.token_limit === "number") {
          const id = data.charter_id;
          const document = { charter: data.charter, estimated_tokens: data.estimated_tokens, token_limit: data.token_limit } as CharterDocument;
          setCharters(previous => new Map(previous).set(spaceId, new Map(previous.get(spaceId)).set(id, document)));
        }
        break;
      case "workflow.node_updated":
        if (typeof data.workflow_id === "string" && data.run) {
          const id = data.workflow_id;
          setRuns(previous => new Map(previous).set(spaceId, new Map(previous.get(spaceId)).set(id, data.run as WorkflowRun)));
        }
    }
  }

  return {
    tree: (spaceId?: string, startup = false) => trees().get(spaceId) ?? (startup ? trees().get(undefined) : undefined),
    charters: (spaceId?: string, startup = false) => charters().get(spaceId) ?? (startup ? charters().get(undefined) : undefined) ?? emptyCharters,
    runs: (spaceId?: string, startup = false) => runs().get(spaceId) ?? (startup ? runs().get(undefined) : undefined) ?? emptyRuns,
    reset, onEvent,
  };
}
