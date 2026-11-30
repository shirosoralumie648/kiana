import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import test from "node:test";
import { DesktopApiClient, V1_WORK_COMMANDS } from "../src/api/client.ts";
import type { DesktopCommand } from "../src/api/client.ts";
import * as schema from "../src/api/schema.ts";
import { createWorkbenchStore, MAX_DELTA_BYTES, MAX_DELTA_EVENTS } from "../src/state/store.ts";
import type { ApprovalProjection, DesktopSnapshot } from "../src/state/store.ts";
import { createTranslator, resolveLocale } from "../src/i18n/index.ts";
import en from "../src/i18n/en.json" with { type: "json" };
import zh from "../src/i18n/zh-CN.json" with { type: "json" };

const protocol = new URL("../../../protocol/", import.meta.url);
const read = (name: string) => readFileSync(new URL(name, protocol), "utf8");
const initial: DesktopSnapshot = JSON.parse(read("fixtures/replay/normal.jsonl").split("\n")[0]).payload;

test("generated schema matches the manifest and operation map", () => {
  const manifest = JSON.parse(read("manifest.json"));
  const operations: typeof schema.OPERATION_MAP = JSON.parse(read("fixtures/operation_map.json"));
  assert.equal(schema.SCHEMA_VERSION, manifest.schema_version);
  assert.equal(schema.PROTOCOL_MANIFEST_VERSION, manifest.protocol_manifest_version ?? manifest.schema_version);
  assert.deepEqual(schema.OPERATION_MAP, operations);
  assert.deepEqual(manifest.operations.map(({ scope: _scope, command: _command, ...row }: Record<string, unknown>) => row), operations);
  for (const [name, definition] of Object.entries(manifest.types) as [string, { enum?: string[] }][]) {
    if (!definition.enum) continue;
    const key = name.replace(/([a-z0-9])([A-Z])/g, "$1_$2").toUpperCase() + "_VALUES";
    assert.deepEqual(schema[key as keyof typeof schema], definition.enum, name);
  }
  assert.deepEqual(schema.ERROR_CODE_VALUES, manifest.error_codes);
  const enabled = operations.filter((row) => row.v1_status === "in");
  const disabled = operations.filter((row) => row.v1_status === "out");
  assert.deepEqual(schema.IN_WIRE_COMMANDS, [...new Set(enabled.map((row) => row.wire_command))]);
  assert.deepEqual(schema.OUT_WIRE_COMMANDS, [...new Set(disabled.map((row) => row.wire_command))]);
  assert.deepEqual(schema.IN_TAURI_INVOKES, [...new Set(enabled.map((row) => row.tauri_invoke).filter(Boolean))]);
  assert.deepEqual(V1_WORK_COMMANDS, [...new Set(manifest.operations
    .filter((row: { v1_status: string; wire_command: string }) =>
      row.v1_status === "in" && row.wire_command === "work.command")
    .map((row: { command: string }) => row.command))]);
});

for (const filename of readdirSync(new URL("fixtures/replay/", protocol)).filter((name) => name.endsWith(".jsonl")).sort()) {
  test(`foreground replay: ${filename}`, () => {
    const store = createWorkbenchStore();
    store.dispatch({ type: "expectedContract", workUid: "w_01", hash: "contract_01" });
    const input = read(`fixtures/replay/${filename}`).trimEnd();
    for (const line of input.split("\n")) store.applyFrameLine(line);
    const state = store.getState();
    const expected = JSON.parse(read(`fixtures/expected/${filename.replace(/\.jsonl$/, ".json")}`));

    // Desktop requires exact cursor continuity even for an entirely old batch.
    const staleBatch = filename === "duplicate.jsonl" || filename === "regression.jsonl";
    assert.equal(state.syncStatus, staleBatch || expected.state === "resnapshot_required"
      ? "resync_required" : expected.state);
    assert.equal(state.readOnly, staleBatch || expected.read_only);
    assert.equal(state.unknownEvents, expected.unknown_events);
    assert.equal(state.lastSeq, expected.snapshot.watermark_seq);
    const snapshot = structuredClone(state.snapshot) as (DesktopSnapshot & {
      new_snapshot_field?: unknown;
      work_views: Array<{ new_work_field?: unknown }>;
    });
    delete snapshot.new_snapshot_field;
    for (const work of snapshot.work_views) delete work.new_work_field;
    assert.deepEqual(snapshot, expected.snapshot);
    assert.deepEqual(state.replayErrors, staleBatch ? ["E_RESYNC_REQUIRED"] : expected.errors);

    if (filename === "dynamic.jsonl") {
      const work = state.works.w_01!;
      assert.equal(work.routingMode, "PmWorkers");
      assert.equal(work.localRepairs[0].generation, 2);
      assert.deepEqual(work.specTestConflict?.frozen_clause_refs, ["clause_01"]);
    }
  });
}

