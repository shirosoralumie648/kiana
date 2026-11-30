import {
  COMPILE_ITEM_STATE_VALUES,
  EVIDENCE_STATUS_VALUES,
  FACT_STATE_VALUES,
  GATE_OUTCOME_VALUES,
  RECEIPT_STATUS_VALUES,
  TERMINAL_OUTCOME_VALUES,
  VERDICT_VALUES,
  WORK_LIFECYCLE_VALUES,
} from "../api/schema.ts";
import { display, node, write } from "./types.ts";
import type { Json, VNode, ViewOptions } from "./types.ts";

const p = (value: Json | undefined) => node("p", undefined, display(value));
const list = (items: readonly string[]) => items.length
  ? node("ul", undefined, ...items.map(item => node("li", undefined, item)))
  : p("None reported");
const fields = (entries: readonly (readonly [string, Json | undefined])[]) =>
  node("dl", undefined, ...entries.flatMap(([key, value]) => [node("dt", undefined, key), node("dd", undefined, display(value))]));
const section = (title: string, ...children: VNode[]) =>
  node("section", { "data-segment": title }, node("h3", undefined, title), ...children);
const card = (id: string, title: string, options: ViewOptions, ...children: (VNode | undefined)[]) =>
  node("article", { "data-testid": id, class: "object-card", "data-mode": options.mode ?? "work" },
    node("h2", undefined, title), ...children);
const disclosure = (title: string, ...children: VNode[]) =>
  node("details", undefined, node("summary", undefined, title), ...children);
const link = (label: string, href: string) => node("a", { href }, label);
const version = (source_version?: Json, as_of_seq?: number) => fields([["source_version", source_version], ["as_of_seq", as_of_seq]]);
const safeState = (val: string, states: readonly string[]) => states.includes(val) ? val : `unsupported_state (${val})`;
const status = (value: string) => {
  const pattern = ["Success", "Completed", "Passed", "Accepted"].includes(value) ? "[OK]"
    : ["Failed", "Rejected", "TimedOut", "SpecTestConflict"].includes(value) ? "[FAIL]"
    : ["Unverified", "Unverifiable", "UserAcceptedUnverified"].includes(value) ? "[UNVERIFIED]" : "[--]";
  return `${pattern} ${value === "UserAcceptedUnverified" ? "User accepted unverified" : value}`;
};

export interface FourLayers extends ViewOptions {
  run_terminal?: string | null;
  receipt_status?: string | null;
  verdict?: string | null;
  gate_outcome?: string | null;
  lifecycle?: string | null;
  settlement?: string | null;
  submission_seq?: number;
  verdict_submission_seq?: number;
  missing_reasons?: Partial<Record<"run" | "receipt" | "verdict" | "work", string>>;
  source_version?: Json;
  as_of_seq?: number;
}

export function buildFourLayerStrip(input: FourLayers): VNode {
  const mismatched = input.verdict_submission_seq !== undefined && input.verdict_submission_seq !== input.submission_seq;
  const layer = (key: keyof NonNullable<FourLayers["missing_reasons"]>, title: string, state: string | null | undefined, states: readonly string[], details?: string) =>
    section(title, p(state ? status(safeState(state, states)) : `[--] Not produced — ${input.missing_reasons?.[key]
      ?? (key === "verdict" && mismatched ? "Verdict belongs to a different submission" : "No value in the current snapshot")}`),
    ...(details ? [p(details)] : []));
  return card("four-layer-strip", "Work status", input,
    node("div", { class: "four-layers" },
      layer("run", "L1 Run", input.run_terminal, TERMINAL_OUTCOME_VALUES),
      layer("receipt", "L2 Receipt", input.receipt_status, RECEIPT_STATUS_VALUES),
      layer("verdict", "L3 Verdict + Gate", mismatched ? undefined : input.verdict, VERDICT_VALUES,
        !mismatched && input.gate_outcome ? safeState(input.gate_outcome, GATE_OUTCOME_VALUES) : undefined),
      layer("work", "L4 Work", input.lifecycle, WORK_LIFECYCLE_VALUES,
        input.settlement ? status(safeState(input.settlement, ["Accepted", "Rejected", "UserAcceptedUnverified"])) : undefined)),
    fields([["submission_seq", input.submission_seq]]), version(input.source_version, input.as_of_seq));
}

