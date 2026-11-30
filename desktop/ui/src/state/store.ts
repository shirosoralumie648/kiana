import {
  FOCUS_KIND_VALUES, FOREGROUND_EVENT_TYPE_VALUES, GATE_OUTCOME_VALUES, SCHEMA_VERSION,
  VERDICT_VALUES, WIRE_EVENT_TYPES, WORK_LIFECYCLE_VALUES,
} from "../api/schema.ts";
import type {
  ApprovalBinding, ApprovalCas, ApprovalDecision, ApprovalRequest, CompileReport, DeadlockDetected, DeltaEvent,
  DynamicRouting, EntryAppended, FailureEvent, FocusChanged, FocusResolution, ForegroundDelta,
  ForegroundSnapshot, InboxAdded, InboxItem, InboxReadEvent, InvalidationCounts, LocalRepair,
  MustNotChange, NotificationFact, ReadReceipt, ReceiptStatusChanged, SpecTestConflict,
  UiError, WorkForegroundView,
} from "../api/schema.ts";

export type { FocusResolution, ForegroundDelta, ForegroundSnapshot } from "../api/schema.ts";

export const MAX_DELTA_EVENTS = 500;
export const MAX_DELTA_BYTES = 1_048_576;
export const MAX_LINE_BYTES = 8_388_608;

type Index<T> = Readonly<Record<string, T | undefined>>;
type SyncStatus = "awaiting_snapshot" | "current" | "disconnected" | "resync_required";
type ReconciliationKind = "OutcomeUnknown" | "NeedsManualReconciliation" | "Failed";

interface WorkExtensions {
  readonly contract_hash?: string;
  readonly compile_report?: CompileReport;
  readonly concord_invalidations?: InvalidationCounts;
  readonly goal_must_not?: readonly MustNotChange[];
  readonly intent_edits?: readonly unknown[];
  readonly local_repairs?: readonly LocalRepair[];
}

export type DesktopWorkView = WorkForegroundView & WorkExtensions;

export interface WorkProjection {
  readonly view: DesktopWorkView;
  readonly specTestConflict: SpecTestConflict | null;
  readonly routingMode: DynamicRouting["strategy"] | null;
  readonly localRepairs: readonly LocalRepair[];
  readonly concordInvalidations: InvalidationCounts | null;
  readonly compileReport: CompileReport | null;
  readonly goalMustNot: readonly MustNotChange[];
  readonly intentEdits: readonly unknown[];
}

export interface ApprovalProjection {
  readonly binding: ApprovalBinding;
  readonly status: ApprovalRequest["status"];
  readonly deadline_at_ms: number;
  readonly decision_seq: number;
}

export interface ApprovalConflict {
  readonly approval_id: string;
  readonly decision_seq: number;
  readonly client: string;
  readonly time: number;
  readonly decision: ApprovalDecision;
}

export type DesktopSnapshot = Omit<ForegroundSnapshot, "work_views"> & {
  readonly work_views: readonly DesktopWorkView[];
  readonly approvals?: readonly ApprovalProjection[];
};

interface Banner {
  readonly reason: string;
  readonly as_of_seq: number;
}

export interface WorkbenchState {
  readonly syncStatus: SyncStatus;
  readonly readOnly: boolean;
  readonly lastSeq: number;
  readonly snapshot: ForegroundSnapshot | null;
  readonly banner: Banner | null;
  readonly approvalsMayBeStale: boolean;
  readonly factsMayBeStale: boolean;
  readonly focus: FocusResolution;
  readonly activeWorkUid: string | null;
  readonly works: Index<WorkProjection>;
  readonly inboxItems: Index<InboxItem>;
  readonly inboxRead: Index<number>;
  readonly inboxAck: Index<number>;
  readonly readReceipts: Index<ReadReceipt>;
  readonly notificationFacts: Index<Readonly<Partial<Record<NotificationFact, number>>>>;
  readonly reconciliation: Readonly<Record<ReconciliationKind, Index<UiError>>>;
  readonly approvals: readonly ApprovalProjection[];
  readonly approvalConflicts: Index<ApprovalConflict>;
  readonly expectedContracts: Index<string>;
  readonly laneSeq: Index<number>;
  readonly incompatibleWorks: Index<true>;
  readonly unknownEvents: number;
  readonly replayErrors: readonly string[];
}