test("gaps and overflow preserve the last snapshot until a replacement arrives", () => {
  for (const [from, count, bytes] of [[1, 0, 0], [0, MAX_DELTA_EVENTS + 1, 0], [0, 0, MAX_DELTA_BYTES + 1]]) {
    const store = createWorkbenchStore();
    store.applySnapshot(initial);
    const before = store.getState();
    const event = { work_uid: "", seq: 1, type: "future", payload: {} };
    store.applyDelta({ from_seq: from, to_seq: 1, events: Array(count).fill(event) }, bytes);
    assert.equal(store.getState().syncStatus, "resync_required");
    assert.equal(store.getState().readOnly, true);
    assert.equal(store.getState().snapshot, before.snapshot);
    store.applyDelta({ from_seq: 0, to_seq: 1, events: [] });
    assert.equal(store.getState().lastSeq, 0);
    store.applySnapshot({ ...initial, watermark_seq: 1 });
    assert.equal(store.getState().syncStatus, "current");
    assert.equal(store.getState().approvalsMayBeStale, true);
    assert.equal(store.getState().factsMayBeStale, true);
  }
});

test("disconnect keeps the view read-only and focus none never selects a candidate", () => {
  const store = createWorkbenchStore();
  store.applySnapshot({ ...initial, watermark_seq: 17 });
  assert.equal(store.getState().activeWorkUid, null);
  const snapshot = store.getState().snapshot;
  store.setDisconnected("host stopped");
  assert.equal(store.getState().syncStatus, "disconnected");
  assert.equal(store.getState().readOnly, true);
  assert.equal(store.getState().snapshot, snapshot);
  assert.deepEqual(store.getState().banner, { reason: "host stopped", as_of_seq: 17 });
  store.applySnapshot({ ...initial, watermark_seq: 18, focus: { resolution: "required" } });
  assert.equal(store.getState().readOnly, false);
  assert.equal(store.getState().activeWorkUid, null);
  assert.equal(store.getState().banner, null);
  assert.equal(store.getState().approvalsMayBeStale, true);
  store.applySnapshot({ ...initial, watermark_seq: 18, focus: { resolution: "repair_required", repair_reason: "lease" } });
  assert.equal(store.getState().activeWorkUid, null);
});

test("inbox, read receipts and notification facts use independent namespaces", () => {
  const store = createWorkbenchStore();
  store.applySnapshot(initial);
  const blank = store.getState();
  store.dispatch({ type: "inboxRead", id: "shared", at: 1 });
  store.dispatch({ type: "inboxAck", id: "shared", at: 2 });
  const inbox = store.getState();
  assert.equal(inbox.inboxRead.shared, 1);
  assert.equal(inbox.inboxAck.shared, 2);
  assert.equal(inbox.readReceipts, blank.readReceipts);
  assert.equal(inbox.notificationFacts, blank.notificationFacts);

  const receipt = { receipt_id: "shared", client_id: "client", read_at_ms: 3 };
  store.dispatch({ type: "readReceipt", receipt });
  const withReceipt = store.getState();
  assert.equal(withReceipt.inboxRead, inbox.inboxRead);
  assert.equal(withReceipt.inboxAck, inbox.inboxAck);
  assert.equal(withReceipt.notificationFacts, blank.notificationFacts);
  for (const [fact, at] of [["seen", 4], ["dismissed", 5], ["acted", 6], ["seen", 7]] as const) {
    store.dispatch({ type: "notificationFact", id: "shared", fact, at });
  }
  assert.deepEqual(store.getState().notificationFacts.shared, { seen: 4, dismissed: 5, acted: 6 });
  assert.equal(store.getState().readReceipts, withReceipt.readReceipts);
  assert.equal(store.getState().inboxRead, inbox.inboxRead);
  assert.equal(store.getState().inboxAck, inbox.inboxAck);
  assert.deepEqual(Object.values(withReceipt.readReceipts), [receipt]);
});

const binding: schema.ApprovalBinding = {
  approval_id: "a", work_uid: "w", run_id: "r", tool_call_id: "t", attempt: 1, owner_epoch: 2,
  tool_fingerprint: "tool", args_digest: "digest", resource_scope_digest: "scope", policy_hash: "policy",
  policy_seq: 3, grant_id: null, principal_id: "principal", agent_chain: ["agent"], binding_version: 1,
  request_digest: "request",
};

