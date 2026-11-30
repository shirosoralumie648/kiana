import {
  buildAcceptanceBar, buildApprovalCenter, buildApprovalTimelineSummary, buildBudgetPanel,
  buildCompileReportRow, buildEvidenceChip, buildFactRow, buildFourLayerStrip, buildHandoffView,
  buildInboxItem, buildMemoryCandidateCard, buildNotificationItem, buildPmDecisionCard, buildReceiptCard,
  buildReturnView, buildSpecTestConflictCard, buildSubPmTree, buildUnwiredRegistry,
} from "./objects.ts";
import type { ApprovalCenterInput, FourLayers, InboxItemInput, ReturnInput } from "./objects.ts";
import { display, LENS_TABS, node, write } from "./types.ts";
import type { Json, LayoutMode, LensTab, RouteId, Translator, ViewOptions, ViewportClass, VNode } from "./types.ts";

export interface ResolvedRoute {
  id: RouteId;
  href: string;
  work_uid?: string;
  redirect?: boolean;
  picker?: boolean;
}

export function workHref(uid: string) {
  return `/work/${encodeURIComponent(uid)}`;
}

export function resolveRoute(path: string, lastFocusedWorkUid?: string | null): ResolvedRoute {
  const pathname = path.split(/[?#]/, 1)[0];
  if (pathname === "/" && lastFocusedWorkUid) {
    return { id: "/work/:work_uid", href: workHref(lastFocusedWorkUid), work_uid: lastFocusedWorkUid, redirect: true };
  }
  if (pathname === "/") return { id: "/work", href: "/work", picker: true };
  if (pathname === "/work" || pathname === "/inbox" || pathname === "/approvals" || pathname === "/settings") {
    return { id: pathname, href: pathname };
  }
  const match = /^\/work\/([^/]+)\/?$/.exec(pathname);
  if (match) {
    try {
      const uid = decodeURIComponent(match[1]);
      if (uid !== "." && uid !== ".." && !/[\u0000-\u001f\u007f]/.test(uid)) {
        return { id: "/work/:work_uid", href: workHref(uid), work_uid: uid };
      }
    } catch {
      return { id: "/work", href: "/work", picker: true };
    }
  }
  return { id: "/work", href: "/work", picker: true };
}

export interface ConnectionStatus {
  state: "ready" | "starting" | "disconnected" | "resyncing";
  as_of_seq?: number;
  recovered?: boolean;
}

export function buildConnectionBanner(connection: ConnectionStatus): VNode | undefined {
  if (connection.state === "ready" && !connection.recovered) return;
  const message = connection.state === "ready" ? "Snapshot recovered. Approval deadlines and fact versions may have changed."
    : `${{ starting: "Connecting", disconnected: "Disconnected", resyncing: "Resynchronizing" }[connection.state]} — read-only. as_of_seq=${connection.as_of_seq ?? "Unknown"}`;
  return node("p", { class: "banner", role: "status", "data-testid": "connection-banner" }, message);
}

export const EMPTY_STATES = {
  no_work: ["No Work yet", "Create or import Work", "/settings"],
  no_focus: ["Choose or create Work", "Choose Work", "/work"],
  lens_empty: ["No objects in this Lens", "Back to overview", "?lens=overview"],
  inbox_empty: ["No pending items", "Back to Work", "/work"],
  approvals_empty: ["No approval requests", "Back to Work", "/work"],
} as const;
export type EmptyState = keyof typeof EMPTY_STATES;

export function buildEmptyState(kind: EmptyState, action?: VNode): VNode {
  const [message, label, href] = EMPTY_STATES[kind];
  return node("section", { "data-testid": `empty-${kind}`, class: "empty-state" },
    node("h2", undefined, message), action ?? node("a", { href }, label));
}

const failureCopy = {
  OutcomeUnknown: ["Approval / execution", "Inspect execution evidence before deciding what happened. Review only."],
  NeedsManualReconciliation: ["Work submission", "Record the outcome through Close or reconcile in Acceptance."],
  Failed: ["Run", "Inspect the failed run and its receipt. Review only."],
} as const;
export type FailureState = keyof typeof failureCopy;
export function buildFailureCard(state: FailureState, detail?: string): VNode {
  const [namespace, next] = failureCopy[state];
  return node("article", { class: "object-card", "data-testid": `failure-${state}` },
    node("h2", undefined, state), node("p", undefined, namespace),
    detail ? node("p", undefined, detail) : undefined, node("p", undefined, next));
}

export interface UiError {
  state: string;
  reason: string;
  message_key: string;
  message_args: readonly (string | number | boolean | null)[];
  doc_url?: string | null;
  trace_id?: string | null;
  retry_after_ms?: number | null;
  suggested_action?: Json;
}
const UI_ERROR_FIELDS = ["state", "reason", "message_key", "message_args", "doc_url",
  "trace_id", "retry_after_ms", "suggested_action"] as const;

const safeDoc = (url: string) => {
  try { return new URL(url).protocol === "https:"; } catch { return false; }
};
export function buildUiError(error: UiError, translate?: Translator): VNode {
  return node("article", { class: "object-card", "data-testid": "ui-error" },
    node("h2", undefined, translate?.(error.message_key, error.message_args) || error.message_key),
    node("dl", undefined, ...UI_ERROR_FIELDS.flatMap(key => [
      node("dt", { "data-error-field": key }, key),
      node("dd", undefined, key === "doc_url" && error.doc_url && safeDoc(error.doc_url)
        ? node("a", { href: error.doc_url }, error.doc_url) : display(error[key])),
    ])),
    error.trace_id ? { ...node("button", { type: "button" }, "Copy trace ID"), action: { kind: "copy", value: error.trace_id } } : undefined);
}

type Builder<T> = (input: T) => VNode | undefined;
const objectBuilders = {
  pm_decision: buildPmDecisionCard, receipt: buildReceiptCard, evidence: buildEvidenceChip, fact: buildFactRow,
  acceptance: buildAcceptanceBar, spec_test_conflict: buildSpecTestConflictCard, inbox_item: buildInboxItem,
  return_view: buildReturnView, handoff: buildHandoffView, approval_summary: buildApprovalTimelineSummary,
  memory_candidate: buildMemoryCandidateCard, budget: buildBudgetPanel, compile_report: buildCompileReportRow,
  sub_pm: buildSubPmTree, notification: buildNotificationItem,
};
type ObjectKind = keyof typeof objectBuilders;
type ObjectInput<K extends ObjectKind> = Parameters<typeof objectBuilders[K]>[0];
export type WorkObject = { [K in ObjectKind]: { kind: K; input: ObjectInput<K> } }[ObjectKind];
function buildObject<K extends ObjectKind>(object: { kind: K; input: ObjectInput<K> }, options: ViewOptions) {
  const builder = objectBuilders[object.kind] as Builder<ObjectInput<K>>;
  return builder({ ...object.input, translate: options.translate ?? object.input.translate, mode: options.mode ?? object.input.mode, readOnly: options.readOnly || object.input.readOnly });
}

interface RouteOptions extends ViewOptions {
  connection: ConnectionStatus;
}
export interface WorkListInput extends RouteOptions {
  works: readonly { work_uid: string; title: string; lifecycle?: string; layers?: FourLayers }[];
  picker?: boolean;
  create?: Readonly<Record<string, Json>>;
}
function heading(title: string, input: RouteOptions, ...children: (VNode | undefined)[]) {
  return node("main", { id: "main-content", tabIndex: -1 },
    node("h1", undefined, title), buildConnectionBanner(input.connection), ...children);
}
const readOnly = (input: RouteOptions) => Boolean(input.readOnly || input.connection.state !== "ready");

export function buildWorkListRoute(input: WorkListInput): VNode {
  const workList = node("ul", { class: "work-list", id: "work-picker" }, ...input.works.map(work =>
    node("li", undefined, node("a", { href: workHref(work.work_uid) }, work.title),
      work.layers ? buildFourLayerStrip({ ...work.layers, mode: input.mode }) :
        node("p", undefined, work.lifecycle ?? "Work state unknown"))));
  const create = node("form", undefined, write("Create or import Work", "work.create", input.create ?? {}, readOnly(input) || !input.create));
  return heading(input.translate?.("route.work") ?? "Work", input,
    input.picker ? buildEmptyState("no_focus", input.works.length
      ? node("a", { href: "#work-picker" }, "Choose Work") : create) : undefined,
    input.works.length ? workList : input.picker ? undefined : buildEmptyState("no_work", create));
}

export interface WorkbenchInput extends RouteOptions {
  work_uid: string;
  title?: string;
  layers?: FourLayers;
  lens?: LensTab;
  viewport?: ViewportClass;
  timeline?: readonly WorkObject[];
  lens_objects?: Partial<Record<LensTab, readonly WorkObject[]>>;
  return_view?: ReturnInput;
  messages?: readonly { author: string; text: string }[];
  expected_focus_epoch?: number;
  enter_focus_epoch?: number;
  prompt_available?: boolean;
  failures?: readonly { state: FailureState; detail?: string }[];
  error?: UiError;
}

const lensLabels: Record<LensTab, string> = {
  overview: "Overview", plan_contract: "Plan & contract", workers: "Workers", receipts: "Receipts",
  facts_context: "Facts & context", budget: "Budget", governance: "Governance", debug: "Debug",
};

export function buildWorkbenchRoute(input: WorkbenchInput): VNode {
  const selected = input.lens ?? "overview";
  const mode = input.mode ?? "work";
  const options = { mode, readOnly: readOnly(input), translate: input.translate };
  const visible = (object: WorkObject) => mode === "work" || ["acceptance", "approval_summary", "inbox_item", "spec_test_conflict"].includes(object.kind);
  const selectedObjects = (input.lens_objects?.[selected] ?? []).map(object => buildObject(object, options)).filter(Boolean);
  const lensPanel = node("section", { id: "lens-panel", "aria-label": lensLabels[selected] },
    ...selectedObjects, selected === "governance" ? buildUnwiredRegistry() :
      selectedObjects.length ? undefined : buildEmptyState("lens_empty", selected === "overview" ?
        node("a", { href: workHref(input.work_uid) + "#work-timeline" }, "Back to timeline") : undefined));
  const lensSheet = input.viewport === "single_col" || input.viewport === "too_small";
  const lens = mode === "work" ? node(lensSheet ? "details" : "aside", {
    class: "lens", "aria-label": "Lens", open: lensSheet && input.lens !== undefined ? true : undefined,
  }, node(lensSheet ? "summary" : "h2", undefined, "Lens"),
    node("nav", { "aria-label": "Lens views" }, ...LENS_TABS.map(tab => node("a", {
      href: `?lens=${tab}`, "aria-current": tab === selected ? "page" : undefined,
    }, lensLabels[tab]))), lensPanel) : undefined;
  const promptDisabled = options.readOnly || !input.prompt_available || input.expected_focus_epoch === undefined;
  return heading(input.title ?? input.work_uid, input,
    input.viewport === "too_small" ? node("div", { class: "banner" }, "Window is too small for the full layout. ",
      { ...node("button", { type: "button" }, "Use Simple layout"), action: { kind: "layout", mode: "simple" } }) : undefined,
    input.error ? buildUiError(input.error, input.translate) : undefined,
    ...(input.failures ?? []).map(failure => buildFailureCard(failure.state, failure.detail)),
    input.return_view ? buildReturnView({ ...input.return_view, ...options,
      expected_focus_epoch: input.enter_focus_epoch ?? input.return_view.expected_focus_epoch }) :
      input.enter_focus_epoch !== undefined ? node("form", undefined,
        write("Enter Work", "focus.use", { work_uid: input.work_uid, expected_focus_epoch: input.enter_focus_epoch }, options.readOnly)) : undefined,
    buildFourLayerStrip({ ...input.layers, ...options }),
    node("div", { class: `workspace-layout ${mode}` },
      mode === "work" ? node("nav", { class: "workspace-rail", "aria-label": "Workspace" }, node("a", { href: "/work" }, "All Work")) : undefined,
      node("section", { id: "work-timeline", "aria-label": "Work timeline" },
        ...(input.messages ?? []).map(message => node("article", { class: "object-card" }, node("h2", undefined, message.author), node("p", undefined, message.text))),
        ...(input.timeline ?? []).filter(visible).map(object => buildObject(object, options)),
        node("form", undefined, node("label", undefined, "Message",
          node("textarea", { name: "text", required: true, disabled: promptDisabled })),
          write("Send", "session.prompt", { work_uid: input.work_uid, expected_focus_epoch: input.expected_focus_epoch ?? null, attachments: [] }, promptDisabled))),
      lens));
}

export interface InboxRouteInput extends RouteOptions {
  items: readonly InboxItemInput[];
  completed?: number;
  unread?: number;
}
export function buildInboxRoute(input: InboxRouteInput): VNode {
  return heading(input.translate?.("route.inbox") ?? "Inbox", input, input.completed ?
    node("p", undefined, `${input.unread ?? input.items.filter(item => !item.read).length} unread, ${input.completed} completed`) : undefined,
    input.items.length ? undefined : input.completed ? undefined : buildEmptyState("inbox_empty"),
    ...input.items.map(item => buildInboxItem({ ...item, mode: input.mode, readOnly: readOnly(input) || item.readOnly })));
}

export function buildApprovalsRoute(input: RouteOptions & ApprovalCenterInput): VNode {
  return heading(input.translate?.("route.approvals") ?? "Approvals", input, buildApprovalCenter({ ...input, readOnly: readOnly(input) }),
    input.requests.length ? undefined : buildEmptyState("approvals_empty"));
}

export interface SettingsInput extends RouteOptions {
  model?: string;
  permission_mode?: string;
  locale?: string;
}
export function buildSettingsRoute(input: SettingsInput): VNode {
  const layout = (mode: LayoutMode) => ({
    ...node("button", { type: "button", "aria-pressed": mode === (input.mode ?? "work") }, mode === "simple" ? "Simple" : "Work"),
    action: { kind: "layout" as const, mode },
  });
  return heading(input.translate?.("route.settings") ?? "Settings", input, node("section", { class: "object-card" },
    node("h2", undefined, "Workbench layout"), layout("simple"), layout("work"),
    node("dl", undefined, ...([["Model", input.model], ["Permission mode", input.permission_mode], ["Locale", input.locale]] as const)
      .flatMap(([label, value]) => [node("dt", undefined, label), node("dd", undefined, value ?? "Unknown")]))),
    buildUnwiredRegistry());
}