function index<T>(): Index<T> {
  return Object.create(null);
}

function put<T>(entries: Index<T>, key: string, value: T): Index<T> {
  return Object.assign(Object.create(null), entries, { [key]: value });
}

function initialState(): WorkbenchState {
  return {
    syncStatus: "awaiting_snapshot", readOnly: true, lastSeq: 0, snapshot: null, banner: null,
    approvalsMayBeStale: false, factsMayBeStale: false, focus: { resolution: "none" }, activeWorkUid: null,
    works: index(), inboxItems: index(), inboxRead: index(), inboxAck: index(), readReceipts: index(),
    notificationFacts: index(),
    reconciliation: { OutcomeUnknown: index(), NeedsManualReconciliation: index(), Failed: index() },
    approvals: [], approvalConflicts: index(), expectedContracts: index(), laneSeq: index(),
    incompatibleWorks: index(), unknownEvents: 0, replayErrors: [],
  };
}

function blocked(state: WorkbenchState, syncStatus: "resync_required" | "disconnected", reason: string): WorkbenchState {
  return {
    ...state, syncStatus, readOnly: true, banner: { reason, as_of_seq: state.lastSeq },
    replayErrors: syncStatus === "resync_required" && state.syncStatus !== "resync_required"
      ? [...state.replayErrors, "E_RESYNC_REQUIRED"] : state.replayErrors,
  };
}

function seq(value: number): boolean {
  return Number.isSafeInteger(value) && value >= 0;
}

function project(view: DesktopWorkView, previous?: WorkProjection): WorkProjection {
  let localRepairs = view.local_repairs ?? previous?.localRepairs ?? [];
  if (view.local_repair && !localRepairs.some((repair) => repair.generation === view.local_repair?.generation)) {
    localRepairs = [...localRepairs, view.local_repair];
  }
  return {
    view,
    specTestConflict: view.acceptance.spec_test_conflict ?? null,
    routingMode: view.routing?.strategy ?? null,
    localRepairs,
    concordInvalidations: view.concord_invalidations ?? view.compile_report?.invalidation_counts
      ?? previous?.concordInvalidations ?? null,
    compileReport: view.compile_report ?? previous?.compileReport ?? null,
    goalMustNot: view.goal_must_not ?? previous?.goalMustNot ?? [],
    intentEdits: view.intent_edits ?? previous?.intentEdits ?? [],
  };
}

function updateWork(state: WorkbenchState, uid: string, update: (view: DesktopWorkView) => DesktopWorkView): WorkbenchState {
  const current = state.works[uid];
  if (!current) return state;
  return { ...state, works: put(state.works, uid, project(update(current.view), current)) };
}

function projectApproval(approval: ApprovalProjection): ApprovalProjection {
  const {
    approval_id, work_uid, run_id, tool_call_id, attempt, owner_epoch, tool_fingerprint,
    args_digest, resource_scope_digest, policy_hash, policy_seq, grant_id, principal_id,
    agent_chain, binding_version, request_digest,
  } = approval.binding;
  return {
    binding: {
      approval_id, work_uid, run_id, tool_call_id, attempt, owner_epoch, tool_fingerprint,
      args_digest, resource_scope_digest, policy_hash, policy_seq, grant_id, principal_id,
      agent_chain: [...agent_chain], binding_version, request_digest,
    },
    status: approval.status, decision_seq: approval.decision_seq, deadline_at_ms: approval.deadline_at_ms,
  };
}

function sortApprovals(approvals: ApprovalProjection[]): readonly ApprovalProjection[] {
  return approvals.sort((left, right) => left.deadline_at_ms - right.deadline_at_ms
    || left.binding.approval_id.localeCompare(right.binding.approval_id));
}