export function buildPmDecisionCard(input: ViewOptions & {
  type: string; status: string; candidates: readonly string[]; chosen?: string; rationale: string;
  ladder_tier?: Json; budget_impact?: Json; contract_revision?: Json;
  routing?: "SingleAgent" | "PmWorkers"; localRepair?: Json; goalContract?: { must_not: readonly string[] };
  intentEdit?: readonly { version: string | number; summary: string }[];
}): VNode {
  const details = fields([["Candidates", input.candidates], ["Chosen", input.chosen], ["Ladder tier", input.ladder_tier],
    ["Budget impact", input.budget_impact], ["Contract revision", input.contract_revision]]);
  return card("pm-decision", "PM decision", input, p(`${input.type} · ${input.status}`), p(input.rationale),
    input.routing ? p(`Routing: ${input.routing}`) : undefined,
    input.mode === "simple" ? disclosure("Decision details", details) : details,
    input.localRepair !== undefined ? section("LocalRepair scope", p(input.localRepair)) : undefined,
    input.goalContract ? section("GoalContract.must_not", list(input.goalContract.must_not)) : undefined,
    input.intentEdit ? section("IntentEdit version history", list(input.intentEdit.map(edit => `${edit.version}: ${edit.summary}`))) : undefined);
}

export interface EvidenceInput extends ViewOptions {
  state: string;
  sha256?: string;
  capture_status?: string;
  locator_id?: string;
}
export function buildEvidenceChip(input: EvidenceInput): VNode {
  const aliases: Record<string, string> = { captured: "Available", missing: "Missing", moved: "Moved", unverifiable: "Stale" };
  const state = safeState(Object.hasOwn(aliases, input.state) ? aliases[input.state] : input.state, EVIDENCE_STATUS_VALUES);
  const digest = /^(?:sha256:)?([0-9a-f]{64})$/i.exec(input.sha256 ?? "")?.[1];
  const label = state.startsWith("unsupported_state") ? "Unknown evidence state" : state;
  const capture = input.capture_status?.toLowerCase();
  const locator = input.locator_id && /^[a-z0-9][a-z0-9_.:-]{0,79}$/i.test(input.locator_id)
    && !/^[a-z]:/i.test(input.locator_id) ? input.locator_id : undefined;
  return node("span", { "data-testid": "evidence-chip", class: "evidence-chip", "data-mode": input.mode ?? "work" },
    label, locator ? ` · ${locator}` : undefined, capture && Object.hasOwn(aliases, capture) ? ` · ${capture}` : undefined,
    digest ? ` · SHA-256 ${digest.slice(0, 12).toLowerCase()}` : undefined);
}

export function buildReceiptCard(input: ViewOptions & {
  status: string; conclusion?: string; evidence: readonly EvidenceInput[]; applicable_version?: Json;
  unknowns: readonly string[]; risks: readonly string[]; source_version?: Json; as_of_seq?: number;
}): VNode {
  return card("receipt", "Receipt", input, p(status(safeState(input.status, RECEIPT_STATUS_VALUES))),
    section("Conclusion", p(input.conclusion ?? "Not produced")),
    section("Evidence & Locators", ...(input.evidence.length ? input.evidence.map(item => buildEvidenceChip({ ...item, mode: input.mode })) : [p("No evidence reported")])),
    section("Applicable Version", p(input.applicable_version)),
    section("Unknowns & Risks", fields([["Unknowns", input.unknowns], ["Risks", input.risks]])), version(input.source_version, input.as_of_seq));
}

