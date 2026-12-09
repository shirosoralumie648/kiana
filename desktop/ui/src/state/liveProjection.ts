/** Projects daemon events into conversation, execution, and approval display state. */

import type { ApprovalChoice, DecisionRecord, ExecEvent, ExecPhase, InlineApproval, PulseStatus } from "../cockpit/model.ts";

type Fields = Record<string, unknown>;

/** Narrows an object to fields and falls back to an empty record. */
export const record = (value: unknown): Fields => value && typeof value === "object" && !Array.isArray(value) ? value as Fields : {};
/** Returns array values or an empty list for other inputs. */
export const list = (value: unknown): unknown[] => Array.isArray(value) ? value : [];
/** Returns a string value or undefined. */
export const string = (value: unknown) => typeof value === "string" ? value : undefined;
/** Returns a finite number or undefined. */
export const number = (value: unknown) => typeof value === "number" && Number.isFinite(value) ? value : undefined;

const toolKinds: Record<string, ExecEvent["kind"]> = {
  explore: "inspect", read: "read", search: "search", write: "write", exec: "side-effect",
  verify: "side-effect", approval: "side-effect",
};

interface Cell {
  id: string;
  phase: string;
  title: string;
  space: string;
  run?: string;
  status?: string;
  items: ExecEvent[];
}

/** Converts a daemon execution event into a display cell when applicable. */
export function projectCell(event: Fields): Cell | undefined {
  const id = string(event.cell_id);
  const phase = string(event.phase_id);
  const title = string(event.phase_title);
  const space = string(event.space_id);
  const status = string(event.status);
  if (!id || !phase || !title || !space) return;
  const kind = toolKinds[string(event.category) ?? ""] ?? "side-effect";
  const items = list(event.items).flatMap((raw, index) => {
    const item = record(raw);
    const tool = string(item.tool);
    return tool ? [{ id: `${id}:${index}`, kind: tool === "ls" ? "inspect" as const : kind, tool, target: string(item.target) ?? string(event.current_target),
      status: string(item.status) ?? status, summary: string(item.summary), durationMs: number(item.ms), exitCode: number(item.exit_code) }] : [];
  });
  return { id: `${phase}:${id}`, phase, title, space, run: string(event.run_id), status, items };
}

/** Builds execution phases from cells for the current space and optional run. */
export function projectExecution(cells: Iterable<Cell>, space: string | undefined, run?: string): ExecPhase[] {
  const phases = new Map<string, { id: string; title: string; active: boolean; events: ExecEvent[] }>();
  for (const cell of cells) {
    if (cell.space !== space || run !== undefined && cell.run !== run) continue;
    let phase = phases.get(cell.phase);
    if (!phase) {
      phase = { id: cell.phase, title: cell.title, active: false, events: [] };
      phases.set(cell.phase, phase);
    }
    phase.active ||= cell.status === "running";
    phase.events.push(...cell.items);
  }
  return [...phases.values()];
}

type LiveDecision = DecisionRecord & { space?: string };

/** Converts a daemon approval event into a visible decision when recognized. */
export function projectDecision(event: Fields, title: string): LiveDecision | undefined {
  const id = string(event.decision_id);
  const conclusion = string(event.summary);
  if (!id || !conclusion) return;
  const evidence = list(event.evidence_refs).flatMap(raw => {
    const ref = record(raw);
    const path = string(ref.path);
    const line = number(ref.start_line);
    return path && line && line > 0 ? [{ path, line, stale: ref.stale === true }] : [];
  });
  const pivot = record(event.pivot);
  const attempt = number(pivot.attempt);
  const summary = string(pivot.previous_failed_because);
  return { id, title, conclusion, evidence, space: string(event.space_id), stale: event.stale === true || evidence.some(ref => ref.stale),
    alternative: list(event.rejected_alternatives).filter((value): value is string => typeof value === "string").join("\n") || undefined,
    pivot: attempt && summary ? { attempt, summary } : undefined,
    steerable: event.steerable === true };
}

