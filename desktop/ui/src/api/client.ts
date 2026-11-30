import {
  APPROVAL_DECISION_VALUES, IN_TAURI_INVOKES, OPERATION_MAP, V1_WORK_COMMANDS,
} from "./schema.ts";
import type {
  Accepted, ApprovalBatchResults, ApprovalCas, ApprovalDecide, ApprovalDecideBatch,
  AttentionAnswered, AttentionClaim, AttentionClaimed, AttentionResponse, CommandAccepted,
  ConfigGet, ConfigResponse, ConfigSet, DetailReadParams, DetailReadResponse, ErrorCode,
  FocusSlot, FocusUse, InboxAck, InboxRead,
  InboxReadResult, NotifyAck, UiError, WorkCommandRequest,
} from "./schema.ts";

type WriteInput<T> = Omit<T, "idempotency_key">;
type V1WorkCommand = typeof V1_WORK_COMMANDS[number];
type WorkInput = Omit<WriteInput<WorkCommandRequest>, "command" | "payload"> & (
  | { readonly command: "acceptance.accept_unverified"; readonly payload: {
    readonly confirm: true; readonly acknowledged_unverified: true; readonly [key: string]: unknown;
  } }
  | { readonly command: Exclude<V1WorkCommand, "acceptance.accept_unverified">; readonly payload: unknown }
);
type ApprovalInput = Omit<WriteInput<ApprovalDecide>, "scope"> & {
  readonly scope?: "session" | "local" | "project" | null;
};
type Empty = Readonly<Record<string, never>>;

interface Operations {
  focus_use: [WriteInput<FocusUse>, FocusSlot];
  inbox_read: [WriteInput<InboxRead>, InboxReadResult];
  inbox_ack: [WriteInput<InboxAck>, InboxReadResult];
  attention_claim: [WriteInput<AttentionClaim>, AttentionClaimed];
  attention_response: [WriteInput<AttentionResponse>, AttentionAnswered];
  detail_read: [DetailReadParams, DetailReadResponse];
  approval_decide: [ApprovalInput, ApprovalCas];
  approval_decide_batch: [WriteInput<ApprovalDecideBatch> & { readonly decision: "deny" }, ApprovalBatchResults];
  notify_ack: [WriteInput<NotifyAck>, Accepted];
  work_command: [WorkInput, CommandAccepted];
  host_status: [Empty, unknown];
  host_restart: [Empty, unknown];
  logs_tail: [{ readonly limit?: number }, unknown];
  schema_get: [Empty, unknown];
  settings_describe: [ConfigGet, ConfigResponse];
  settings_apply: [ConfigSet, ConfigResponse];
  evidence_open: [{ readonly evidence_id: string }, unknown];
}

export type DesktopCommand = keyof Operations;
export type DesktopPayload<C extends DesktopCommand> = Operations[C][0];
export type DesktopResult<C extends DesktopCommand> = Operations[C][1];

export interface DesktopBridge {
  invoke(command: DesktopCommand, payload: Readonly<Record<string, unknown>>): Promise<unknown>;
}

export { V1_WORK_COMMANDS } from "./schema.ts";

const supervisorCommands = [
  "host_status", "host_restart", "logs_tail", "schema_get", "settings_describe",
  "settings_apply", "evidence_open",
] as const satisfies readonly DesktopCommand[];
const allowed = new Set<string>([...IN_TAURI_INVOKES, "approval_decide_batch", ...supervisorCommands]);
const writes = new Set<DesktopCommand>([
  "focus_use", "inbox_read", "inbox_ack", "attention_claim", "attention_response",
  "approval_decide", "approval_decide_batch", "notify_ack", "work_command", "settings_apply",
]);
const deprecated = new Set(["work.verify", "work.accept", "work.reject"]);

type InOperation = Extract<typeof OPERATION_MAP[number], { v1_status: "in"; tauri_invoke: string }>;
type WireCommand = InOperation["wire_command"] | "approval.decide_batch";
type WireInvoke<C extends WireCommand> = C extends "approval.decide_batch"
  ? "approval_decide_batch" : Extract<InOperation, { wire_command: C }>["tauri_invoke"];
const wireInvokes = new Map<string, DesktopCommand>([["approval.decide_batch", "approval_decide_batch"]]);
for (const row of OPERATION_MAP) {
  if (row.v1_status === "in" && row.tauri_invoke) wireInvokes.set(row.wire_command, row.tauri_invoke);
}

