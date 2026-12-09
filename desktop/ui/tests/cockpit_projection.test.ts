import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { projectAcceptance, projectMission } from "../src/state/cockpitProjection.ts";
import { currentAcceptance } from "../src/cockpit/model.ts";
import { renderMarkdown } from "../src/session/markdown.ts";
import type { MissionWorkView } from "../src/state/cockpitProjection.ts";

const frames = readFileSync(new URL("../../../protocol/fixtures/replay/normal.jsonl", import.meta.url), "utf8");
const recorded: MissionWorkView = JSON.parse(frames.split("\n")[0]).payload.work_views[0];

test("live receipt and budget projections retain host evidence and units", () => {
  const submission = { ...recorded, lifecycle: "Submitted", last_receipt_status: "Completed" };
  const projection = projectAcceptance(submission);
  assert.equal(projection?.receipt, "submitted");
  assert.deepEqual(currentAcceptance(projection!), { verification: "unverified", settlement: "open", currentEvidence: true });
  assert.deepEqual(projectMission(recorded, "Existing work")?.spend, { usedUsd: 0.00001, limitUsd: 0.0001 });
  assert.equal(projectMission({ ...recorded, lifecycle: "AwaitingApproval" })?.status, "waiting");
});

test("a completed receipt is never projected as verification or acceptance evidence", () => {
  const projection = projectAcceptance({
    ...recorded, lifecycle: "Accepted", last_receipt_status: "Completed",
    acceptance: { verdict: "Unverified", gate_outcome: "StaySubmitted" },
  });
  assert.equal(currentAcceptance(projection!).settlement, "open");
});

test("live acceptance carries command evidence, verifier findings, and evidence previews to the panel", () => {
  const work = {
    ...recorded, lifecycle: "Accepted", last_receipt_status: "Completed",
    acceptance: { verdict: "Passed", gate_outcome: "Accept" },
    commands: { "acceptance.close_or_reconcile": { acceptance_key: { submission_seq: 5, run_id: "run-5" } } },
  };
  const detail = {
    verdict: "Passed", gate_outcome: "Accept", acceptance_key: { submission_seq: 5, run_id: "run-5" },
    tested_sha: "sha-5", accepted_sha: "sha-5",
    findings: [{ severity: "Warning", message_key: "verification.example", message_args: ["test target"], evidence_refs: ["evidence-5"] }],
    build: { state: "Passed", evidence: [{ command: "npm run build", exit_code: 0, duration_ms: 120 }] },
    unit_test: { state: "Passed", evidence: [{
      command: "npm test", exit_code: 1, duration_ms: 5, detail: "Assertion failed", reference: { path: "test/example.ts", line: 3 },
    }] },
  };
  const details = new Map([["evidence-5", {
    evidence: { status: "Available" }, preview: { kind: "text", content: "Verifier report" },
  }]]);
  const result = projectAcceptance(work, detail, details, key => key);
  assert.equal(result?.build, "passed");
  assert.equal(result?.buildEvidence?.[0].durationMs, 120);
  assert.equal(result?.unitTest, "failed");
  assert.deepEqual(result?.unitTestEvidence?.[0].reference, { path: "test/example.ts", line: 3 });
  assert.equal(result?.evidence?.[0].detail, "Available\nVerifier report");
  assert.ok(result?.evidence?.some(item => item.command === "ide.live.acceptance.tested_sha" && item.detail === "sha-5"));
  assert.equal(result?.settlement, "open");
});

test("acceptance keeps conflict references and withholds a verdict about an older candidate", () => {
  const conflict = { frozen_clause_refs: ["spec.md#frozen"], reproduction_evidence_refs: ["evidence-4"] };
  const work = {
    ...recorded, lifecycle: "Accepted", last_receipt_status: "Completed", submission_seq: 5,
    acceptance: { verdict: "SpecTestConflict", gate_outcome: "SpecTestConflict", spec_test_conflict: conflict },
  };
  const current = projectAcceptance(work, { acceptance_key: { submission_seq: 5 } });
  assert.equal(current?.verification, "specTestConflict");
  assert.deepEqual(current?.specTestConflict, conflict);
  assert.equal(current?.settlement, "open");
  const superseded = projectAcceptance(work, {
    verdict: "Passed", gate_outcome: "Accept", acceptance_key: { submission_seq: 4 }, build: "Passed", unit_test: "Passed",
  });
  assert.deepEqual(currentAcceptance(superseded!), { verification: "unverified", settlement: "open", currentEvidence: false });
  assert.equal(superseded?.build, undefined);
});

test("conversation markdown keeps formatting while disabling markup and unsafe links", () => {
  const source = "**result** [unsafe](javaScript:alert%281%29)\n\n<img src=x onerror=alert(1)>\n\n[docs](https://example.test/doc)";
  const rendered = renderMarkdown(source);
  assert.match(rendered, /<strong>result<\/strong>/);
  assert.match(rendered, /&lt;img/);
  assert.match(rendered, /href="https:\/\/example\.test\/doc"/);
  assert.doesNotMatch(rendered, /<img|href="javascript:/i);
  assert.equal(renderMarkdown(source), rendered);
});