function applyApproval(state: WorkbenchState, value: ApprovalProjection): WorkbenchState {
  const id = value.binding.approval_id;
  const previous = state.approvals.find((approval) => approval.binding.approval_id === id);
  if (previous && (value.decision_seq < previous.decision_seq
    || (value.decision_seq === previous.decision_seq && value.status === "Pending" && previous.status !== "Pending"))) {
    return state;
  }
  return {
    ...state,
    approvals: sortApprovals([...state.approvals.filter((approval) => approval.binding.approval_id !== id), projectApproval(value)]),
  };
}

function activeWork(focus: FocusResolution): string | null {
  return focus.resolution === "applied" && "work_uid" in focus ? focus.work_uid : null;
}

function installSnapshot(state: WorkbenchState, input: DesktopSnapshot): WorkbenchState {
  if (!input || input.schema_version !== SCHEMA_VERSION || !seq(input.watermark_seq)
    || typeof input.session_id !== "string" || typeof input.focus?.resolution !== "string"
    || !Array.isArray(input.work_views) || !Array.isArray(input.candidates) || !input.inbox_counts) {
    return blocked(state, "resync_required", "snapshot_invalid");
  }
  const { schema_version, session_id, watermark_seq, focus, candidates, inbox_counts, incomplete } = input;
  const sameSession = state.snapshot?.session_id === session_id;
  if (sameSession && watermark_seq < state.lastSeq) return blocked(state, "resync_required", "snapshot_regressed");
  const work_views = input.work_views.map((work) => {
    const knownStates = WORK_LIFECYCLE_VALUES.some((value) => value === work.lifecycle)
      && (work.acceptance.verdict == null || VERDICT_VALUES.some((value) => value === work.acceptance.verdict))
      && (work.acceptance.gate_outcome == null || GATE_OUTCOME_VALUES.some((value) => value === work.acceptance.gate_outcome));
    return { ...work, incomplete: work.incomplete || !knownStates };
  });
  const snapshot = { schema_version, session_id, watermark_seq, focus, candidates, inbox_counts, work_views, incomplete };
  const recovering = state.syncStatus === "disconnected" || state.syncStatus === "resync_required";
  const clean = initialState();
  const approvals = sortApprovals((input.approvals ?? []).map(projectApproval));
  const preserve = sameSession ? {
    inboxRead: state.inboxRead, inboxAck: state.inboxAck, readReceipts: state.readReceipts,
    notificationFacts: state.notificationFacts, approvalConflicts: state.approvalConflicts,
    reconciliation: state.reconciliation,
  } : {};
  return synchronize({
    ...clean, ...preserve, snapshot, focus, activeWorkUid: activeWork(focus),
    syncStatus: "current", lastSeq: watermark_seq, approvals,
    expectedContracts: sameSession || !state.snapshot ? state.expectedContracts : clean.expectedContracts,
    approvalsMayBeStale: recovering, factsMayBeStale: recovering,
    replayErrors: state.replayErrors, unknownEvents: state.unknownEvents,
    works: Object.assign(Object.create(null), Object.fromEntries(work_views.map((view) => [view.work_uid, project(view)]))),
  });
}

function synchronize(state: WorkbenchState): WorkbenchState {
  if (!state.snapshot || state.syncStatus !== "current") return state;
  const snapshot = {
    ...state.snapshot, focus: state.focus, watermark_seq: state.lastSeq,
    work_views: state.snapshot.work_views.map((work) => state.works[work.work_uid]?.view ?? work),
  };
  const readOnly = snapshot.incomplete || snapshot.work_views.some((view) => view.incomplete)
    || Object.keys(state.incompatibleWorks).length > 0
    || !FOCUS_KIND_VALUES.some((kind) => kind === state.focus.resolution);
  return { ...state, snapshot, readOnly };
}

