import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import {
  ACCEPTANCE_ACTIONS, APPROVAL_BINDING_FIELDS, APPROVAL_STATES, COMPILE_STATES, UNWIRED_OBJECT_REGISTRY,
  buildAcceptanceBar, buildApprovalCenter, buildApprovalTimelineSummary, buildBudgetPanel,
  buildCompileReportRow, buildEvidenceChip, buildFactRow, buildFourLayerStrip, buildHandoffView, buildInboxItem,
  buildMemoryCandidateCard, buildNotificationItem, buildPmDecisionCard, buildReceiptCard,
  buildReturnView, buildSpecTestConflictCard, buildSubPmTree, buildUnwiredRegistry,
} from "../src/viewmodels/objects.ts";
import type { ApprovalBinding, ApprovalInput } from "../src/viewmodels/objects.ts";
import {
  EMPTY_STATES, buildApprovalsRoute, buildEmptyState, buildFailureCard, buildInboxRoute,
  buildSettingsRoute, buildUiError, buildWorkbenchRoute, buildWorkListRoute, resolveRoute,
} from "../src/viewmodels/routes.ts";
import { classifyViewport, KEYBOARD_LAYERS, LiveAnnouncer, routeKey } from "../src/viewmodels/a11y_keys.ts";
import { LENS_TABS, node, renderHtml } from "../src/viewmodels/types.ts";
import type { VNode } from "../src/viewmodels/types.ts";

const ready = { state: "ready" } as const;
const evidence = { state: "Available", sha256: "abcdef123456".padEnd(64, "0") };
const inbox = { id: "i", work_uid: "w", reason: "Receipt arrived", read: false, ack: false };
const binding: ApprovalBinding = {
  approval_id: "a1", work_uid: "w", run_id: "r", tool_call_id: "t", attempt: 1, owner_epoch: 4,
  tool_fingerprint: "tool", args_digest: "args", resource_scope_digest: "resource", policy_hash: "policy",
  policy_seq: 8, grant_id: null, principal_id: "p", agent_chain: ["agent"], binding_version: 3, request_digest: "request",
};
const approval: ApprovalInput = {
  binding, state: "Pending", decision_seq: 5, deadline_at_ms: 5000,
  args: { input: "<value>\nNext line" }, actions: ["deny", "allow_once", "allow_always"], grant_ttl_ms: 60000,
};
const find = (tree: VNode, predicate: (item: VNode) => boolean): VNode[] =>
  [...(predicate(tree) ? [tree] : []), ...(tree.children ?? []).flatMap(item => find(item, predicate))];
const segments = (tree: VNode) => find(tree, item => !!item.attrs?.["data-segment"]).map(item => item.attrs?.["data-segment"]);
const commands = (tree: VNode) => find(tree, item => item.action?.kind === "command").map(item => item.action);

test("root resolves only to a stored focus or the explicit picker", () => {
  assert.deepEqual(resolveRoute("/"), { id: "/work", href: "/work", picker: true });
  assert.deepEqual(resolveRoute("/", "w/1"), { id: "/work/:work_uid", href: "/work/w%2F1", work_uid: "w/1", redirect: true });
  assert.equal(resolveRoute("/work/w%2F1?lens=debug").work_uid, "w/1");
  assert.equal(resolveRoute("/work/%zz").picker, true);
  assert.equal(resolveRoute("/work/%2e%2e").picker, true);
  for (const route of ["/work", "/inbox", "/approvals", "/settings"]) assert.equal(resolveRoute(route).id, route);
  const picker = renderHtml(buildWorkListRoute({ connection: ready, works: [{ work_uid: "first", title: "First candidate" }], picker: true }));
  assert.match(picker, /Choose or create Work/);
  assert.doesNotMatch(picker, /aria-current|focus.use/);
});

test("each route renders a main landmark and Work mode exposes eight fixed Lens entries", () => {
  const workbench = { connection: ready, work_uid: "w", mode: "work" } as const;
  const routes = [
    buildWorkListRoute({ connection: ready, works: [] }), buildWorkbenchRoute(workbench),
    buildInboxRoute({ connection: ready, items: [] }),
    buildApprovalsRoute({ connection: ready, requests: [], now_ms: 0 }), buildSettingsRoute({ connection: ready }),
  ];
  for (const route of routes) assert.match(renderHtml(route), /^<main id="main-content"/);
  const html = renderHtml(routes[1]);
  for (const tab of LENS_TABS) assert.ok(html.includes(`?lens=${tab}`));
  assert.doesNotMatch(renderHtml(buildWorkbenchRoute({ ...workbench, mode: "simple" })), /Lens views/);
  assert.match(renderHtml(buildWorkbenchRoute({ ...workbench, viewport: "too_small" })), /Use Simple layout/);
});

