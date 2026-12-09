import type { CockpitData } from "../cockpit/model.ts";
import { translator } from "../cockpit/shared.tsx";
import type { Locale } from "../i18n/index.ts";

export function labData(locale: Locale, requestedAt: number): CockpitData {
  const t = translator(locale);
  const regressionCommand = "cargo test --locked refresh_race";
  const refreshPath = "src/auth/refresh.rs";
  const testPath = "tests/auth/refresh_race.rs";
  const explore = t("lab.phase.explore");
  const implement = t("lab.phase.implement");
  const verify = t("lab.phase.verify");
  const firstWorker = t("lab.worker.one");
  const secondWorker = t("lab.worker.two");
  const pm = t("lab.worker.pm");
  return {
    mission: {
      goal: t("lab.goal"), status: "waiting", detail: t("lab.mission_detail"), elapsedSeconds: 28,
      step: { current: 3, total: 4, label: verify },
      workers: [
        { id: "pm", label: pm, status: "thinking", summary: t("lab.phase.review") },
        { id: "auth", label: firstWorker, status: "executing", summary: implement },
        { id: "test", label: secondWorker, status: "waiting", summary: verify },
      ],
      budget: { usedTokens: 33700, limitTokens: 40000, cachePercent: 71, estimatedUsd: 0.14 },
    },
    plan: {
      revision: 3,
      steps: [
        { id: "explore", label: explore, status: "done", worker: firstWorker },
        { id: "implement", label: implement, status: "active", worker: firstWorker, dependsOn: ["explore"], writeScope: [refreshPath], elapsedSeconds: 28, criteria: t("lab.criteria") },
        { id: "verify", label: verify, status: "blocked", worker: secondWorker, dependsOn: ["implement"], detail: t("lab.blocked") },
        { id: "review", label: t("lab.phase.review"), status: "pending", worker: pm, dependsOn: ["verify"] },
        { id: "drop", label: t("lab.phase.drop"), status: "replanned", detail: t("lab.replanned") },
      ],
      revisions: [{ revision: 2, summary: t("lab.replanned") }],
    },
    execution: [{
      title: implement,
      workerId: "auth",
      active: true,
      events: [
        { id: "read", kind: "read", tool: "read", target: refreshPath, summary: t("lab.exec_read"), durationMs: 84 },
        { id: "search", kind: "search", tool: "grep", target: "refresh_guard", summary: t("lab.exec_search"), durationMs: 151 },
        { id: "write", kind: "write", tool: "apply_patch", target: refreshPath, summary: t("lab.exec_write"), changes: { added: 42, removed: 8 }, durationMs: 812 },
        { id: "inspect", kind: "inspect", tool: "lsp_references", target: "TokenStore", summary: t("lab.exec_inspect"), durationMs: 902 },
      ],
    }, {
      title: explore,
      workerId: "pm",
      events: [{ id: "review-plan", kind: "read", tool: "read", target: "docs/auth/refresh-plan.md", summary: t("lab.replanned"), durationMs: 127 }],
    }, {
      title: verify,
      workerId: "test",
      events: [{ id: "review-tests", kind: "read", tool: "read", target: testPath, summary: t("lab.blocked"), durationMs: 282 }],
    }],
    decisions: [{
      id: "refresh-guard",
      title: t("lab.decision_title"),
      conclusion: t("lab.conclusion"),
      alternative: t("lab.alternative"),
      evidence: [{ path: refreshPath, line: 84 }, { path: testPath, line: 132, stale: true }],
      pivot: { attempt: 2, summary: t("lab.pivot") },
    }],
    approval: {
      id: "sample-test-run", title: t("lab.approval_title"), displayCommand: regressionCommand, displayPaths: ["tests/auth/"], risk: "medium",
      status: "pending", decisionSeq: 12, expiresAtMs: requestedAt + 3600000, actions: ["approve", "deny"],
    },
    acceptance: {
      run: "done", receipt: "submitted", verification: "unverified", settlement: "open", submissionSeq: 31, verificationSubmissionSeq: 31,
      summary: t("lab.acceptance_note"),
      evidence: [{ id: "reproduction", command: regressionCommand, exitCode: 101, durationMs: 1771, detail: t("lab.evidence_note"), reference: { path: testPath, line: 132 } }],
    },
    context: {
      limitTokens: 100000, buckets: { rules: 6100, plan: 9900, memory: 6500, files: 37500, history: 19700 },
      prompt: [
        { id: 1, name: "mode", tokens: 147 }, { id: 2, name: "truth", tokens: 119 }, { id: 3, name: "tools", tokens: 1452 },
        { id: 4, name: "role", tokens: 641 }, { id: 5, name: "project", tokens: 1660, summary: t("lab.prompt_summary") },
        { id: 6, name: "skills", tokens: 283 }, { id: 7, name: "workspace", tokens: 994 },
      ],
      memories: [{ id: "migration", label: t("lab.memory_name"), stale: true, scope: "ProjectShared", confidence: 0.61 }],
      files: [{ path: refreshPath, version: "r17" }, { path: testPath, version: "r12", stale: true }],
    },
  };
}