function checkContract(state: WorkbenchState, event: DeltaEvent): WorkbenchState {
  const expected = state.expectedContracts[event.work_uid] ?? state.works[event.work_uid]?.view.contract_hash;
  if (expected && event.contract_hash && expected !== event.contract_hash) {
    return { ...state, incompatibleWorks: put(state.incompatibleWorks, event.work_uid, true) };
  }
  return state;
}

function applyEvent(state: WorkbenchState, event: DeltaEvent): WorkbenchState {
  const { work_uid: uid, seq: at } = event;
  state = checkContract({ ...state, laneSeq: put(state.laneSeq, uid, at) }, event);
  if (state.incompatibleWorks[uid]) return state;
  const snapshot = state.snapshot!;

  switch (event.type) {
    case "focus_changed": {
      const { focus, candidates } = event.payload as FocusChanged;
      return { ...state, focus, activeWorkUid: activeWork(focus), snapshot: { ...snapshot, candidates } };
    }
    case "entry_appended": {
      const { timeline_cursor, work_view } = event.payload as EntryAppended;
      if (work_view && !state.works[uid]) {
        const view = { ...work_view, as_of_seq: at };
        return {
          ...state, snapshot: { ...snapshot, work_views: [...snapshot.work_views, view] },
          works: put(state.works, uid, project(view)),
        };
      }
      return updateWork(state, uid, (view) => ({
        ...view, ...work_view, timeline_cursor, as_of_seq: at,
      }));
    }
    case "inbox_added": {
      const { item, counts } = event.payload as InboxAdded;
      return { ...state, snapshot: { ...snapshot, inbox_counts: counts }, inboxItems: put(state.inboxItems, item.id, item) };
    }
    case "inbox_read": {
      const { id, counts } = event.payload as InboxReadEvent;
      const item = state.inboxItems[id];
      return {
        ...state, snapshot: { ...snapshot, inbox_counts: counts }, inboxRead: put(state.inboxRead, id, at),
        inboxItems: item ? put(state.inboxItems, id, { ...item, read: true }) : state.inboxItems,
      };
    }
    case "receipt_status_changed": {
      const { status } = event.payload as ReceiptStatusChanged;
      return updateWork(state, uid, (view) => ({ ...view, last_receipt_status: status, as_of_seq: at }));
    }
    case "work.routing_changed":
      return updateWork(state, uid, (view) => ({ ...view, routing: event.payload as DynamicRouting, as_of_seq: at }));
    case "work.local_repair": {
      const repair = event.payload as LocalRepair;
      return updateWork(state, uid, (view) => (view.local_repair?.generation ?? -1) > repair.generation
        ? view : { ...view, local_repair: repair, as_of_seq: at });
    }
    case "work.deadlock_detected":
      return updateWork(state, uid, (view) => ({ ...view, deadlock_detected: event.payload as DeadlockDetected, as_of_seq: at }));
    case "work.failure_event":
      return updateWork(state, uid, (view) => ({ ...view, failure_event: event.payload as FailureEvent, as_of_seq: at }));
    default:
      return updateWork({ ...state, unknownEvents: state.unknownEvents + 1 }, uid, (view) => ({ ...view, incomplete: true }));
  }
}

function reduceDelta(state: WorkbenchState, delta: ForegroundDelta, rawBytes?: number): WorkbenchState {
  if (state.syncStatus === "awaiting_snapshot") return blocked(state, "resync_required", "snapshot_missing");
  if (state.syncStatus !== "current") return state;
  const bytes = rawBytes ?? new TextEncoder().encode(JSON.stringify(delta)).byteLength;
  if (!seq(bytes) || bytes > MAX_DELTA_BYTES || delta.events.length > MAX_DELTA_EVENTS
    || delta.from_seq !== state.lastSeq || !seq(delta.to_seq) || delta.to_seq < delta.from_seq
    || delta.events.some((event) => !event || !seq(event.seq) || event.seq > delta.to_seq)) {
    return blocked(state, "resync_required", "delta_out_of_sync");
  }

  let next = state;
  for (const event of [...delta.events].sort((left, right) => left.seq - right.seq)) {
    if (event.seq > state.lastSeq && event.seq > (next.laneSeq[event.work_uid] ?? -1)) {
      if (!foregroundTypes.has(event.type) && isRequired(event)) {
        return blocked(state, "resync_required", "unknown_required_event");
      }
      next = applyEvent(next, event);
    }
  }
  return synchronize({ ...next, lastSeq: delta.to_seq });
}