export function buildFactRow(input: ViewOptions & {
  state: string; claim: string; applicable_version?: Json; needs_review?: boolean; impact_id?: string;
}): VNode {
  return card("fact", "Fact", input, p(safeState(input.state, FACT_STATE_VALUES)), p(input.claim),
    fields([["Applicable version", input.applicable_version]]), input.needs_review ? p("Needs review") : undefined,
    input.impact_id ? link("Concord invalidation impact", `#${encodeURIComponent(input.impact_id)}`) : undefined);
}

export const ACCEPTANCE_ACTIONS = ["acceptance.submit", "acceptance.prove", "acceptance.replan",
  "acceptance.close_or_reconcile", "acceptance.accept_unverified"] as const;
type AcceptanceAction = typeof ACCEPTANCE_ACTIONS[number];
export interface AcceptanceInput extends ViewOptions {
  verdict?: string;
  gate_outcome?: string;
  submission_seq?: number;
  stale_facts?: number;
  tested_sha?: string;
  accepted_sha?: string;
  source_version?: Json;
  as_of_seq?: number;
  commands?: Partial<Record<AcceptanceAction, Readonly<Record<string, Json>>>>;
}
const checkbox = (name: string, label: string, disabled = false) =>
  node("label", undefined, node("input", { type: "checkbox", name, required: true, disabled }), label);
const form = (...children: (VNode | undefined)[]) => node("form", undefined, ...children);
const dialog = (title: string, ...children: (VNode | undefined)[]) =>
  node("dialog", { role: "alertdialog", "aria-modal": "true", "aria-label": title },
    node("h3", undefined, title), ...children,
    { ...node("button", { type: "button" }, "Cancel"), action: { kind: "dismiss" } });
const dialogTrigger = (label: string, disabled: boolean, content: VNode, name?: string) =>
  node("div", { "data-dialog-control": true }, node("button", {
    type: "button", "data-open-dialog": true, "aria-haspopup": "dialog", "data-command": name, disabled,
  }, label), content);

export function buildAcceptanceBar(input: AcceptanceInput): VNode {
  const labels = ["Submit for acceptance", "Supplement evidence", "Replan", "Close or reconcile", "Accept unverified"];
  const stale = () => input.stale_facts ? checkbox("stale_facts_ack", `Acknowledge ${input.stale_facts} stale facts`, input.readOnly) : undefined;
  return card("acceptance-bar", "Acceptance", input,
    fields([["Verdict", input.verdict ? status(safeState(input.verdict, VERDICT_VALUES)) : undefined],
      ["Gate outcome", input.gate_outcome ? safeState(input.gate_outcome, GATE_OUTCOME_VALUES) : undefined],
      ["submission_seq", input.submission_seq], ["Tested SHA", input.tested_sha], ["Accepted SHA", input.accepted_sha]]),
    version(input.source_version, input.as_of_seq),
    ...ACCEPTANCE_ACTIONS.map((command, index) => {
      const disabled = Boolean(input.readOnly || !input.commands?.[command]);
      const payload = input.commands?.[command] ?? {};
      if (command === "acceptance.accept_unverified") return dialogTrigger(labels[index], disabled,
        dialog("Confirm acceptance without verification", p("This is NOT verified pass"),
          form(stale(), checkbox("confirmed", "I accept this submission without verified evidence", disabled),
            write("Confirm unverified acceptance", command, { ...payload, confirm: true }, disabled))), command);
      if (command === "acceptance.close_or_reconcile") return dialogTrigger(labels[index], disabled,
        dialog("Confirm close or reconciliation", form(stale(),
          node("label", undefined, "Reconciliation detail", node("textarea", { name: "detail", required: true, disabled })),
          write("Confirm close or reconciliation", command, payload, disabled))), command);
      return form(stale(), write(labels[index], command, payload, disabled));
    }));
}

export function buildSpecTestConflictCard(input: ViewOptions & {
  frozen_clauses: readonly string[]; reproduction: readonly EvidenceInput[]; reproduction_refs?: readonly string[]; applicable_version?: Json;
}): VNode {
  return card("spec-test-conflict", "SpecTestConflict", input,
    section("Frozen clauses", list(input.frozen_clauses)),
    section("Read-only test reproduction evidence", ...input.reproduction.map(buildEvidenceChip), ...(input.reproduction_refs ? [list(input.reproduction_refs)] : [])),
    fields([["Applicable version", input.applicable_version]]));
}

