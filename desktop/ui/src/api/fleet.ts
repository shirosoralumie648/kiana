/** Wire contracts for agent fleets, role charters, and workflows. */

/** Lifecycle state reported for an agent. */
export type FleetAgentStatus = "queued" | "running" | "pausing" | "paused" | "cancelling" | "completed" | "failed" | "cancelled" | "handed_off";

/** An agent and its child agents in the fleet tree. */
export interface FleetAgent {
  readonly agent_id: string;
  readonly parent_id: string | null;
  readonly role: string;
  readonly model: string;
  readonly requested_thinking: string | null;
  readonly effective_thinking: string;
  readonly worktree: string | null;
  readonly status: FleetAgentStatus;
  readonly current_tool: string | null;
  readonly elapsed_ms: number;
  readonly tokens: number;
  readonly cost_usd: number;
  readonly needs_approval: boolean;
  readonly agent_revision: number;
  readonly charter_id: string | null;
  readonly children: readonly FleetAgent[];
}

/** Root agents returned by the fleet endpoint. */
export interface FleetTree { readonly tree: readonly FleetAgent[] }

/** Control request targeting an agent or fleet run. */
export type FleetAction =
  | { action: "send"; agent_id: string; kind: "steer"; text: string }
  | FleetPatchAction
  | { action: "handoff"; agent_id: string; request: { role: string; task: string; charter_id?: string;
      overrides?: { max_budget_usd: number } } }
  | { action: "pause" | "resume" | "cancel"; agent_id: string };

/** Requests a configuration patch, or decides an approval for one. */
export type FleetPatchAction =
  | { action: "patch"; agent_id: string; patch: { model: string; thinking?: string } }
  | { action: "patch"; agent_id: string; approval_id: string; approved: boolean };

/** A pending approval or the agent revision from a completed patch request. */
export type FleetPatchResponse = { readonly approval_id: string } | { readonly agent_revision: number | null };

/** Configuration for a reusable agent role. */
export interface RoleCharter {
  readonly charter_id: string;
  readonly issued_by: string;
  readonly base_template: string;
  readonly domain_expertise: string;
  readonly mission: string;
  readonly project_standards: readonly string[];
  readonly watch_outs: readonly string[];
  readonly frozen_interfaces: readonly string[];
  readonly deliverable_and_checks: {
    readonly artifacts: readonly string[];
    readonly required_checks: readonly string[];
  };
  readonly overrides: Readonly<Record<string, unknown>>;
}

/** A saved charter and its source representation. */
export interface CharterDocument {
  readonly charter: RoleCharter;
  readonly estimated_tokens: number;
  readonly token_limit: number;
}

/** One declared node in a workflow. */
export interface WorkflowNode {
  readonly id: string;
  readonly type: string;
  readonly next?: string | null;
  readonly end?: string | null;
  readonly [field: string]: unknown;
}

/** Serializable workflow definition and its nodes. */
export interface WorkflowDefinition {
  readonly schema_version: 1;
  readonly id: string;
  readonly entry: string;
  readonly nodes: readonly WorkflowNode[];
  readonly [field: string]: unknown;
}

/** Execution state for a workflow and its nodes. */
export interface WorkflowRun {
  readonly run_id: string;
  readonly work_uid: string | null;
  readonly graph_revision: number;
  readonly status: string;
  readonly node_id: string | null;
  readonly message: string | null;
  readonly outcome: "passed" | "failed" | null;
  readonly pause_requested: boolean;
  readonly budget: {
    readonly limit_usd: number;
    readonly spent_usd: number;
    readonly reserved_usd: number;
    readonly warning: boolean;
  } | null;
  readonly nodes: readonly { readonly id: string; readonly status: string }[];
}

/** A workflow definition, source, and available run state. */
export interface WorkflowDocument {
  readonly id: string;
  readonly yaml: string;
  readonly definition: WorkflowDefinition;
  readonly run: WorkflowRun | null;
  readonly run_definition: WorkflowDefinition | null;
}

/** Request to control a run, edit it live, or replay a node. */
export type WorkflowAction =
  | { action: "run"; command: "start" | "pause" | "resume" | "approve_gate"; inputs?: Record<string, unknown> }
  | { action: "patch_live"; edit: { kind: "insert_after"; after: string; node: WorkflowNode } |
      { kind: "update"; node_id: string; patch: { model?: string; thinking?: string; prompt?: string } } }
  | { action: "replay_node"; node_id: string };
