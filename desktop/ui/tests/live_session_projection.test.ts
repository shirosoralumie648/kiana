import assert from "node:assert/strict";
import test from "node:test";
import { canDecide, groupExecEvents } from "../src/cockpit/model.ts";
import { projectApproval, projectCell, projectDecision, projectExecution, projectMessages } from "../src/state/liveProjection.ts";

test("real flat cockpit shapes keep writes visible, fold consecutive exploration, and indicate stale anchors", () => {
  const cells = new Map<string, NonNullable<ReturnType<typeof projectCell>>>();
  function accept(tool: string, id: string, category: string, status: string, space = "space-one") {
    const cell = projectCell({ space_id: space, run_id: "run", phase_id: "run:phase", phase_title: "Read workspace",
      cell_id: id, category, status, items: [{ tool, status, ms: 7, args: { key: "should be absent" } }] });
    if (cell) cells.set(cell.id, cell);
  }
  accept("read", "one", "read", "running");
  accept("read", "one", "read", "ok");
  accept("ls", "two", "read", "ok");
  accept("edit", "three", "write", "failed");
  accept("read", "four", "read", "running", "space-two");
  const [phase] = projectExecution(cells.values(), "space-one");
  assert.equal(phase.active, false);
  assert.deepEqual(phase.events.map(event => event.kind), ["read", "inspect", "write"]);
  assert.deepEqual(groupExecEvents(phase.events).map(row => row.kind), ["explore", "effect"]);
  assert.equal(phase.events[2].status, "failed");
  assert.doesNotMatch(JSON.stringify(phase), /should be absent/);

  const decision = projectDecision({ decision_id: "decision", summary: "Keep the earlier API", steerable: true,
    evidence_refs: [{ path: "file.txt", start_line: 4, stale: true }] }, "Decision");
  assert.equal(decision?.steerable, true);
  assert.equal(decision?.stale, true);
  assert.deepEqual(decision?.evidence, [{ path: "file.txt", line: 4, stale: true }]);
});

test("an incomplete approval payload stays deny-only and only sanitized display fields reach the card", () => {
  const data = { approval_id: "a", status: "Pending", decision_seq: 4, deadline_at_ms: 2000, risk: "Unknown",
    args: { command: "printf OK", path: "file.txt", private_field: "should be absent" } };
  const truncated = projectApproval({ view: { data: { ...data, actions: ["deny"], payload: { truncated: true } } } }, "Shell")!;
  assert.equal(truncated.card.displayCommand, undefined);
  assert.equal(canDecide(truncated.card, "approve", 1000), false);
  assert.equal(canDecide(truncated.card, "deny", 1000), true);
  const complete = projectApproval({ view: { data: { ...data, actions: ["allow_once", "deny"], payload: { truncated: false } } } }, "Shell")!;
  assert.equal(complete.card.decisionSeq, 4);
  assert.equal(complete.card.risk, "unknown");
  assert.equal(complete.card.displayCommand, "printf OK");
  assert.deepEqual(complete.card.displayPaths, ["file.txt"]);
  assert.equal(canDecide(complete.card, "approve", 1000), true);
  assert.doesNotMatch(JSON.stringify(complete), /should be absent/);
});

test("chat history projects visible text without reasoning or tool parameters", () => {
  const messages = projectMessages([
    { entry_id: "1", message: { role: "user", content: "hello" } },
    { entry_id: "2", message: { role: "assistant", content: [
      { type: "thinking", text: "private reasoning" }, { type: "toolCall", arguments: { key: "private key" } },
      { type: "text", text: "world" },
    ] } },
    { entry_id: "3", message: { role: "toolResult", content: [{ type: "text", text: "tool output" }] } },
  ], "startup-session");
  assert.deepEqual(messages.map(message => [message.sessionId, message.role, message.text]), [
    ["startup-session", "user", "hello"], ["startup-session", "assistant", "world"],
  ]);
});