function uiError(reason: ErrorCode, message_key: string, state: UiError["state"] = "error"): UiError {
  return {
    state, reason, message_key, message_args: [], doc_url: null, trace_id: "",
    retry_after_ms: null, suggested_action: null,
  };
}

function rejectCommand(command: unknown): never {
  if (typeof command === "string" && deprecated.has(command)) {
    throw uiError("E_DEPRECATED_METHOD", "error.deprecated_method");
  }
  throw uiError("E_CAPABILITY_DENIED", "error.command_unavailable");
}

function object(value: unknown): value is Readonly<Record<string, unknown>> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function containsOperationId(value: object): boolean {
  const visited = new Set<object>();
  const pending = [value];
  while (pending.length) {
    const item = pending.pop()!;
    if (visited.has(item)) continue;
    visited.add(item);
    if ("operation_id" in item) return true;
    for (const child of Object.values(item)) {
      if (child !== null && typeof child === "object") pending.push(child);
    }
  }
  return false;
}

export class DesktopApiClient {
  readonly #bridge: DesktopBridge;
  readonly #state: () => { readonly readOnly: boolean };
  readonly #pendingApprovals = new Set<string>();

  constructor(bridge: DesktopBridge, getState: () => { readonly readOnly: boolean }) {
    this.#bridge = bridge;
    this.#state = getState;
  }

  async invokeWire<C extends WireCommand>(
    command: C, payload: DesktopPayload<WireInvoke<C>>,
  ): Promise<DesktopResult<WireInvoke<C>>> {
    const invoke = wireInvokes.get(command);
    if (!invoke) rejectCommand(command);
    return this.invoke(invoke as WireInvoke<C>, payload);
  }

  async invoke<C extends DesktopCommand>(
    command: C, payload: DesktopPayload<C>,
  ): Promise<DesktopResult<C>> {
    if (!allowed.has(command)) rejectCommand(command);
    if (!object(payload) || containsOperationId(payload)) {
      throw uiError("E_INVALID_PARAMS", "error.invalid_payload");
    }

    const fields: Record<string, unknown> = { ...payload };
    const approvalIds: string[] = [];
    if (command === "approval_decide_batch") {
      if (fields.decision !== "deny") throw uiError("E_INVALID_PARAMS", "error.batch_deny_only");
      // The batch IPC implies deny. The host batch schema has no decision field.
      delete fields.decision;
      if (!Array.isArray(fields.items)) throw uiError("E_INVALID_PARAMS", "error.invalid_payload");
      for (const item of fields.items) {
        if (!object(item) || typeof item.approval_id !== "string" || "decision" in item) {
          throw uiError("E_INVALID_PARAMS", "error.invalid_payload");
        }
        approvalIds.push(item.approval_id);
      }
    }
    if (command === "approval_decide") {
      if (!APPROVAL_DECISION_VALUES.some((value) => value === fields.decision)
        || typeof fields.approval_id !== "string") {
        throw uiError("E_INVALID_PARAMS", "error.invalid_payload");
      }
      if (fields.decision === "allow_always" && !["session", "local", "project"].some((scope) => scope === fields.scope)) {
        throw uiError("E_INVALID_PARAMS", "error.approval_scope_required");
      }
      approvalIds.push(fields.approval_id);
    }
    if (command === "work_command") {
      const workCommand = fields.command;
      if (!V1_WORK_COMMANDS.some((value) => value === workCommand)) rejectCommand(workCommand);
      if (workCommand === "acceptance.accept_unverified"
        && (!object(fields.payload) || fields.payload.confirm !== true || fields.payload.acknowledged_unverified !== true)) {
        throw uiError("E_INVALID_PARAMS", "error.unverified_confirmation_required");
      }
    }

    if (writes.has(command)) {
      if (this.#state().readOnly) throw uiError("E_RESYNC_REQUIRED", "error.read_only", "offline");
      if (command !== "settings_apply") {
        fields.idempotency_key = crypto.randomUUID();
      }
    }
    if (approvalIds.some((id) => this.#pendingApprovals.has(id))) {
      throw uiError("E_BUSY", "error.approval_busy");
    }
    for (const id of approvalIds) this.#pendingApprovals.add(id);
    try {
      return await this.#bridge.invoke(command, fields) as DesktopResult<C>;
    } finally {
      for (const id of approvalIds) this.#pendingApprovals.delete(id);
    }
  }
}
