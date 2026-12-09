export type CockpitAvailability = "ready" | "loading" | "error" | "offline";
export type PulseStatus = "idle" | "thinking" | "executing" | "verifying" | "waiting" | "verified" | "failed";

export interface MissionPulse {
  goal: string;
  step?: { current: number; total: number; label: string };
  status: PulseStatus;
  detail?: string;
  sequence?: number;
  elapsedSeconds?: number;
  workers?: readonly { id: string; label: string; summary?: string; status: PulseStatus }[];
  budget?: { usedTokens: number; limitTokens: number; cachePercent?: number; estimatedUsd?: number };
  spend?: { usedUsd: number; limitUsd?: number };
}

export type PlanStatus = "done" | "active" | "pending" | "blocked" | "replanned";
export interface PlanStep {
  id: string;
  label: string;
  status: PlanStatus;
  dependsOn?: readonly string[];
  worker?: string;
  writeScope?: readonly string[];
  criteria?: string;
  detail?: string;
  elapsedSeconds?: number;
  comments?: readonly string[];
}

export interface PlanReport {
  revision?: number;
  steps: readonly PlanStep[];
  revisions?: readonly { revision: number; summary: string }[];
}

export interface FileReference { path: string; line: number; stale?: boolean }

export interface ExecEvent {
  id: string;
  kind: "read" | "search" | "inspect" | "write" | "side-effect";
  tool: string;
  target?: string;
  summary?: string;
  durationMs?: number;
  status?: string;
  exitCode?: number;
  changes?: { added: number; removed: number };
}

export interface ExecPhase {
  id?: string;
  title: string;
  workerId?: string;
  active?: boolean;
  events: readonly ExecEvent[];
}

export type ExecRow = { kind: "explore"; events: readonly ExecEvent[] } | { kind: "effect"; event: ExecEvent };

export function groupExecEvents(events: readonly ExecEvent[]): ExecRow[] {
  const groups: ExecRow[] = [];
  let exploration: ExecEvent[] | undefined;
  for (const event of events) {
    if (event.kind === "write" || event.kind === "side-effect") {
      groups.push({ kind: "effect", event });
      exploration = undefined;
    } else {
      if (!exploration) {
        exploration = [];
        groups.push({ kind: "explore", events: exploration });
      }
      exploration.push(event);
    }
  }
  return groups;
}

export interface DecisionRecord {
  id: string;
  title: string;
  conclusion: string;
  alternative?: string;
  evidence?: readonly FileReference[];
  pivot?: { attempt: number; summary: string };
  steering?: readonly string[];
  steerable?: boolean;
  stale?: boolean;
}

/** Contains only a server-approved display preview. Raw tool arguments never belong in this model. */
export interface InlineApproval {
  id: string;
  title: string;
  displayCommand?: string;
  displayArgs?: string;
  displayPaths: readonly string[];
  risk: "low" | "medium" | "high" | "critical" | "unknown";
  status: "pending" | "decided" | "conflict";
  decisionSeq: number;
  expiresAtMs?: number;
  actions: readonly ApprovalChoice[];
}

export type ApprovalChoice = "approve" | "allow_always" | "deny";
export interface ApprovalInput {
  id: string;
  decisionSeq: number;
  choice: ApprovalChoice;
  reason?: string;
}
export type ApprovalResult = "applied" | "conflict";

export function canDecide(approval: InlineApproval, choice: ApprovalChoice, now: number): boolean {
  return approval.status === "pending"
    && approval.id.length > 0
    && Number.isSafeInteger(approval.decisionSeq) && approval.decisionSeq >= 0
    && Number.isFinite(approval.expiresAtMs) && approval.expiresAtMs! > now
    && approval.actions.includes(choice)
    && (choice === "deny" || Boolean(approval.displayCommand?.trim() || approval.displayArgs?.trim()));
}

export type RunProgress = "pending" | "running" | "done" | "failed" | "cancelled" | "interrupted" | "timedOut";
export type ReceiptProgress = "pending" | "submitted" | "partial" | "failed" | "cancelled" | "interrupted";
export type VerificationProgress = "unverified" | "running" | "passed" | "failed" | "specTestConflict" | "unverifiable";
export type SettlementProgress = "open" | "accepted" | "rejected" | "userAcceptedUnverified";
export interface VerificationEvidence {
  id: string;
  command: string;
  exitCode?: number;
  durationMs?: number;
  detail?: string;
  reference?: FileReference;
}

export interface AcceptanceState {
  run?: RunProgress;
  receipt?: ReceiptProgress;
  verification?: VerificationProgress;
  settlement?: SettlementProgress;
  submissionSeq?: number;
  verificationSubmissionSeq?: number;
  summary?: string;
  evidence?: readonly VerificationEvidence[];
}

export function currentAcceptance(data: AcceptanceState) {
  const currentEvidence = data.verificationSubmissionSeq === undefined
    || data.submissionSeq === data.verificationSubmissionSeq;
  const verification = currentEvidence ? data.verification ?? "unverified" : "unverified";
  const settlement = data.settlement === "accepted" && verification !== "passed"
    ? "open" : data.settlement ?? "open";
  return { verification, settlement, currentEvidence };
}

export const CONTEXT_BUCKETS = ["rules", "plan", "memory", "files", "history"] as const;
export type ContextBucket = typeof CONTEXT_BUCKETS[number];
export type PromptLayer = 1 | 2 | 3 | 4 | 5 | 6 | 7;
export type PromptLayerName = "mode" | "truth" | "tools" | "role" | "project" | "skills" | "workspace";
export interface ContextReport {
  limitTokens?: number;
  buckets?: Partial<Record<ContextBucket, number>>;
  prompt?: readonly { id: PromptLayer; name: PromptLayerName; tokens: number; summary?: string }[];
  memories?: readonly { id: string; label: string; scope?: string; confidence?: number; stale?: boolean; excluded?: boolean }[];
  files?: readonly { path: string; version?: string; stale?: boolean; pinned?: boolean }[];
}

export interface CockpitData {
  mission?: MissionPulse;
  plan?: PlanReport;
  execution?: readonly ExecPhase[];
  decisions?: readonly DecisionRecord[];
  approval?: InlineApproval;
  acceptance?: AcceptanceState;
  context?: ContextReport;
}