/** Approval details and related display information. */
export interface ApprovalReview {
  card: InlineApproval;
  scope?: Fields;
  grantScope?: Fields;
}

const MAX_ARGS_PREVIEW = 2000;

function formatArgsPreview(value: unknown): string | undefined {
  if (value === undefined) return undefined;
  try {
    const serialized = JSON.stringify(value, null, 2);
    if (!serialized) return undefined;
    return serialized.length > MAX_ARGS_PREVIEW ? `${serialized.slice(0, MAX_ARGS_PREVIEW)}…` : serialized;
  } catch {
    return undefined;
  }
}

/** Projects an approval record when it contains the required fields. */
export function projectApproval(raw: unknown, title: string): ApprovalReview | undefined {
  const data = record(record(record(raw).view).data);
  const id = string(data.approval_id) ?? string(record(data.binding).approval_id);
  const decisionSeq = number(data.decision_seq);
  if (!id || decisionSeq === undefined) return;
  const actions = list(data.actions).flatMap<ApprovalChoice>(action =>
    action === "allow_once" ? ["approve"]
    : action === "allow_always" ? ["allow_always"]
    : action === "deny" ? ["deny"] : []);
  // The host only includes args when its full, sanitized preview equals the submitted arguments.
  const canAllow = actions.includes("approve") || actions.includes("allow_always");
  const safeArgs = canAllow && record(data.payload).truncated === false && "args" in data && data.args !== undefined
    ? data.args : undefined;
  const args = record(safeArgs);
  const command = string(args.command) ?? string(args.cmd);
  const paths = [args.path, args.file_path, ...list(args.paths)].filter((path): path is string => typeof path === "string");
  const displayCommand = command || (paths.length ? paths.join(", ") : undefined);
  const displayArgs = !displayCommand && safeArgs !== undefined ? formatArgsPreview(safeArgs) : undefined;
  const risk = data.risk === "low" || data.risk === "medium" || data.risk === "high" || data.risk === "critical" ? data.risk : "unknown";
  const scope = Object.keys(record(data.decision_scope)).length ? record(data.decision_scope) : undefined;
  const grantScope = Object.keys(record(data.grant_preview)).length ? record(data.grant_preview) : undefined;
  return {
    card: {
      id, title, status: data.status === "Pending" ? "pending" : "decided", decisionSeq, risk,
      displayCommand, displayArgs, displayPaths: paths,
      expiresAtMs: number(data.deadline_at_ms), actions,
    },
    scope,
    grantScope,
  };
}

/** Conversation message prepared for the workbench. */
export interface ChatMessage {
  id: string;
  sessionId: string;
  role: "user" | "assistant";
  text: string;
  timestamp?: number;
  streaming?: boolean;
}

/** Converts daemon conversation entries into renderable messages for one session. */
export function projectMessages(entries: unknown, sessionId: string): ChatMessage[] {
  return list(entries).flatMap(raw => {
    const entry = record(raw);
    const message = record(entry.message);
    const id = string(entry.entry_id);
    const role = message.role;
    if (!id || (role !== "user" && role !== "assistant")) return [];
    const text = string(message.content) ?? list(message.content).flatMap(value => {
      const block = record(value);
      return block.type === "text" && typeof block.text === "string" ? [block.text] : [];
    }).join("\n\n");
    return text.trim() ? [{ id, sessionId, role, text, timestamp: number(entry.timestamp_ms) }] : [];
  });
}

/** Maps a Work view to the status used by the workbench. */
export function workPulse(view: Fields): PulseStatus {
  const run = record(view.run_terminal);
  const verdict = record(view.acceptance).verdict;
  if (verdict === "Passed") return "verified";
  if (verdict === "Failed" || verdict === "SpecTestConflict" || ["Failed", "TimedOut"].includes(String(run.terminal))) return "failed";
  if (view.lifecycle === "AwaitingApproval") return "waiting";
  if (run.state === "Running") return "executing";
  return "idle";
}