export interface InboxItemInput extends ViewOptions {
  id: string; work_uid: string; reason: string; requested_action?: string; deadline_at_ms?: number;
  delivery?: string; read: boolean; ack: boolean; late?: boolean;
}
export function buildInboxItem(input: InboxItemInput): VNode {
  return card("inbox-item", input.reason, input,
    fields([["Work", input.work_uid], ["Waiting on you", input.requested_action], ["Deadline (ms)", input.deadline_at_ms],
      ["Delivery", input.delivery], ["Read", input.read], ["Acknowledged", input.ack]]),
    input.late ? p("Late result archived") : undefined,
    form(write("Read", "inbox.read", { ids: [input.id] }, input.readOnly || input.read),
      write("Ack", "inbox.ack", { ids: [input.id] }, input.readOnly || input.ack)));
}

export interface ReturnInput extends ViewOptions {
  work_uid: string; goal: string; current_state?: string; open_obligations: readonly string[];
  waiting_on_you: readonly string[]; latest_conclusion?: string; source_version?: Json; as_of_seq?: number;
  unread_receipts?: number; stale_facts?: number; expected_focus_epoch?: number;
}
export function buildReturnView(input: ReturnInput): VNode {
  return card("return-view", "Return to Work", input,
    section("Goal & Current State", p(input.goal), p(input.current_state)),
    section("Open Obligations", list(input.open_obligations)),
    section("Waiting on You", list(input.waiting_on_you)),
    section("Latest Conclusion", p(input.latest_conclusion)),
    fields([["Unread receipts", input.unread_receipts], ["Stale facts", input.stale_facts]]),
    version(input.source_version, input.as_of_seq),
    form(write("Enter Work", "focus.use", { work_uid: input.work_uid, expected_focus_epoch: input.expected_focus_epoch ?? null },
      input.readOnly || input.expected_focus_epoch === undefined)));
}

export function buildHandoffView(input: ViewOptions & {
  state: string; severity: string; summary: string; done: readonly { text: string; evidence: readonly EvidenceInput[] }[];
  not_done: readonly string[]; risks: readonly string[]; unknowns?: readonly string[];
  next_step: string; do_nothing?: string; assumptions?: readonly string[]; source_version?: Json; as_of_seq?: number;
}): VNode {
  if (!Array.isArray(input.unknowns) || !input.do_nothing?.trim() ||
      input.done.some(item => !item.evidence?.some(evidence => /^(available|captured)$/i.test(evidence.state)))) {
    return card("handoff-invalid", "Handoff unavailable", input, node("p", { role: "status" },
      "Handoff requires unknowns, a do_nothing outcome, and captured evidence for each completed item."));
  }
  return card("handoff", "Handoff", input,
    section("Status / Severity", p(`${input.state} · ${input.severity}`)),
    section("Summary", p(input.summary)),
    section("Done / Not Done",
      node("ul", undefined, ...input.done.map(item => node("li", undefined, item.text, ...item.evidence.map(buildEvidenceChip)))),
      fields([["Not done", input.not_done]])),
    section("Risks & Unknowns", fields([["Risks", input.risks], ["Unknowns", input.unknowns], ...(input.assumptions ? [["Assumptions", input.assumptions] as const] : [])])),
    section("Next Step", p(input.next_step), fields([["do_nothing", input.do_nothing]])),
    version(input.source_version, input.as_of_seq));
}

