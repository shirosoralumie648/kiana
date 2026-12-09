/** Maps Work and fleet data to cockpit mission, verification, and plan views. */

import type { FleetAgent, WorkflowRun } from "../api/fleet.ts";
import type { SpecTestConflict, WorkForegroundView } from "../api/schema.ts";
import type { AcceptancePanelState, CheckState } from "../cockpit/FourLayerAcceptance.tsx";
import type { AcceptanceState, ExecPhase, MissionPulse, PlanReport, PlanStatus, PlanStep, PulseStatus, VerificationEvidence } from "../cockpit/model.ts";
import type { Translator } from "../i18n/index.ts";
import { list, number, record, string } from "./liveProjection.ts";

/** Foreground Work view with the mission fields used by the cockpit. */
export type MissionWorkView = WorkForegroundView & {
  readonly auxiliary?: {
    readonly subagents?: readonly { readonly id: string; readonly title?: string; readonly state: string }[];
  };
};

const runStates = new Map<string, NonNullable<AcceptanceState["run"]>>([
  ["Success", "done"], ["Failed", "failed"], ["Cancelled", "cancelled"],
  ["Interrupted", "interrupted"], ["TimedOut", "timedOut"], ["Running", "running"],
  ["Pending", "pending"], ["AwaitingApproval", "pending"],
]);
const receiptStates = new Map<string, NonNullable<AcceptanceState["receipt"]>>([
  ["Completed", "submitted"], ["Partial", "partial"], ["Failed", "failed"],
  ["Cancelled", "cancelled"], ["Interrupted", "interrupted"],
]);
const verdictStates = new Map<string, NonNullable<AcceptanceState["verification"]>>([
  ["Passed", "passed"], ["Failed", "failed"], ["SpecTestConflict", "specTestConflict"], ["Unverifiable", "unverifiable"],
  ["Running", "running"],
]);
const settlements = new Map<string, NonNullable<AcceptanceState["settlement"]>>([
  ["Accepted", "accepted"], ["Rejected", "rejected"], ["UserAcceptedUnverified", "userAcceptedUnverified"],
]);

const activeWorkerStates = new Map<string, PulseStatus>([
  ["running", "executing"], ["active", "executing"], ["verifying", "verifying"], ["thinking", "thinking"],
  ["awaitingapproval", "waiting"], ["needsapproval", "waiting"], ["blocked", "waiting"], ["paused", "waiting"],
]);

const checkStates = new Map<string, CheckState>([
  ["pending", "pending"], ["running", "running"], ["passed", "passed"], ["failed", "failed"], ["unverifiable", "unverifiable"],
]);

const textList = (value: unknown) => list(value).filter((item): item is string => typeof item === "string" && !!item);
const seq = (value: unknown) => typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : undefined;

function conflictEvidence(value: unknown): SpecTestConflict | undefined {
  const conflict = record(value);
  const frozen = textList(conflict.frozen_clause_refs);
  const reproduction = textList(conflict.reproduction_evidence_refs);
  if (frozen.length || reproduction.length) return { frozen_clause_refs: frozen, reproduction_evidence_refs: reproduction };
}

function evidenceReference(path: unknown, line: unknown): VerificationEvidence["reference"] {
  const relative = string(path);
  const firstLine = seq(line);
  if (!relative || /^[\\/]|^[A-Za-z]+:/.test(relative) || relative.includes("\0") || relative.split(/[\\/]/).includes("..")) return;
  if (firstLine) return { path: relative, line: firstLine };
}

function commandEvidence(value: unknown): VerificationEvidence[] {
  return list(value).flatMap((raw, index) => {
    const item = record(raw);
    const command = string(item.command);
    if (!command) return [];
    const reference = record(item.reference);
    return [{
      id: string(item.id) ?? `command-${index}`, command,
      exitCode: number(item.exit_code), durationMs: seq(item.duration_ms), detail: string(item.detail),
      reference: evidenceReference(reference.path, reference.line ?? reference.start_line),
    }];
  });
}

function projectCheck(value: unknown, evidence: unknown) {
  const report = record(value);
  const state = string(value) ?? string(report.state);
  const items = commandEvidence(evidence ?? report.evidence);
  return { state: items.some(nonzeroExit) ? "failed" as const : checkStates.get(state?.toLowerCase() ?? ""), evidence: items };
}

const nonzeroExit = (item: VerificationEvidence) => item.exitCode !== undefined && item.exitCode !== 0;