test("approval projection strips args and retains winning CAS conflicts across refresh", () => {
  const store = createWorkbenchStore();
  const first: ApprovalProjection = { binding, status: "Pending", deadline_at_ms: 10, decision_seq: 1 };
  const unsafe = {
    ...first, binding: { ...binding, args: "secret" }, args: "secret", payload: { args: "secret" },
  };
  store.applySnapshot({ ...initial, approvals: [unsafe, { ...first, binding: { ...binding, approval_id: "b" }, deadline_at_ms: 4 }] });
  assert.deepEqual(store.getState().approvals.map((approval) => approval.binding.approval_id), ["b", "a"]);
  assert.equal(Object.keys(store.getState().approvals[1].binding).length, 16);
  assert.equal(JSON.stringify(store.getState()).includes("secret"), false);
  const winner = { approval_id: "a", decision_seq: 2, client: "winner", time: 5, decision: "deny" } as const;
  store.dispatch({ type: "approval", approval: { ...first, status: "Denied", decision_seq: 2 } });
  store.dispatch({ type: "approval", approval: first });
  store.dispatch({ type: "approvalConflict", conflict: winner });
  store.dispatch({ type: "approvalConflict", conflict: { ...winner, client: "loser" } });
  assert.equal(store.getState().approvals[1].status, "Denied");
  store.applySnapshot({ ...initial, watermark_seq: 8 });
  assert.deepEqual(store.getState().approvalConflicts.a, winner);
});

test("client rejects non-allowlisted commands and unsafe payloads before invoking the bridge", async () => {
  const store = createWorkbenchStore();
  store.applySnapshot(initial);
  const calls: [DesktopCommand, Readonly<Record<string, unknown>>][] = [];
  const client = new DesktopApiClient({
    async invoke(command, payload) { calls.push([command, payload]); return {}; },
  }, store.getState);
  const uncheckedInvoke = client.invoke.bind(client) as (command: string, payload: unknown) => Promise<unknown>;
  const uncheckedWire = client.invokeWire.bind(client) as (command: string, payload: unknown) => Promise<unknown>;
  const work = { work_uid: "w", command: "acceptance.accept_unverified", payload: {} } as const;
  for (const [command, payload, reason] of [
    ["work.verify", {}, "E_DEPRECATED_METHOD"],
    ["work.accept", {}, "E_DEPRECATED_METHOD"],
    ["work.reject", {}, "E_DEPRECATED_METHOD"],
    ["portfolio_list", {}, "E_CAPABILITY_DENIED"],
    ["work_command", { ...work, command: "context.expand" }, "E_CAPABILITY_DENIED"],
    ["work_command", { ...work, command: "work.reject" }, "E_DEPRECATED_METHOD"],
    ["work_command", { ...work, command: "made.up" }, "E_CAPABILITY_DENIED"],
    ["work_command", { ...work, payload: { operation_id: "shared" } }, "E_INVALID_PARAMS"],
    ["focus_use", { operation_id: "switch" }, "E_INVALID_PARAMS"],
    ["approval_decide_batch", { decision: "allow_always" }, "E_INVALID_PARAMS"],
    ["approval_decide_batch", { decision: "deny", items: [{ approval_id: "a", decision: "approve" }] }, "E_INVALID_PARAMS"],
    ["work_command", work, "E_INVALID_PARAMS"],
    ["work_command", { ...work, payload: { confirm: true } }, "E_INVALID_PARAMS"],
    ["work_command", { ...work, payload: { acknowledged_unverified: true } }, "E_INVALID_PARAMS"],
  ] as const) {
    await assert.rejects(uncheckedInvoke(command, payload), (error: schema.UiError) => {
      assert.equal(error.reason, reason);
      assert.equal(Object.keys(error).length, 8);
      return true;
    });
  }
  await assert.rejects(uncheckedWire("attention.timeout", {}), { reason: "E_CAPABILITY_DENIED" });
  await assert.rejects(uncheckedWire("focus.release", {}), { reason: "E_CAPABILITY_DENIED" });
  assert.equal(calls.length, 0);

  await client.invokeWire("work.command", { ...work, payload: { confirm: true, acknowledged_unverified: true } });
  await client.invoke("approval_decide_batch", { decision: "deny", items: [{ approval_id: "a", decision_seq: 1 }], reason: "declined" });
  assert.deepEqual(calls.map(([command]) => command), ["work_command", "approval_decide_batch"]);
  const keys = calls.map(([, payload]) => String(payload.idempotency_key));
  for (const key of keys) assert.match(key, /^[\da-f]{8}-[\da-f]{4}-4[\da-f]{3}-[89ab][\da-f]{3}-[\da-f]{12}$/);
  assert.notEqual(keys[0], keys[1]);
  assert.equal("decision" in calls[1][1], false);

  store.setDisconnected("offline");
  await assert.rejects(client.invoke("inbox_ack", { ids: ["a"] }), { reason: "E_RESYNC_REQUIRED" });
  await client.invoke("host_status", {});
  store.applySnapshot(initial);
  store.applyDelta({ from_seq: 2, to_seq: 3, events: [] });
  await assert.rejects(client.invoke("notify_ack", { id: "a", fact: "seen" }), { reason: "E_RESYNC_REQUIRED" });
  assert.deepEqual(calls.map(([command]) => command), ["work_command", "approval_decide_batch", "host_status"]);
});