export const APPROVAL_BINDING_FIELDS = [
  "approval_id", "work_uid", "run_id", "tool_call_id", "attempt", "owner_epoch", "tool_fingerprint",
  "args_digest", "resource_scope_digest", "policy_hash", "policy_seq", "grant_id", "principal_id",
  "agent_chain", "binding_version", "request_digest",
] as const;
export interface ApprovalBinding {
  approval_id: string;
  work_uid: string;
  run_id: string;
  tool_call_id: string;
  attempt: number;
  owner_epoch: number;
  tool_fingerprint: string;
  args_digest: string;
  resource_scope_digest: string;
  policy_hash: string;
  policy_seq: number;
  grant_id: string | null;
  principal_id: string;
  agent_chain: readonly string[];
  binding_version: number;
  request_digest: string;
}
export const APPROVAL_STATES = [
  "Pending", "ApprovedPendingExecution", "Executing", "Executed", "Failed",
  "OutcomeUnknown", "Denied", "Expired", "Invalidated",
] as const;
export type ApprovalState = typeof APPROVAL_STATES[number];
type Decision = "deny" | "allow_once" | "allow_always";
export interface ApprovalInput {
  binding: ApprovalBinding;
  state: string;
  decision_seq: number;
  deadline_at_ms: number;
  args?: Json;
  risk?: string;
  reversibility?: string;
  affected_resources?: readonly string[];
  tool?: string;
  reason?: string;
  grant_ttl_ms?: number;
  grant_scopes?: Partial<Record<"session" | "local" | "project", {
    resource_scope: readonly string[];
    expires_at_ms: number;
  }>>;
  high_risk?: boolean;
  actions?: readonly Decision[];
  conflict?: { decided_by: string; decided_at_ms: number; decision: string };
}

function approvalConflict(conflict: NonNullable<ApprovalInput["conflict"]>) {
  const time = new Date(conflict.decided_at_ms);
  return node("p", { role: "status" },
    `Decided by ${conflict.decided_by} at ${Number.isFinite(time.getTime()) ? time.toISOString() : "Unknown"} as ${conflict.decision}`);
}

export function buildApprovalTimelineSummary(input: ViewOptions & { approval_id: string; state: string; tool?: string }): VNode {
  return card("approval-summary", "Execution permission", input, p(input.tool),
    p(safeState(input.state, APPROVAL_STATES)), link("Open Approval Center", `/approvals#approval-${encodeURIComponent(input.approval_id)}`));
}

export interface ApprovalCenterInput extends ViewOptions {
  requests: readonly ApprovalInput[];
  now_ms: number;
  batch_ids?: readonly string[];
}

function approvalEligible(request: ApprovalInput, now: number, readOnly?: boolean): boolean {
  return !readOnly && request.state === "Pending" && !request.conflict
    && Number.isSafeInteger(request.decision_seq) && request.decision_seq >= 0
    && Number.isFinite(request.deadline_at_ms) && request.deadline_at_ms > now;
}