/** Extracts verification evidence references from a wire value. */
export function verificationReferences(value: unknown): readonly string[] {
  const view = record(value);
  return [...new Set([
    ...list(view.findings).flatMap(raw => textList(record(raw).evidence_refs)),
    ...textList(record(view.spec_test_conflict).reproduction_evidence_refs),
  ])];
}

function findingsEvidence(value: unknown, details?: ReadonlyMap<string, unknown>): VerificationEvidence[] {
  const view = record(value);
  const findings = list(view.findings).map((raw, index) => {
    const finding = record(raw);
    const label = [string(finding.severity), string(finding.message_key), ...textList(finding.message_args)].filter(Boolean).join(" · ");
    return { id: `finding-${index}`, label, references: textList(finding.evidence_refs) };
  });
  const referenced = new Set(findings.flatMap(finding => finding.references));
  const reproduction = textList(record(view.spec_test_conflict).reproduction_evidence_refs)
    .filter(id => !referenced.has(id));
  return [
    ...findings.flatMap(finding => {
      if (!finding.references.length) return finding.label ? [{ id: finding.id, command: finding.label }] : [];
      return finding.references.map((id, index) => evidencePreview(`${finding.id}-${index}`, id, finding.label, details?.get(id)));
    }),
    ...reproduction.map(id => evidencePreview(id, id, undefined, details?.get(id))),
  ];
}

function evidencePreview(key: string, id: string, label: string | undefined, detail: unknown): VerificationEvidence {
  const result = record(detail);
  const handle = record(result.evidence);
  const preview = record(result.preview);
  return {
    id: key,
    command: label ? `${label} · ${id}` : id,
    detail: [string(handle.status), preview.kind === "text" ? string(preview.content) : undefined].filter(Boolean).join("\n") || undefined,
    reference: evidenceReference(result.relative_path, result.line ?? result.start_line),
  };
}

function acceptanceMetadata(value: unknown, t?: Translator): VerificationEvidence[] {
  if (!t) return [];
  const view = record(value);
  const deadline = seq(view.deadline_at_ms);
  const fields = new Map<string, string | undefined>([
    ["tested_sha", string(view.tested_sha)],
    ["accepted_sha", string(view.accepted_sha)],
    ["reasons", textList(view.reasons).join(", ")],
    ["decider", string(view.decider)],
    ["deadline", deadline !== undefined && deadline <= 8_640_000_000_000_000 ? new Date(deadline).toLocaleString() : undefined],
  ]);
  return [...fields].flatMap(([id, detail]) => detail ? [{ id, command: t(`ide.live.acceptance.${id}`), detail }] : []);
}

/** Builds the acceptance panel view from the focused Work's evidence. */
export function projectAcceptance(
  work?: MissionWorkView | Readonly<Record<string, unknown>>,
  detail?: unknown,
  evidenceDetails?: ReadonlyMap<string, unknown>,
  t?: Translator,
): AcceptancePanelState | undefined {
  if (!work) return undefined;
  const fields = record(work);
  const run = record(fields.run_terminal);
  const foreground = record(fields.acceptance);
  const verification = { ...foreground, ...record(detail) };
  const commands = record(fields.commands);
  const activeKey = record(record(commands["acceptance.prove"] ?? commands["acceptance.close_or_reconcile"]).acceptance_key);
  const verifiedKey = record(verification.acceptance_key);
  const submissionSeq = seq(foreground.submission_seq) ?? seq(fields.submission_seq) ?? seq(activeKey.submission_seq);
  const verificationSubmissionSeq = seq(verification.verification_submission_seq) ?? seq(verifiedKey.submission_seq);
  const keyMismatch = ["work_uid", "run_id", "epoch", "criteria_version", "criteria_hash", "base", "head", "artifact_digest",
    "test_source_hash", "env", "runner_id", "verifier_id", "policy_version", "hash_scheme"].some(key =>
    activeKey[key] !== undefined && verifiedKey[key] !== undefined && activeKey[key] !== verifiedKey[key]);
  const tested = string(verification.tested_sha);
  const accepted = string(verification.accepted_sha);
  const current = !keyMismatch && !(tested && accepted && tested !== accepted) && verification.gate_outcome !== "Superseded"
    && (verifiedKey.work_uid === undefined || verifiedKey.work_uid === fields.work_uid)
    && (submissionSeq === undefined || verificationSubmissionSeq === undefined || submissionSeq === verificationSubmissionSeq);
  const build = projectCheck(verification.build, verification.build_evidence);
  const unitTest = projectCheck(verification.unit_test, verification.unit_test_evidence);
  const commandEvidenceItems = commandEvidence(verification.verification_evidence ?? verification.evidence);
  const specTestConflict = current ? conflictEvidence(verification.spec_test_conflict) : undefined;
  const reportedVerdict = verdictStates.get(string(verification.verdict) ?? "");
  const verdict = !current ? "unverified" : specTestConflict || verification.gate_outcome === "SpecTestConflict"
    ? "specTestConflict" : commandEvidenceItems.some(nonzeroExit) && reportedVerdict === "passed" ? "failed" : reportedVerdict ?? "unverified";
  const settlement = settlements.get(string(fields.lifecycle) ?? "") ?? "open";
  const acceptedByGate = !verification.gate_outcome || verification.gate_outcome === "Accept";
  const currentSubmission = submissionSeq ?? verificationSubmissionSeq;
  return {
    run: runStates.get(string(run.terminal) ?? string(run.state) ?? ""),
    receipt: receiptStates.get(string(fields.last_receipt_status) ?? ""),
    verification: verdict,
    settlement: settlement === "accepted" && (verdict !== "passed" || !acceptedByGate || build.state === "failed" || unitTest.state === "failed")
      ? "open" : settlement,
    submissionSeq: currentSubmission,
    verificationSubmissionSeq,
    specTestConflict,
    build: current ? build.state : undefined,
    unitTest: current ? unitTest.state : undefined,
    buildEvidence: current ? build.evidence : undefined,
    unitTestEvidence: current ? unitTest.evidence : undefined,
    summary: current ? string(verification.summary) : undefined,
    evidence: current ? [...commandEvidenceItems, ...findingsEvidence(verification, evidenceDetails), ...acceptanceMetadata(verification, t)] : undefined,
  };
}