function isRequired(event: DeltaEvent): boolean {
  return ("required" in event && event.required === true)
    || (!!event.payload && typeof event.payload === "object" && "required" in event.payload
      && event.payload.required === true);
}

const foregroundTypes = new Set<string>(FOREGROUND_EVENT_TYPE_VALUES);
const wireEventTypes = new Set<string>(WIRE_EVENT_TYPES);
const approvalStatusEvents = new Set([
  "approval.expired", "approval.invalidated", "approval.superseded",
  "approval.execution_started", "approval.execution_result",
]);
const dynamicTypes = new Set([
  "work.routing_changed", "work.local_repair", "work.deadlock_detected", "work.failure_event",
]);

export type WorkbenchAction =
  | { readonly type: "snapshot"; readonly snapshot: DesktopSnapshot }
  | { readonly type: "delta"; readonly delta: ForegroundDelta; readonly rawBytes?: number }
  | { readonly type: "disconnected" | "resync"; readonly reason: string }
  | { readonly type: "inboxRead" | "inboxAck"; readonly id: string; readonly at: number }
  | { readonly type: "readReceipt"; readonly receipt: ReadReceipt }
  | { readonly type: "notificationFact"; readonly id: string; readonly fact: NotificationFact; readonly at: number }
  | { readonly type: "approval"; readonly approval: ApprovalProjection }
  | { readonly type: "approvalConflict"; readonly conflict: ApprovalConflict }
  | { readonly type: "reconciliation"; readonly namespace: ReconciliationKind; readonly id: string; readonly error: UiError }
  | { readonly type: "expectedContract"; readonly workUid: string; readonly hash: string }
  | { readonly type: "frameError"; readonly reason: string }
  | { readonly type: "event"; readonly event: DeltaEvent; readonly watermark: number };

export function reduceWorkbench(state: WorkbenchState, action: WorkbenchAction): WorkbenchState {
  switch (action.type) {
    case "snapshot": return installSnapshot(state, action.snapshot);
    case "delta": return reduceDelta(state, action.delta, action.rawBytes);
    case "disconnected": return blocked(state, "disconnected", action.reason);
    case "resync": return blocked(state, "resync_required", action.reason);
    case "inboxRead":
    case "inboxAck":
      return { ...state, [action.type]: put(state[action.type], action.id, action.at) };
    case "readReceipt":
      return {
        ...state,
        readReceipts: put(state.readReceipts, JSON.stringify([action.receipt.receipt_id, action.receipt.client_id]), action.receipt),
      };
    case "notificationFact": {
      const facts = state.notificationFacts[action.id] ?? {};
      if (facts[action.fact] !== undefined) return state;
      return { ...state, notificationFacts: put(state.notificationFacts, action.id, { ...facts, [action.fact]: action.at }) };
    }
    case "approval": return applyApproval(state, action.approval);
    case "approvalConflict": {
      const { approval_id, decision_seq, client, time, decision } = action.conflict;
      if ((state.approvalConflicts[approval_id]?.decision_seq ?? -1) >= decision_seq) return state;
      return {
        ...state, approvalConflicts: put(state.approvalConflicts, approval_id, { approval_id, decision_seq, client, time, decision }),
      };
    }
    case "reconciliation":
      return {
        ...state, reconciliation: {
          ...state.reconciliation,
          [action.namespace]: put(state.reconciliation[action.namespace], action.id, action.error),
        },
      };
    case "expectedContract":
      return { ...state, expectedContracts: put(state.expectedContracts, action.workUid, action.hash) };
    case "frameError":
      return { ...state, replayErrors: [...state.replayErrors, action.reason] };
    case "event": {
      if (state.syncStatus !== "current" || action.watermark < state.lastSeq
        || action.event.seq <= (state.laneSeq[action.event.work_uid] ?? -1)) return state;
      const { type, payload } = action.event;
      if (dynamicTypes.has(type)) return synchronize(applyEvent(state, action.event));
      if (type === "approval.requested") return applyApproval(state, payload as ApprovalRequest);
      if (approvalStatusEvents.has(type)) {
        const change = payload as ApprovalCas;
        const previous = state.approvals.find((approval) => approval.binding.approval_id === change.approval_id);
        return previous ? applyApproval(state, { ...previous, ...change }) : state;
      }
      if (wireEventTypes.has(type)) return state;
      if (isRequired(action.event)) return blocked(state, "resync_required", "unknown_required_event");
      return synchronize({ ...state, lastSeq: action.watermark, unknownEvents: state.unknownEvents + 1 });
    }
  }
}