function approvalRequest(request: ApprovalInput, input: ApprovalCenterInput): VNode {
  const { binding } = request;
  const remaining = request.deadline_at_ms - input.now_ms;
  const eligible = approvalEligible(request, input.now_ms, input.readOnly);
  const allowed = (decision: Decision) => request.actions ? request.actions.includes(decision) : decision === "deny";
  const action = (label: string, decision: Decision, disabled = false) =>
    write(label, "approval.decide", { approval_id: binding.approval_id, decision_seq: request.decision_seq, decision },
      !eligible || !allowed(decision) || disabled, request.deadline_at_ms);
  const deny = action("Deny", "deny");
  deny.attrs = { ...deny.attrs, "data-focus-default": "true" };
  const allowOnce = action(request.high_risk ? "Confirm allow once" : "Allow once", "allow_once", request.args === undefined);
  const previewsGrant = Number.isFinite(request.grant_ttl_ms) && request.grant_ttl_ms! > 0;
  const grantDisabled = !eligible || !allowed("allow_always") || !previewsGrant || request.args === undefined;
  const scopes = node("fieldset", { disabled: grantDisabled },
    node("legend", undefined, "Standing grant scope"),
    ...["session", "local", "project"].map(scope =>
      node("label", undefined, node("input", { type: "radio", name: "scope", value: scope, required: true,
        disabled: request.grant_scopes ? !Object.hasOwn(request.grant_scopes, scope) : undefined }), scope)));
  const bindingFields = node("dl", { "data-testid": "approval-binding" },
    ...APPROVAL_BINDING_FIELDS.flatMap(key => [
      node("dt", { "data-binding-field": key }, key),
      node("dd", undefined, binding[key] === null ? "None" : display(binding[key])),
    ]));
  const content = dialog("Review execution permission",
    fields([["Risk", request.risk], ["Reversibility", request.reversibility], ["Affected resources", request.affected_resources]]),
    bindingFields,
    node("h4", undefined, "Full arguments"),
    request.args === undefined ? p("Full arguments unavailable") :
      node("pre", { class: "approval-args", tabIndex: 0, "aria-label": "Full arguments" }, typeof request.args === "string" ? request.args : display(request.args)),
    form(deny),
    request.high_risk ? form(checkbox("risk_confirmed", "I reviewed the execution risks", Boolean(allowOnce.attrs?.disabled)), allowOnce) : form(allowOnce),
    form(scopes, p(previewsGrant ? `Standing grant TTL: ${request.grant_ttl_ms} ms` : "Standing grant TTL unavailable"),
      request.high_risk ? checkbox("risk_confirmed", "I reviewed the execution risks", grantDisabled) : undefined,
      action("Allow always", "allow_always", grantDisabled)));
  content.attrs = { ...content.attrs, "data-review-version": binding.request_digest };
  return node("article", { id: `approval-${encodeURIComponent(binding.approval_id)}`, class: "object-card" },
    node("h2", undefined, request.tool ?? binding.approval_id), p(safeState(request.state, APPROVAL_STATES)),
    p(request.reason ?? "Reason unavailable"),
    eligible && allowed("deny") ? node("label", undefined, {
      ...node("input", { type: "checkbox", checked: input.batch_ids?.includes(binding.approval_id) ?? false }),
      action: { kind: "select-approval", id: binding.approval_id },
    }, "Select for batch denial") : undefined,
    fields([["decision_seq", request.decision_seq], ["deadline_at_ms", request.deadline_at_ms]]),
    p(Number.isFinite(remaining) && remaining > 0 ? `${Math.ceil(remaining / 1000)} s remaining` : "Deadline elapsed or unavailable — read-only"),
    request.conflict ? approvalConflict(request.conflict) : undefined,
    node("div", { "data-approval-review": binding.approval_id }, dialogTrigger("Review request", false, content)));
}

export function buildApprovalCenter(input: ApprovalCenterInput): VNode {
  const ids = [...new Set(input.batch_ids ?? [])];
  const selected = ids.map(id => input.requests.find(request => request.binding.approval_id === id));
  const validBatch = selected.every(request => request && approvalEligible(request, input.now_ms, input.readOnly)
    && (!request.actions || request.actions.includes("deny")));
  const batch = ids.length ? dialogTrigger("Deny selected requests", !validBatch, dialog("Confirm batch denial",
    list(ids), form(node("label", undefined, "Reason", node("textarea", { name: "reason", required: true, disabled: !validBatch })),
      write("Confirm batch denial", "approval.decide_batch", {
        items: selected.flatMap(request => request ? [{ approval_id: request.binding.approval_id, decision_seq: request.decision_seq }] : []),
        decision: "deny",
      }, !validBatch, validBatch ? Math.min(...selected.map(request => request!.deadline_at_ms)) : undefined)))) : undefined;
  return node("section", { "data-testid": "approval-center" },
    node("p", { class: "banner" }, "Execution permission only — not acceptance"),
    ...input.requests.map(request => approvalRequest(request, input)), batch);
}

export function buildMemoryCandidateCard(input: ViewOptions & {
  id: string; candidate: string; source: string; scope: string; effect: string; source_version?: Json; as_of_seq?: number;
}): VNode {
  return card("memory-candidate", "Memory candidate", input, p(input.candidate),
    fields([["Source", input.source], ["Scope", input.scope], ["Post-approval effect", input.effect]]),
    version(input.source_version, input.as_of_seq),
    form(write("Promote", "memory.candidate.promote", { id: input.id }, input.readOnly)),
    form(node("label", undefined, "Discard reason", node("textarea", { name: "reason", required: true, disabled: input.readOnly })),
      write("Discard", "memory.candidate.discard", { id: input.id }, input.readOnly)));
}