/** Derives the mission step indicator from execution phases. */
export function projectMissionStep(phases: readonly ExecPhase[]): MissionPulse["step"] {
  if (!phases.length) return;
  const active = phases.findLastIndex(phase => phase.active);
  const index = active < 0 ? phases.length - 1 : active;
  return { current: index + 1, total: phases.length, label: phases[index].title };
}

/** Combines Work state and execution phases into the mission pulse. */
export function projectMission(work?: MissionWorkView, title?: string, phases: readonly ExecPhase[] = []): MissionPulse | undefined {
  if (!work) return undefined;
  const evidence = projectAcceptance(work);
  let status: PulseStatus = "waiting";
  if (evidence?.verification === "failed" || evidence?.verification === "specTestConflict"
    || evidence?.run === "failed" || evidence?.run === "timedOut") status = "failed";
  else if (evidence?.verification === "passed") status = "verified";
  else if (work.lifecycle !== "AwaitingApproval" && evidence?.run === "running") status = "executing";
  const { used_micro_usd, limit_micro_usd } = work.budget_summary;
  return {
    goal: title ?? work.work_uid,
    status,
    step: projectMissionStep(phases),
    workers: work.auxiliary?.subagents?.flatMap(worker => {
      const state = activeWorkerStates.get(worker.state.toLowerCase().replace(/[\s_-]+/g, ""));
      return state ? [{ id: worker.id, label: worker.title ?? worker.id, status: state }] : [];
    }),
    spend: {
      usedUsd: used_micro_usd / 1_000_000,
      limitUsd: limit_micro_usd == null ? undefined : limit_micro_usd / 1_000_000,
    },
  };
}

const workflowStepStatuses = new Map<string, PlanStatus>([
  ["passed", "done"], ["finished", "done"],
  ["running", "active"],
  ["failed", "blocked"], ["awaiting_human", "blocked"], ["paused", "blocked"],
  ["pending", "pending"], ["ready", "pending"],
]);

const fleetWorkerStatuses = new Map<string, PulseStatus>([
  ["running", "executing"], ["queued", "thinking"],
  ["pausing", "waiting"], ["paused", "waiting"],
  ["cancelling", "failed"], ["failed", "failed"], ["cancelled", "failed"],
  ["completed", "verified"], ["handed_off", "verified"],
]);

/** Walks a fleet tree and returns its agents in display order. */
export function flattenFleetAgents(tree?: readonly FleetAgent[]): FleetAgent[] {
  const flat: FleetAgent[] = [];
  const visit = (nodes: readonly FleetAgent[] | undefined) => {
    for (const agent of nodes ?? []) {
      flat.push(agent);
      if (agent.children.length) visit(agent.children);
    }
  };
  visit(tree);
  return flat;
}