interface ForegroundFrame {
  readonly kind: "event";
  readonly type: string;
  readonly schema_version: number;
  readonly work_uid: string;
  readonly seq: number;
  readonly watermark: number;
  readonly contract_hash?: string;
  readonly required?: boolean;
  readonly payload: unknown;
}

export function createWorkbenchStore() {
  let state = initialState();
  const listeners = new Set<() => void>();
  function dispatch(action: WorkbenchAction) {
    const next = reduceWorkbench(state, action);
    if (next === state) return;
    state = next;
    for (const listener of listeners) listener();
  }

  function applyFrame(frame: ForegroundFrame, rawDeltaBytes?: number) {
    switch (frame.type) {
      case "foreground.snapshot": {
        const snapshot = frame.payload as DesktopSnapshot;
        if (!snapshot || snapshot.watermark_seq !== frame.watermark || frame.schema_version !== snapshot.schema_version) {
          return dispatch({ type: "frameError", reason: "E_INVALID_PARAMS" });
        }
        return dispatch({ type: "snapshot", snapshot });
      }
      case "foreground.delta": {
        const delta = frame.payload as ForegroundDelta;
        if (!delta || !Array.isArray(delta.events) || delta.to_seq !== frame.watermark) {
          return dispatch({ type: "frameError", reason: "E_INVALID_PARAMS" });
        }
        return dispatch({ type: "delta", delta, rawBytes: rawDeltaBytes });
      }
      case "server.connected":
      case "server.heartbeat": return;
      case "overflow": return dispatch({ type: "resync", reason: "overflow" });
      default: return dispatch({ type: "event", event: frame, watermark: frame.watermark });
    }
  }

  function applyFrameLine(line: string) {
    if (new TextEncoder().encode(line).byteLength > MAX_LINE_BYTES) {
      return dispatch({ type: "frameError", reason: "E_LINE_TOO_LONG" });
    }
    let frame: ForegroundFrame;
    try {
      frame = JSON.parse(line);
    } catch {
      return dispatch({ type: "frameError", reason: "E_INVALID_PARAMS" });
    }
    if (!frame || frame.kind !== "event" || typeof frame.type !== "string"
      || !seq(frame.seq) || !seq(frame.watermark)) {
      return dispatch({ type: "frameError", reason: "E_INVALID_PARAMS" });
    }
    applyFrame(frame);
  }

  return {
    getState: () => state,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    dispatch,
    applySnapshot: (snapshot: DesktopSnapshot) => dispatch({ type: "snapshot", snapshot }),
    applyDelta: (delta: ForegroundDelta, rawBytes?: number) => dispatch({ type: "delta", delta, rawBytes }),
    setDisconnected: (reason: string) => dispatch({ type: "disconnected", reason }),
    applyFrame,
    applyFrameLine,
  };
}

export type WorkbenchStore = ReturnType<typeof createWorkbenchStore>;