test("catalog keys and repeated placeholders match, and locale switches atomically", () => {
  assert.deepEqual(Object.keys(zh).sort(), Object.keys(en).sort());
  const placeholders = (message: string) => [...message.matchAll(/\{(\w+)\}/g)].map((match) => match[1]).sort();
  for (const key of Object.keys(en) as (keyof typeof en)[]) {
    assert.deepEqual(placeholders(zh[key]), placeholders(en[key]), key);
  }
  for (const state of schema.APPROVAL_STATE_VALUES) assert.ok(en[`approval.state.${state}`]);
  assert.equal(resolveLocale("zh-Hant-TW", "en-US", "en"), "zh-CN");
  assert.equal(resolveLocale(undefined, "zh_CN.UTF-8", "en"), "zh-CN");
  assert.equal(resolveLocale("en-GB", "zh-CN", "zh"), "en");
  assert.equal(resolveLocale(undefined, undefined, "zh"), "zh-CN");
  assert.equal(resolveLocale(undefined, undefined, "fr-FR"), "en");
  const translator = createTranslator("en");
  const params = { client: "Kim", time: "10:00", decision: "deny" };
  assert.equal(translator.t("approval.conflict", params), "Kim recorded deny at 10:00.");
  translator.setLocale("zh-CN");
  assert.equal(translator.locale, "zh-CN");
  assert.equal(translator.t("approval.conflict", params), "Kim 已于 10:00 作出决定：deny。");
  assert.equal(translator.t("route.approvals"), "审批中心");
});

test("Work extensions and reconciliation records stay scoped to the owning Work", () => {
  const store = createWorkbenchStore();
  const first = initial.work_views[0];
  const second = { ...first, work_uid: "other" };
  const compile: schema.CompileReport = {
    work_uid: first.work_uid, run_id: "run", strategy: "C1", cached_input_tokens: 0,
    uncached_input_tokens: 0, thinking_reserve: 0, concord: { fresh: 0, patched: 0, suppressed: 0 },
    invalidation_counts: { checked: 2, invalidated: 1 }, items: [],
  };
  const mustNot: schema.MustNotChange[] = [{
    constraint_id: "preserve", intent_revision: 2, change: "active", constraint: "Preserve input",
  }];
  const intents = [{ intent_revision: 2 }];
  store.applySnapshot({ ...initial, work_views: [first, second] });
  store.applyDelta({
    from_seq: 0, to_seq: 1, events: [{
      work_uid: first.work_uid, seq: 1, type: "entry_appended",
      payload: {
        timeline_cursor: first.timeline_cursor,
        work_view: { ...first, compile_report: compile, goal_must_not: mustNot, intent_edits: intents },
      },
    }],
  });
  const { works } = store.getState();
  assert.deepEqual(works[first.work_uid]?.compileReport, compile);
  assert.deepEqual(works[first.work_uid]?.concordInvalidations, compile.invalidation_counts);
  assert.deepEqual(works[first.work_uid]?.goalMustNot, mustNot);
  assert.deepEqual(works[first.work_uid]?.intentEdits, intents);
  assert.equal(works.other?.compileReport, null);

  const namespaces = ["OutcomeUnknown", "NeedsManualReconciliation", "Failed"] as const;
  for (const namespace of namespaces) {
    const error = { state: "error", reason: namespace, message_key: "banner.error", message_args: [], trace_id: namespace } as const;
    store.dispatch({ type: "reconciliation", namespace, id: "shared", error });
  }
  for (const namespace of namespaces) {
    assert.equal(store.getState().reconciliation[namespace].shared?.reason, namespace);
  }
});