test("five empty states, three failure namespaces and eight safe error fields", () => {
  assert.equal(Object.keys(EMPTY_STATES).length, 5);
  for (const key of Object.keys(EMPTY_STATES) as (keyof typeof EMPTY_STATES)[]) {
    const state = buildEmptyState(key);
    assert.equal(find(state, item => item.tag === "a").length, 1);
    assert.equal(state.attrs?.["data-testid"], `empty-${key}`);
    assert.doesNotMatch(renderHtml(state), /all completed/i);
  }
  for (const key of ["OutcomeUnknown", "NeedsManualReconciliation", "Failed"] as const) {
    assert.equal(buildFailureCard(key).attrs?.["data-testid"], `failure-${key}`);
  }
  const error = { state: "error", reason: "E_BUSY", message_key: "error.busy", message_args: [],
    doc_url: "javascript:bad()", trace_id: "trace-1", stack: "never display stack" };
  const tree = buildUiError(error);
  assert.equal(find(tree, item => !!item.attrs?.["data-error-field"]).length, 8);
  assert.deepEqual(find(tree, item => item.action?.kind === "copy")[0].action, { kind: "copy", value: "trace-1" });
  assert.doesNotMatch(renderHtml(tree), /href="javascript:|never display stack/);
});

test("four-layer strip keeps every layer, distinguishes unverified, and ignores an older verdict", () => {
  const tree = buildFourLayerStrip({
    run_terminal: "Success", receipt_status: "Failed", verdict: "Unverified", gate_outcome: "StaySubmitted",
    lifecycle: "Running", settlement: "UserAcceptedUnverified",
  });
  assert.deepEqual(segments(tree), ["L1 Run", "L2 Receipt", "L3 Verdict + Gate", "L4 Work"]);
  const html = renderHtml(tree);
  assert.match(html, /\[OK\] Success.*\[FAIL\] Failed.*\[UNVERIFIED\] Unverified/);
  assert.doesNotMatch(html, /Passed|>Done</);
  assert.equal((renderHtml(buildFourLayerStrip({})).match(/Not produced/g) ?? []).length, 4);
  assert.match(renderHtml(buildFourLayerStrip({ verdict: "Passed", submission_seq: 9, verdict_submission_seq: 8 })), /different submission/);
  assert.doesNotMatch(renderHtml(buildFourLayerStrip({ verdict: "Passed", submission_seq: 9, verdict_submission_seq: 8 })), /Passed/);
});

test("PM decision has one density-aware card with routing, repair, constraints and history", () => {
  for (const routing of ["SingleAgent", "PmWorkers"] as const) {
    const html = renderHtml(buildPmDecisionCard({
      mode: "simple", type: "Route", status: "Recorded", candidates: ["worker"], chosen: "worker", rationale: "One task",
      contract_revision: 3, ladder_tier: 2, budget_impact: 12, routing, localRepair: { scope: ["worker"] },
      goalContract: { must_not: ["publish"] }, intentEdit: [{ version: 3, summary: "Clarified" }],
    }));
    for (const label of [routing, "LocalRepair scope", "GoalContract.must_not", "IntentEdit version history", "Budget impact", "Contract revision"]) {
      assert.ok(html.includes(label));
    }
    assert.match(html, /<details>/);
  }
});

test("receipt, evidence and facts preserve states and versions", () => {
  const receipt = buildReceiptCard({ status: "Partial", evidence: [evidence], unknowns: ["unknown"], risks: [], source_version: 3 });
  assert.deepEqual(segments(receipt), ["Conclusion", "Evidence & Locators", "Applicable Version", "Unknowns & Risks"]);
  assert.match(renderHtml(receipt), /Partial.*source_version/s);
  for (const state of ["Available", "Moved", "Stale", "Missing"] as const) {
    const tree = buildEvidenceChip({ ...evidence, state });
    assert.match(renderHtml(tree), new RegExp(`${state} · SHA-256 abcdef123456<`));
    assert.doesNotMatch(renderHtml(tree), new RegExp(evidence.sha256));
  }
  assert.doesNotMatch(renderHtml(buildEvidenceChip({ state: "/private/path", sha256: "/private/path", locator_id: "/private/path" })), /\/private/);
  for (const state of ["Current", "Historical", "Unknown"]) {
    const html = renderHtml(buildFactRow({ state, claim: "Claim", applicable_version: 7, needs_review: true, impact_id: "impact-3" }));
    assert.ok(html.includes(state));
    assert.match(html, /href="#impact-3"/);
    assert.doesNotMatch(html, /Failed/);
  }
});

test("acceptance has five closed actions and an explicit two-step unverified confirmation", () => {
  const tree = buildAcceptanceBar({ verdict: "Unverified", gate_outcome: "StaySubmitted", stale_facts: 2,
    commands: { "acceptance.accept_unverified": { acceptance_key: "opaque" } } });
  assert.deepEqual(commands(tree).map(action => action?.kind === "command" && action.name), ACCEPTANCE_ACTIONS);
  assert.equal(find(tree, item => item.attrs?.role === "alertdialog" && item.attrs?.["aria-modal"] === "true").length, 2);
  assert.equal(find(tree, item => !!item.attrs?.["data-open-dialog"] && item.attrs?.["data-command"] === "acceptance.accept_unverified").length, 1);
  const html = renderHtml(tree);
  assert.match(html, /This is NOT verified pass/);
  assert.match(html, /name="stale_facts_ack" required/);
  assert.match(html, /name="confirmed" required/);
  assert.doesNotMatch(html, /data-command="acceptance\.(accept|reject)"/);
  const conflict = renderHtml(buildSpecTestConflictCard({ frozen_clauses: ["Frozen 2"], reproduction: [evidence] }));
  assert.match(conflict, /SpecTestConflict.*Frozen 2.*Read-only test reproduction evidence/);
  assert.doesNotMatch(conflict, /Accepted|Passed|<button/);
});

test("inbox read and ack stay independent, and completed and empty use different copy", () => {
  assert.deepEqual(commands(buildInboxItem(inbox)).map(action => action?.kind === "command" && action.name), ["inbox.read", "inbox.ack"]);
  const read = buildInboxItem({ ...inbox, read: true });
  assert.equal(find(read, item => item.tag === "button" && item.attrs?.disabled === true).length, 1);
  assert.match(renderHtml(buildInboxRoute({ connection: ready, items: [] })), /No pending items/);
  assert.match(renderHtml(buildInboxRoute({ connection: ready, items: [], completed: 3 })), /0 unread, 3 completed/);
});

test("return preview has four read-only segments and only an explicit Enter Work command", () => {
  const tree = buildReturnView({ work_uid: "w", goal: "Goal", open_obligations: ["Review"], waiting_on_you: [],
    latest_conclusion: "Partial", expected_focus_epoch: 9 });
  assert.deepEqual(segments(tree), ["Goal & Current State", "Open Obligations", "Waiting on You", "Latest Conclusion"]);
  assert.match(renderHtml(tree), /Enter Work/);
  assert.deepEqual(commands(tree).map(action => action?.kind === "command" && action.name), ["focus.use"]);
});

test("handoff must have all five sections and fails closed on missing unknowns, fallback or evidence", () => {
  const handoff = { state: "Ready", severity: "P1", summary: "Summary", done: [{ text: "Run", evidence: [evidence] }],
    not_done: ["Verify"], risks: [], unknowns: [], next_step: "Review", do_nothing: "Wait", source_version: 7 };
  assert.deepEqual(segments(buildHandoffView(handoff)), ["Status / Severity", "Summary", "Done / Not Done", "Risks & Unknowns", "Next Step"]);
  for (const change of [{ unknowns: undefined }, { do_nothing: "" }, { done: [{ text: "Run", evidence: [] }] }]) {
    assert.equal(buildHandoffView({ ...handoff, ...change }).attrs?.["data-testid"], "handoff-invalid");
  }
});

test("approvals show 16 immutable fields, nine distinct states, complete args, TTL and safe default", () => {
  const tree = buildApprovalCenter({ requests: [approval], now_ms: 1000 });
  const html = renderHtml(tree);
  assert.equal(APPROVAL_BINDING_FIELDS.length, 16);
  assert.deepEqual(find(tree, item => !!item.attrs?.["data-binding-field"]).map(item => item.attrs?.["data-binding-field"]), APPROVAL_BINDING_FIELDS);
  assert.equal(new Set(APPROVAL_STATES).size, 9);
  for (const state of APPROVAL_STATES) assert.match(renderHtml(buildApprovalCenter({
    requests: [{ ...approval, state }], now_ms: 0,
  })), new RegExp(`>${state}<`));
  assert.match(html, /Execution permission only — not acceptance/);
  assert.match(html, /role="alertdialog" aria-modal="true"/);
  assert.match(html, /data-focus-default="true">Deny</);
  assert.match(html, /&lt;value&gt;\\nNext line/);
  assert.match(html, /Standing grant TTL: 60000 ms/);
  assert.match(html, /4 s remaining/);
  const scope = find(tree, item => item.attrs?.name === "scope");
  assert.deepEqual(scope.map(item => item.attrs?.value), ["session", "local", "project"]);
  assert.ok(scope.every(item => !item.attrs?.checked && item.attrs?.required));
  const expired = buildApprovalCenter({ requests: [approval], now_ms: 5000 });
  assert.ok(find(expired, item => item.action?.kind === "command").every(item => item.attrs?.disabled));
  const summary = renderHtml(buildApprovalTimelineSummary({ approval_id: "a1", state: "Pending" }));
  assert.match(summary, /href="\/approvals#approval-a1"/);
  assert.doesNotMatch(summary, /<button/);
});

test("batch action is deny-only, lists every id and preserves each CAS token", () => {
  const second = { ...approval, binding: { ...binding, approval_id: "a2" }, decision_seq: 8 };
  const tree = buildApprovalCenter({ requests: [approval, second], now_ms: 0, batch_ids: ["a1", "a2"] });
  const batch = find(tree, item => item.attrs?.["aria-label"] === "Confirm batch denial")[0];
  assert.match(renderHtml(batch), /<li>a1<\/li><li>a2<\/li>/);
  assert.deepEqual(commands(batch), [{ kind: "command", name: "approval.decide_batch", expiresAt: 5000,
    payload: { decision: "deny", items: [{ approval_id: "a1", decision_seq: 5 }, { approval_id: "a2", decision_seq: 8 }] } }]);
  const conflict = renderHtml(buildApprovalCenter({ requests: [{ ...approval, conflict: {
    decided_by: "other client", decided_at_ms: 0, decision: "deny",
  } }], now_ms: 0 }));
  assert.match(conflict, /Decided by other client at 1970-01-01T00:00:00.000Z as deny/);
});

test("memory, budget and compile telemetry preserve their distinct controls and states", () => {
  const memory = renderHtml(buildMemoryCandidateCard({ id: "m", candidate: "Candidate", source: "Source", scope: "Project", effect: "Add" }));
  assert.match(memory, /memory.candidate.promote/);
  assert.match(memory, /name="reason" required/);
  assert.match(memory, /memory.candidate.discard/);
  const budget = renderHtml(buildBudgetPanel({ work_uid: "w", effective_remaining: 20, reserve: 2, in_flight: 5, settled: 1, degradation: 6 }));
  assert.match(budget, /effective_remaining.*0.5.*0.8/);
  assert.match(budget, /disabled>Release reservation — Not wired/);
  for (const state of COMPILE_STATES) {
    const html = renderHtml(buildCompileReportRow({ state, included: 5, excluded: 2, cache_hit: true }));
    assert.match(html, new RegExp(`>${state}<`));
    assert.equal(html.includes("No model request sent"), state === "Failed");
  }
});

test("Sub-PM only opens depth-one detail and notifications are open-only", () => {
  const children = [{ id: "w1", kind: "work", depth: 1 }, { id: "r1", kind: "run", depth: 1 },
    { id: "nested", kind: "work", depth: 2 }] as const;
  assert.equal(buildSubPmTree({ capabilities: {}, children }), undefined);
  const tree = buildSubPmTree({ capabilities: { subPmTree: true }, children })!;
  assert.match(renderHtml(tree), /Child Work.*Child Run/);
  assert.doesNotMatch(renderHtml(tree), /nested|focus.use/);
  const notice = buildNotificationItem({ title: "Notice", delivery_level: "Immediate", seen: false, dismissed: true, acted: false });
  assert.match(renderHtml(notice), /Seen<\/dt><dd>false.*Dismissed<\/dt><dd>true.*Acted<\/dt><dd>false/);
  assert.deepEqual(commands(notice), []);
  assert.equal(find(notice, item => item.tag === "a").length, 1);
});

test("disconnect and resync retain sequence and disable every route write", () => {
  for (const state of ["disconnected", "resyncing"] as const) {
    const connection = { state, as_of_seq: 42 };
    const routes = [
      buildWorkListRoute({ connection, works: [], create: {} }),
      buildWorkbenchRoute({ connection, work_uid: "w", expected_focus_epoch: 5, prompt_available: true,
        timeline: [{ kind: "acceptance", input: { commands: { "acceptance.submit": {} } } }] }),
      buildInboxRoute({ connection, items: [inbox] }),
      buildApprovalsRoute({ connection, requests: [approval], batch_ids: ["a1"], now_ms: 0 }),
      buildSettingsRoute({ connection }),
    ];
    for (const tree of routes) {
      assert.match(renderHtml(tree), /read-only.*as_of_seq=42/);
      assert.ok(find(tree, item => !!item.attrs?.["data-command"]).every(item => item.attrs?.disabled));
    }
  }
});

test("keyboard precedence, composition, modal trap and Escape safety", () => {
  assert.deepEqual(KEYBOARD_LAYERS, ["global", "work", "approval", "editor", "terminal"]);
  for (const [index, layer] of KEYBOARD_LAYERS.entries()) {
    const shortcut: Parameters<typeof routeKey>[1] = Object.fromEntries(KEYBOARD_LAYERS.slice(index).map(key => [key, { "Ctrl+k": { action: key } }]));
    assert.equal(routeKey({ key: "K", ctrlKey: true }, shortcut), layer);
    assert.equal(routeKey({ key: "K", ctrlKey: true, isComposing: true }, shortcut), undefined);
    assert.equal(routeKey({ key: "K", ctrlKey: true }, shortcut, { dismissible: true }), undefined);
  }
  const decisions = { approval: { Escape: { action: "deny", destructive: true } } };
  assert.equal(routeKey({ key: "Escape" }, decisions), undefined);
  assert.equal(routeKey({ key: "Escape" }, decisions, { dismissible: true }), "dismiss-modal");
  assert.equal(routeKey({ key: "Escape" }, decisions, { dismissible: false }), undefined);
  assert.equal(routeKey({ key: "Tab" }, {}, { dismissible: true }), "trap-forward");
  assert.equal(routeKey({ key: "Tab", shiftKey: true }, {}, { dismissible: true }), "trap-backward");
});

test("live announcements coalesce for 500ms and always identify object and action", () => {
  const announcer = new LiveAnnouncer();
  announcer.enqueue("approval", "Approval a1", "Pending", 100);
  announcer.enqueue("blocking", "Workbench", "Disconnected", 101);
  announcer.enqueue("receipt", "Receipt r1", "Arrived", 200);
  announcer.enqueue("receipt", "Receipt r1", "Arrived", 240);
  announcer.enqueue("inbox", "Inbox i1", "Added", 300);
  assert.equal(announcer.flush(599), undefined);
  const html = renderHtml(announcer.flush(600)!);
  assert.match(html, /aria-live="assertive".*Approval a1: Pending\. Workbench: Disconnected/);
  assert.match(html, /aria-live="polite".*Receipt r1: Arrived\. Inbox i1: Added/);
  assert.equal((html.match(/Receipt r1/g) ?? []).length, 1);
  assert.equal(announcer.flush(1200), undefined);
});

test("responsive bounds and safe serialized semantics", () => {
  assert.deepEqual([classifyViewport(1440, 600), classifyViewport(1439, 600), classifyViewport(1024, 768),
    classifyViewport(1023, 600), classifyViewport(960, 600), classifyViewport(959, 600), classifyViewport(1440, 599)],
  ["three_col", "two_col", "two_col", "single_col", "single_col", "too_small", "too_small"]);
  assert.equal(renderHtml(node("button", { "aria-pressed": false, disabled: false, title: '"<' }, "<&")),
    '<button aria-pressed="false" title="&quot;&lt;">&lt;&amp;</button>');
});

test("D7 and every out operation are registered with an unwired badge and docs", () => {
  const tree = buildUnwiredRegistry();
  const d7 = UNWIRED_OBJECT_REGISTRY.filter(item => item.stage === "D7");
  assert.deepEqual(d7.map(item => item.doc.split("/").at(-1)?.slice(0, 2)), ["24", "28", "29"]);
  const map = JSON.parse(readFileSync(new URL("../../../protocol/fixtures/operation_map.json", import.meta.url), "utf8")) as
    { wire_command: string; v1_status: string; operation_id: string }[];
  for (const item of map.filter(item => item.v1_status === "out" && item.wire_command !== "work.command")) {
    assert.ok(UNWIRED_OBJECT_REGISTRY.some(entry => entry.id === item.wire_command));
  }
  const outWorkCommands = {
    "context_expand": "context.expand",
    "重新编译上下文": "context.recompile",
    "事实纠正": "fact.correct",
    "事实标记": "fact.correct",
  } as const;
  const outWorkOperations = map.filter(item => item.v1_status === "out" && item.wire_command === "work.command");
  assert.equal(outWorkOperations.length, Object.keys(outWorkCommands).length);
  for (const item of outWorkOperations) {
    const command = outWorkCommands[item.operation_id as keyof typeof outWorkCommands];
    assert.ok(UNWIRED_OBJECT_REGISTRY.some(entry => entry.id === command));
  }
  for (const item of find(tree, child => child.tag === "li")) {
    assert.match(renderHtml(item), /Not wired.*<a href="https:\/\//);
  }
});