/** Builds cockpit worker rows and fleet summary counts. */
export function projectFleetWorkers(tree?: readonly FleetAgent[]): {
  workers: NonNullable<MissionPulse["workers"]>;
  costUsd?: number;
  elapsedSeconds?: number;
} {
  const agents = flattenFleetAgents(tree);
  const workers = agents.map(agent => {
    const status: PulseStatus = agent.needs_approval
      ? "waiting"
      : fleetWorkerStatuses.get(agent.status) ?? "executing";
    const summary = [agent.current_tool, agent.model].filter(Boolean).join(" · ") || undefined;
    return { id: agent.agent_id, label: agent.role || agent.agent_id, summary, status };
  });
  let totalCost = 0;
  let hasCost = false;
  let maxElapsed = 0;
  let hasElapsed = false;
  for (const agent of agents) {
    if (Number.isFinite(agent.cost_usd) && agent.cost_usd > 0) {
      totalCost += agent.cost_usd;
      hasCost = true;
    }
    if (Number.isFinite(agent.elapsed_ms) && agent.elapsed_ms > 0) {
      maxElapsed = Math.max(maxElapsed, agent.elapsed_ms);
      hasElapsed = true;
    }
  }
  return {
    workers,
    costUsd: hasCost ? totalCost : undefined,
    elapsedSeconds: hasElapsed ? Math.floor(maxElapsed / 1000) : undefined,
  };
}

/** Builds a display plan from live Work and available execution data. */
export function projectPlan(options: {
  workflowRun?: WorkflowRun;
  phases?: readonly ExecPhase[];
  work?: Readonly<Record<string, unknown>>;
  comments?: ReadonlyMap<string, readonly string[]>;
}): PlanReport | undefined {
  const { workflowRun, phases = [], work, comments } = options;
  const notes = (id: string) => {
    const items = comments?.get(id);
    return items?.length ? items : undefined;
  };
  if (workflowRun?.nodes.length) {
    return {
      revision: workflowRun.graph_revision,
      steps: workflowRun.nodes.map((node, index) => ({
        id: node.id,
        label: node.id,
        status: workflowStepStatuses.get(node.status) ?? "pending",
        dependsOn: index > 0 ? [workflowRun.nodes[index - 1]!.id] : undefined,
        detail: workflowRun.node_id === node.id ? workflowRun.message ?? undefined : undefined,
        comments: notes(node.id),
      })),
    };
  }
  const workPlan = record(work?.plan);
  const workSteps = list(workPlan.steps ?? work?.plan_steps).flatMap((raw, index): PlanStep[] => {
    const item = record(raw);
    const id = string(item.id) ?? string(item.step_id) ?? `step-${index + 1}`;
    const label = string(item.label) ?? string(item.step) ?? string(item.title);
    if (!label) return [];
    const rawStatus = string(item.status)?.toLowerCase() ?? "";
    const status: PlanStatus = rawStatus === "completed" || rawStatus === "done" ? "done"
      : rawStatus === "in_progress" || rawStatus === "inprogress" || rawStatus === "active" || rawStatus === "running" ? "active"
      : rawStatus === "blocked" || rawStatus === "failed" ? "blocked"
      : rawStatus === "replanned" ? "replanned"
      : "pending";
    const dependsOn = textList(item.depends_on ?? item.dependsOn);
    const writeScope = textList(item.write_scope ?? item.writeScope);
    return [{
      id, label, status,
      worker: string(item.worker),
      detail: string(item.detail) ?? string(item.summary),
      criteria: string(item.criteria),
      dependsOn: dependsOn.length ? dependsOn : undefined,
      writeScope: writeScope.length ? writeScope : undefined,
      comments: notes(id),
    }];
  });
  if (workSteps.length) {
    return { revision: number(workPlan.revision) ?? number(work?.header_revision), steps: workSteps };
  }
  if (!phases.length) return undefined;
  return {
    steps: phases.map((phase, index) => {
      const id = phase.id ?? `stage-${index + 1}`;
      const failed = phase.events.some(event => event.status === "failed" || event.status === "cancelled");
      const status: PlanStatus = phase.active ? "active" : failed ? "blocked" : "done";
      const totalMs = phase.events.reduce((sum, event) => sum + (event.durationMs ?? 0), 0);
      const lastEvent = phase.events.at(-1);
      return {
        id,
        label: phase.title,
        status,
        worker: phase.workerId,
        elapsedSeconds: totalMs > 0 ? Math.round(totalMs / 1000) : undefined,
        detail: lastEvent?.summary ?? lastEvent?.target,
        comments: notes(id),
      };
    }),
  };
}
