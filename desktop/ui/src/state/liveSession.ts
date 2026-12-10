/** Owns the live conversation view and submits prompts and steering requests for the selected session. */

import { createMemo, createSignal } from "solid-js";
import { DaemonError } from "../api/kianaClient.ts";
import type { DaemonEvent, DaemonSessionEvent, DaemonSnapshot, KianaDaemonClient, SteerAnchor } from "../api/kianaClient.ts";
import { isChangedPath, workspaceFileChanges } from "../api/kianaWire.ts";
import type { ApprovalInput, ApprovalResult, PulseStatus } from "../cockpit/model.ts";
import type { ContextCommand } from "../cockpit/ContextXRayPanel.tsx";
import type { Translator } from "../i18n/index.ts";
import { list, number, projectApproval, projectCell, projectDecision, projectExecution, projectMessages, record, string } from "./liveProjection.ts";
import type { ApprovalReview, ChatMessage } from "./liveProjection.ts";

/** Direct agent conversation or Work-oriented interaction. */
export type ChatMode = "agent" | "work";

type SessionMessages = { items: unknown[]; next_cursor: string | null; as_of_seq: number };

function requestKey() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, "0")).join("");
}

/** Creates reactive conversation state and actions for session events and messages. */
export function createLiveSession(
  client: KianaDaemonClient, translate: Translator, ready: () => boolean, workId: () => string | undefined,
) {
  const [snapshot, setSnapshot] = createSignal<DaemonSnapshot>();
  const [status, setStatus] = createSignal<PulseStatus>("idle");
  const [draft, setDraft] = createSignal("");
  const [error, setError] = createSignal<string>();
  const [needsModel, setNeedsModel] = createSignal(false);
  const [sending, setSending] = createSignal(false);
  const [history, setHistory] = createSignal<readonly ChatMessage[]>([]);
  const [provisional, setProvisional] = createSignal<ChatMessage>();
  const [streaming, setStreaming] = createSignal<ChatMessage>();
  const [cells, setCells] = createSignal(new Map<string, NonNullable<ReturnType<typeof projectCell>>>());
  const [activeRun, setActiveRun] = createSignal<string>();
  const [runStartedAt, setRunStartedAt] = createSignal<number>();
  const [lastRunElapsedSeconds, setLastRunElapsedSeconds] = createSignal<number>();
  const [decisions, setDecisions] = createSignal(new Map<string, NonNullable<ReturnType<typeof projectDecision>>>());
  const [planComments, setPlanComments] = createSignal<ReadonlyMap<string, readonly string[]>>(new Map());
  const [fileChanges, setFileChanges] = createSignal<ReadonlyMap<string, number>>(new Map());
  const [reviews, setReviews] = createSignal(new Map<string, ApprovalReview>());
  const [mode, setMode] = createSignal<ChatMode>("agent");
  const [effort, setEffort] = createSignal<{ requested?: string; effective?: string }>({});
  const work = createMemo(() => list(snapshot()?.work_views).map(record));
  const sessionId = () => snapshot()?.session_id;
  let historyVersion = 0;
  let snapshotVersion = 0;
  let spaceId: string | undefined;
  let lastSent: { sessionId: string; text: string } | undefined;
  let focusEpoch = 0;
  let ownedFocus: { work_uid: string; lease_expires_at_ms: number; focus_epoch: number } | undefined;
  const approvalRequests = new Map<string, { sequence?: number }>();
  const approvalTitles = new Map<string, string>();
  const pendingApprovals = new Set<string>();
  const assistantParts = new Map<number, string>();

  function rpc<T = unknown>(method: string, params: Readonly<Record<string, unknown>>): Promise<T> {
    return client.rpc<T>(method, spaceId ? { ...params, space_id: spaceId } : params);
  }

  async function refreshMessages(id: string, replaceProvisional = false) {
    const generation = ++historyVersion;
    const previousStreaming = streaming();
    const previousProvisional = provisional();
    try {
      const entries: unknown[] = [];
      let page: SessionMessages | undefined;
      do {
        page = await rpc<SessionMessages>("sessions.messages", {
          session_id: id, limit: 100,
          ...(page?.next_cursor ? { cursor: page.next_cursor, as_of_seq: page.as_of_seq } : {}),
        });
        if (generation !== historyVersion || sessionId() !== id) return;
        entries.push(...page.items);
      } while (page.next_cursor);
      const messages = projectMessages(entries, id);
      setHistory(current => [...current.filter(message => message.sessionId !== id), ...messages]);
      if (replaceProvisional) {
        if (streaming() === previousStreaming) setStreaming(undefined);
        if (provisional() === previousProvisional) setProvisional(undefined);
      } else {
        const last = messages.at(-1);
        if (last?.role === "assistant" && last.text === streaming()?.text) setStreaming(undefined);
        const pending = provisional();
        if (pending?.sessionId === id && messages.findLast(message => message.role === "user")?.text === pending.text) setProvisional(undefined);
      }
    } catch {
      // Keep prior history and streaming text when a session read is interrupted.
    }
  }

  async function refreshApproval(id: string, sequence?: number) {
    const session = sessionId();
    const known = reviews().get(id)?.card.decisionSeq ?? -1;
    const inFlight = approvalRequests.get(id)?.sequence ?? -1;
    if (sequence !== undefined && sequence <= Math.max(known, inFlight)) return;
    const request = { sequence };
    approvalRequests.set(id, request);
    try {
      const detail = await rpc("detail.read", { id, kind: "approval" });
      if (approvalRequests.get(id) !== request || sessionId() !== session) return;
      const review = projectApproval(detail, approvalTitles.get(id) ?? translate("ide.live.approval"));
      if (review) {
        const pending = review.card.status === "pending";
        if (pending || reviews().has(id)) setReviews(current => new Map(current).set(id, review));
        if (pending) pendingApprovals.add(id);
        else pendingApprovals.delete(id);
        updateApprovalStatus();
      }
    } catch {
      // An outstanding request can be re-read on the next snapshot.
    } finally {
      if (approvalRequests.get(id) === request) approvalRequests.delete(id);
    }
  }

  function updateApprovalStatus() {
    if (pendingApprovals.size) setStatus("waiting");
    else setStatus(current => current === "waiting" ? (activeRun() ? "executing" : "idle") : current);
  }

  function approvalNotice(fields: Record<string, unknown>, sequence: number | undefined) {
    const id = string(fields.approval_id);
    if (!id) return;
    const title = string(fields.tool_name);
    if (title) approvalTitles.set(id, title);
    void refreshApproval(id, sequence);
  }

  function acceptSnapshot(next: DaemonSnapshot, resuming: boolean, selectedSpace?: string, resnapshot = false) {
    const previous = sessionId();
    const id = next.session_id;
    const switched = spaceId !== selectedSpace;
    spaceId = selectedSpace;
    if (resnapshot || (previous && (previous !== id || switched))) {
      ++snapshotVersion;
      if (!resnapshot) setHistory(current => [...current, ...[provisional(), streaming()].filter((item): item is ChatMessage => Boolean(item))]);
      setProvisional(undefined);
      setStreaming(undefined);
      if (!switched || resnapshot) {
        setCells(new Map());
        setDecisions(new Map());
        setPlanComments(new Map());
        setFileChanges(new Map());
      }
      setActiveRun(undefined);
      setRunStartedAt(undefined);
      setLastRunElapsedSeconds(undefined);
      setReviews(new Map());
      approvalTitles.clear();
      approvalRequests.clear();
      assistantParts.clear();
      setEffort({});
      setStatus("idle");
      lastSent = undefined;
      focusEpoch = 0;
      ownedFocus = undefined;
    }
    setSnapshot(next);
    focusEpoch = number(record(next.focus).focus_epoch) ?? focusEpoch;
    const pending = new Set(list(next.approvals).flatMap(value => {
      const id = string(record(record(value).binding).approval_id);
      return id ? [id] : [];
    }));
    pendingApprovals.clear();
    for (const id of pending) pendingApprovals.add(id);
    updateApprovalStatus();
    setReviews(current => new Map([...current].map(([id, review]) => [id, !pending.has(id) && review.card.status === "pending"
      ? { ...review, card: { ...review.card, status: "decided", actions: [] } } : review])));
    for (const id of pending) void refreshApproval(id);
    if (resuming || previous !== id || resnapshot) void refreshMessages(id, resnapshot);
  }

  async function refreshSnapshot() {
    const generation = ++snapshotVersion;
    const session = sessionId();
    const targetSpace = spaceId;
    try {
      const next = await client.snapshot(targetSpace);
      if (generation === snapshotVersion && targetSpace === spaceId && sessionId() === session && next.session_id === session) {
        acceptSnapshot(next, false, targetSpace);
      }
    } catch {
      // The stream reconnect path also refreshes the snapshot.
    }
  }

  function onEvent(event: DaemonEvent) {
    const fields = record(event);
    if ((event.type === "approval.requested" || event.type === "approval.decided")
      && sessionId() && fields.session_id === sessionId()) {
      const id = string(fields.approval_id);
      const deadline = number(fields.deadline_at_ms) ?? 0;
      if (id && (event.type === "approval.requested" ? deadline > Date.now()
        : pendingApprovals.has(id) || reviews().has(id) || approvalRequests.has(id))) {
        approvalNotice(fields, number(fields.decision_seq));
      }
    }
    if (event.type === "cockpit.exec_cell") {
      const cell = projectCell(fields);
      if (cell) {
        setCells(current => new Map(current).set(cell.id, cell));
        if (fields.category === "write" && cell.status !== "running") {
          setFileChanges(current => new Map(current).set(cell.space, (current.get(cell.space) ?? 0) + 1));
        }
      }
    }
    if (event.type === "cockpit.decision") {
      const decision = projectDecision(fields, translate("ide.live.decision"));
      if (decision) setDecisions(current => new Map(current).set(decision.id, { ...decision, steering: current.get(decision.id)?.steering }));
    }
    if (event.type === "model.effort_applied") {
      const requested = string(fields.requested);
      const effective = string(fields.effective);
      if (requested || effective) setEffort({ requested, effective });
    }
    const changes = workspaceFileChanges(event);
    if (changes) {
      const space = changes.spaceId;
      setFileChanges(current => new Map(current).set(space, (current.get(space) ?? 0) + 1));
      setDecisions(current => new Map([...current].map(([id, decision]) => {
        const evidence = decision.evidence?.map(ref => (!decision.space || decision.space === space) && isChangedPath(changes, ref.path)
          ? { ...ref, stale: true } : ref);
        return [id, evidence?.some(ref => ref.stale) ? { ...decision, stale: true, evidence } : decision];
      })));
    }
  }

  function onSessionEvent(event: DaemonSessionEvent) {
    const payload = record(event.payload);
    const id = sessionId();
    if (!id || (payload.session_id && payload.session_id !== id)) return;
    switch (event.type) {
      case "run.accepted":
        setActiveRun(string(payload.turn_id));
        setRunStartedAt(Date.now());
        setLastRunElapsedSeconds(undefined);
        setStatus("thinking");
        break;
      case "run.started":
        if (!runStartedAt()) setRunStartedAt(Date.now());
        setStatus("thinking");
        break;
      case "tool.started":
        if (!runStartedAt()) setRunStartedAt(Date.now());
        setStatus("executing");
        break;
      case "run.settled": {
        const started = runStartedAt();
        if (started !== undefined) setLastRunElapsedSeconds(Math.max(0, Math.floor((Date.now() - started) / 1000)));
        setRunStartedAt(undefined);
        setActiveRun(undefined);
        setStatus(current => current === "failed" ? current : "idle");
        lastSent = undefined;
        void refreshMessages(id, true);
        break;
      }
      case "run.failed": {
        const started = runStartedAt();
        if (started !== undefined) setLastRunElapsedSeconds(Math.max(0, Math.floor((Date.now() - started) / 1000)));
        setRunStartedAt(undefined);
        setActiveRun(undefined);
        setStatus("failed");
        const code = record(payload.error).code;
        const configure = code === "no_model_selected" || code === "authentication_failed";
        setNeedsModel(configure);
        setError(configure ? "ide.live.model_required" : "ide.live.run_failed");
        if (lastSent?.sessionId === id && !draft()) setDraft(lastSent.text);
        break;
      }
      case "message.started":
        if (payload.role === "assistant") assistantParts.clear();
        break;
      case "message.delta":
        if (payload.role === "assistant" && payload.update === "text_delta" && typeof payload.delta === "string") {
          const part = number(payload.content_index) ?? 0;
          assistantParts.set(part, (assistantParts.get(part) ?? "") + payload.delta);
          setStreaming({ id: `live-${id}`, sessionId: id, role: "assistant", streaming: true,
            text: [...assistantParts].sort(([a], [b]) => a - b).map(([, value]) => value).join("\n\n") });
        }
        break;
      case "attention": {
        if (payload.kind === "permission_requested" || payload.kind === "permission_decided") {
          approvalNotice(payload, payload.kind === "permission_requested" ? 0 : 1);
        }
        break;
      }
      case "approval.decided":
      case "approval.expired": {
        approvalNotice(payload, number(payload.decision_seq));
        break;
      }
      case "session.thinking_level_changed":
        setEffort({ requested: string(payload.requested) ?? string(payload.level), effective: string(payload.effective) });
        break;
      case "foreground.delta":
        void refreshSnapshot();
        break;
      default:
        if (event.work_uid) void refreshSnapshot();
    }
  }

  async function submit() {
    const id = sessionId();
    const text = draft().trim();
    if (!id || !text || !ready() || sending()) return;
    setSending(true);
    setError(undefined);
    setNeedsModel(false);
    lastSent = { sessionId: id, text };
    try {
      const selected = mode() === "work" ? workId() : undefined;
      if (mode() === "work" && !selected) { setError("ide.live.select_work"); return; }
      const expectedFocusEpoch = await promptFocus(selected);
      const accepted = await rpc<{ turn_id: string }>("session.prompt", {
        session_id: id, text, attachments: [], expected_focus_epoch: expectedFocusEpoch, idempotency_key: requestKey(),
      });
      if (sessionId() !== id) return;
      if (status() !== "failed" && lastSent?.sessionId === id) {
        setProvisional({ id: accepted.turn_id, sessionId: id, role: "user", text });
        if (draft().trim() === text) setDraft("");
      } else if (!lastSent && status() === "idle" && draft().trim() === text) {
        setDraft("");
      }
    } catch (problem) {
      if (problem instanceof DaemonError && problem.code === "E_CONFLICT" && problem.details.reason === "focus_epoch_mismatch") {
        ownedFocus = undefined;
        focusEpoch = number(record(problem.details.current).focus_epoch) ?? focusEpoch;
        setError("ide.live.focus_required");
        void refreshSnapshot();
      } else {
        setError("ide.live.send_failed");
      }
    } finally {
      setSending(false);
    }
  }

  async function releaseFocus() {
    const lease = ownedFocus;
    if (!lease) return;
    if (lease.lease_expires_at_ms > Date.now()) {
      const released = await rpc<{ focus_epoch: number }>("focus.release", {
        expected_focus_epoch: lease.focus_epoch, idempotency_key: requestKey(),
      });
      if (ownedFocus === lease) focusEpoch = released.focus_epoch;
    }
    if (ownedFocus === lease) ownedFocus = undefined;
  }

  async function promptFocus(selected?: string) {
    if (!selected) {
      await releaseFocus();
      return 0;
    }
    if (ownedFocus?.work_uid !== selected || ownedFocus.lease_expires_at_ms <= Date.now()) {
      const targetSpace = spaceId;
      const id = sessionId();
      const acquired = await rpc<NonNullable<typeof ownedFocus>>("focus.use", {
        work_uid: selected, expected_focus_epoch: focusEpoch,
      });
      if (targetSpace !== spaceId || id !== sessionId()) throw new Error(translate("ide.live.session_unavailable"));
      ownedFocus = acquired;
      focusEpoch = ownedFocus.focus_epoch;
    }
    return ownedFocus.focus_epoch;
  }

  async function sendContextCommand(command: ContextCommand) {
    const id = sessionId();
    const targetSpace = spaceId;
    if (!id || !ready()) throw new Error(translate("ide.live.session_unavailable"));
    const selected = mode() === "work" ? workId() : undefined;
    if (mode() === "work" && !selected) throw new Error(translate("ide.live.select_work"));
    const expectedFocusEpoch = await promptFocus(selected);
    if (targetSpace !== spaceId || id !== sessionId()) throw new Error(translate("ide.live.session_unavailable"));
    const request = { session_id: id, expected_focus_epoch: expectedFocusEpoch, idempotency_key: requestKey() };
    if (command === "/handoff") return (await client.handoffSession(targetSpace, { ...request, work_uid: selected })).handoff;
    return client.compactSession(targetSpace, request);
  }

  async function interrupt() {
    const id = sessionId();
    if (!id || !ready()) throw new Error(translate("ide.live.session_unavailable"));
    return rpc("session.interrupt", { session_id: id, idempotency_key: requestKey() });
  }

  async function steerMany(text: string, anchors: readonly SteerAnchor[]) {
    const id = sessionId();
    if (!id || !ready()) throw new Error(translate("ide.live.session_unavailable"));
    await rpc("steer", { session_id: id, text, anchors });
    if (sessionId() !== id) return;
    const decisionIds = new Set(anchors.flatMap(anchor => anchor.kind === "decision" ? [anchor.decision_id] : []));
    if (decisionIds.size) {
      setDecisions(current => {
        const next = new Map(current);
        for (const decisionId of decisionIds) {
          const decision = current.get(decisionId);
          if (decision) next.set(decisionId, { ...decision, steering: [...decision.steering ?? [], text] });
        }
        return next;
      });
    }
    const stepIds = new Set(anchors.flatMap(anchor => anchor.kind === "plan_step" ? [anchor.step_id] : []));
    if (stepIds.size) {
      setPlanComments(current => {
        const next = new Map(current);
        for (const stepId of stepIds) {
          next.set(stepId, [...(current.get(stepId) ?? []), text]);
        }
        return next;
      });
    }
  }

  const steer = (text: string, anchor: SteerAnchor) => steerMany(text, [anchor]);

  async function decide(input: ApprovalInput): Promise<ApprovalResult> {
    const review = reviews().get(input.id);
    if (!review || !ready() || review.card.decisionSeq !== input.decisionSeq) return "conflict";
    try {
      const decision = input.choice === "allow_always" ? "allow_always"
        : input.choice === "approve" ? "allow_once" : "deny";
      const scope = input.choice === "allow_always" ? (review.grantScope ?? review.scope)
        : input.choice === "approve" ? review.scope : undefined;
      await rpc("approval.decide", {
        approval_id: input.id, decision_seq: input.decisionSeq, decision,
        ...(scope ? { scope } : {}),
        ...(input.reason ? { reason: input.reason } : {}), idempotency_key: requestKey(),
      });
      void refreshApproval(input.id);
      return "applied";
    } catch (problem) {
      if (!(problem instanceof DaemonError) || problem.code !== "E_CONFLICT") throw problem;
      void refreshApproval(input.id);
      return "conflict";
    }
  }

  function clearModelRequired(nextEffort?: { requested?: string; effective?: string }) {
    setNeedsModel(false);
    if (error() === "ide.live.model_required") setError(undefined);
    if (status() === "failed") setStatus("idle");
    if (nextEffort && (nextEffort.requested || nextEffort.effective)) setEffort(nextEffort);
  }

  return { acceptSnapshot, refreshSnapshot, onEvent, onSessionEvent, sessionId, draft, setDraft, error, setError, needsModel, clearModelRequired, sending, submit, sendContextCommand, interrupt, steer, steerMany, decide,
    status, activeRun, runStartedAt, lastRunElapsedSeconds, work, mode, setMode, releaseFocus, effort, setEffort, reviews, decisions, planComments, fileChanges,
    execution: (space: string | undefined) => projectExecution(cells().values(), space),
    runStages: (space: string | undefined) => {
      const run = activeRun();
      return run ? projectExecution(cells().values(), space, run) : [];
    },
    messages: () => [...history(), provisional(), streaming()].filter((item): item is ChatMessage => Boolean(item) && item?.sessionId === sessionId()) };
}