const budgetCommands = {
  TopUpTemporary: "budget.topup_temporary", TopUpPermanent: "budget.topup_permanent",
  AcceptPartial: "budget.accept_partial", Wait: "budget.wait",
} as const;

export function buildBudgetPanel(input: ViewOptions & {
  work_uid: string; effective_remaining: number; reserve: number; in_flight: number; settled: number;
  degradation: 0 | 1 | 2 | 3 | 4 | 5 | 6; blocked_reason?: string; source_version?: Json; as_of_seq?: number;
  commands?: Partial<Record<"TopUpTemporary" | "TopUpPermanent" | "AcceptPartial" | "Wait", Readonly<Record<string, Json>>>>;
}): VNode {
  const actions = (Object.keys(budgetCommands) as (keyof typeof budgetCommands)[]).map(action => {
    const command = budgetCommands[action];
    const disabled = Boolean(input.readOnly || !input.commands?.[action]);
    const payload = { ...input.commands?.[action], work_uid: input.work_uid };
    if (action === "Wait") return form(write(action, command, payload, disabled));
    const message = action === "AcceptPartial" ? "A partial result remains Unverified." : "Confirm the budget increase before continuing.";
    return dialogTrigger(action, disabled, dialog(`Confirm ${action}`, p(message),
      form(write(`Confirm ${action}`, command, payload, disabled))), command);
  });
  return card("budget", "Budget", input, p("Amounts in micro-USD"),
    fields([["effective_remaining", input.effective_remaining], ["Reserve", input.reserve],
      ["In-flight", input.in_flight], ["Settled", input.settled], ["Degradation level (0–6)", input.degradation],
      ["Warning threshold", 0.5], ["Escalation threshold", 0.8]]),
    input.blocked_reason ? p(`BudgetBlocked: ${input.blocked_reason}`) : undefined,
    version(input.source_version, input.as_of_seq),
    ...actions, node("button", { type: "button", disabled: true }, "Release reservation — Not wired"));
}

export const COMPILE_STATES = COMPILE_ITEM_STATE_VALUES;
export function buildCompileReportRow(input: ViewOptions & {
  state: string; included: number; excluded: number; cache_hit?: boolean; cached_input_tokens?: number; reason?: string;
}): VNode {
  return card("compile-report", "Context compilation", input,
    fields([["State", safeState(input.state, COMPILE_STATES)], ["Included", input.included], ["Excluded", input.excluded],
      ["Cache hit", input.cache_hit], ["Cached input tokens", input.cached_input_tokens]]),
    input.reason ? p(input.reason) : undefined, input.state === "Failed" ? p("No model request sent") : undefined);
}

export function buildSubPmTree(input: ViewOptions & {
  capabilities: { subPmTree?: boolean };
  children: readonly { id: string; kind: "work" | "run"; depth: number; role?: string;
    team_decision?: string; dispatch_reason?: string; budget?: Json; receipts?: readonly string[] }[];
}): VNode | undefined {
  if (!input.capabilities.subPmTree) return;
  return card("sub-pm-tree", "Sub-PM tree", input, ...input.children.filter(child => child.depth === 1).map(child =>
    disclosure(`${child.kind === "work" ? "Child Work" : "Child Run"} · ${child.id}`,
      fields([["Role", child.role], ["TeamDecision", child.team_decision], ["Dispatch reason", child.dispatch_reason], ["Budget", child.budget]]),
      section("Receipts", list(child.receipts ?? [])))));
}

export function buildNotificationItem(input: ViewOptions & {
  title: string; delivery_level: string; seen: boolean; dismissed: boolean; acted: boolean; dedup_key?: string; work_uid?: string;
}): VNode {
  return card("notification", input.title, input, fields([
    ["DeliveryLevel", safeState(input.delivery_level, ["Passive", "Inbox", "Active", "Immediate"])],
    ["Seen", input.seen], ["Dismissed", input.dismissed], ["Acted", input.acted], ["Deduplication key", input.dedup_key],
  ]), link("Open", input.work_uid ? `/work/${encodeURIComponent(input.work_uid)}` : "/inbox"));
}

const moduleDoc = "docs/plans/design/work-design/modules/";
const planDoc = "docs/plans/plan/v2/WP23-desktop-v1.v2.md";
export const UNWIRED_OBJECT_REGISTRY = [
  { id: "cross-tenant-identity", label: "Cross-tenant identity", stage: "D7", doc: moduleDoc + "24-identity-continuity.md" },
  { id: "portfolio-lock-merge", label: "Portfolio cross-work lock and merge", stage: "D7", doc: moduleDoc + "28-work-portfolio.md" },
  { id: "external-oauth", label: "External OAuth connectors", stage: "D7", doc: moduleDoc + "29-connector-lifecycle.md" },
  { id: "attention.timeout", label: "Snooze and mute", stage: "Post-v1", doc: planDoc },
  { id: "approval.revoke_grant", label: "Revoke standing grant", stage: "Post-v1", doc: planDoc },
  { id: "portfolio.list", label: "Portfolio list", stage: "Post-v1", doc: planDoc },
  { id: "context.expand", label: "Expand context", stage: "Post-v1", doc: planDoc },
  { id: "context.recompile", label: "Recompile context", stage: "Post-v1", doc: planDoc },
  { id: "fact.correct", label: "Correct or mark facts", stage: "Post-v1", doc: planDoc },
  { id: "contract.clarify", label: "Answer a contract clarification", stage: "Post-v1", doc: planDoc },
  { id: "contract.approve", label: "Approve a contract", stage: "Post-v1", doc: planDoc },
  { id: "handoff-transfer", label: "Transfer a handoff", stage: "Post-v1", doc: planDoc },
  { id: "contract-change", label: "Initiate a contract change", stage: "WP24", doc: planDoc },
  { id: "recovery-write", label: "Write an execution reconciliation or apply a recovery action", stage: "Post-v1", doc: planDoc },
  { id: "evidence-export-gc", label: "Export or garbage-collect evidence", stage: "Post-v1", doc: planDoc },
  { id: "reservation-release", label: "Release a budget reservation", stage: "Post-v1", doc: planDoc },
  { id: "fact-grant-review", label: "Manage fact grants or review fact candidates", stage: "Post-v1", doc: planDoc },
  { id: "memory-annotation-grant", label: "Annotate, reread or grant access to memory", stage: "Post-v1", doc: planDoc },
  { id: "approval-edit-args", label: "Edit approval arguments", stage: "Post-v1", doc: planDoc },
  { id: "egress-approval", label: "Approve egress or declassify data", stage: "Post-v1", doc: planDoc },
  { id: "workspace-lease", label: "Bind, lease, merge or reprobe workspaces", stage: "Post-v1", doc: planDoc },
  { id: "checkpoint", label: "List, diff or restore checkpoints", stage: "WP23 S14 · host registration", doc: planDoc },
  { id: "filesystem", label: "List, read or write workspace files", stage: "WP23 S14 · host registration", doc: planDoc },
  { id: "terminal", label: "Create or control a terminal", stage: "WP23 S14 · host registration", doc: planDoc },
  { id: "mcp", label: "Manage or reload MCP servers", stage: "WP23 S14 · host registration", doc: planDoc },
  { id: "memory_candidates.list", label: "List memory candidates", stage: "WP23 S14 · host registration", doc: planDoc },
] as const;

export function buildUnwiredRegistry(): VNode {
  return node("ul", { "data-testid": "unwired-registry" }, ...UNWIRED_OBJECT_REGISTRY.map(item =>
    node("li", { "data-unwired": item.id }, `${item.label} · Not wired · ${item.stage} · `,
      link("Documentation", `https://github.com/shirosoralumie648/kiana/blob/integration-hardening/${item.doc}`))));
}
