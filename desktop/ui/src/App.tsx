import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { DesktopApiClient, V1_WORK_COMMANDS } from "./api/client.ts";
import type { DesktopBridge, DesktopPayload, DesktopResult } from "./api/client.ts";
import { createWorkbenchStore } from "./state/store.ts";
import { createTranslator, resolveLocale } from "./i18n/index.ts";
import type { MessageKey } from "./i18n/index.ts";
import { VNodeView } from "./components/VNodeView.tsx";
import type { HandleAction } from "./components/VNodeView.tsx";
import { WorkListRoute } from "./routes/WorkListRoute.tsx";
import { WorkbenchRoute } from "./routes/WorkbenchRoute.tsx";
import { InboxRoute } from "./routes/InboxRoute.tsx";
import { ApprovalsRoute } from "./routes/ApprovalsRoute.tsx";
import { SettingsRoute } from "./routes/SettingsRoute.tsx";
import { ANNOUNCEMENT_WINDOW_MS, classifyViewport, LiveAnnouncer, routeKey } from "./viewmodels/a11y_keys.ts";
import type { AnnouncementKind } from "./viewmodels/a11y_keys.ts";
import { buildFailureCard, buildUiError, resolveRoute, workHref } from "./viewmodels/routes.ts";
import type { ConnectionStatus, FailureState, UiError, WorkbenchInput, WorkObject } from "./viewmodels/routes.ts";
import type { ApprovalInput, FourLayers } from "./viewmodels/objects.ts";
import { LENS_TABS, node } from "./viewmodels/types.ts";
import type { Json, LayoutMode, Translator, VNode } from "./viewmodels/types.ts";

type Store = ReturnType<typeof createWorkbenchStore>;
type State = ReturnType<Store["getState"]>;
type WorkView = NonNullable<State["works"][string]>["view"];

export interface AppProps {
  store?: Store;
  bridge?: DesktopBridge;
  locale?: string;
  lastFocusedWorkUid?: string;
  serverClockOffsetMs?: number;
  workDetails?: Readonly<Record<string, Partial<Pick<WorkbenchInput, "timeline" | "lens_objects" | "return_view" | "messages">>>>;
  approvalDetails?: Readonly<Record<string, ApprovalInput>>;
  submitPrompt?: (payload: Readonly<Record<string, Json>>) => Promise<void>;
  createWork?: () => Promise<void>;
}

function layers(view: WorkView): FourLayers {
  return {
    run_terminal: view.run_terminal.terminal,
    receipt_status: view.last_receipt_status,
    verdict: view.acceptance.verdict,
    gate_outcome: view.acceptance.gate_outcome,
    lifecycle: view.lifecycle,
    settlement: ["Accepted", "Rejected", "UserAcceptedUnverified"].includes(view.lifecycle) ? view.lifecycle : undefined,
    source_version: view.header_revision,
    as_of_seq: view.as_of_seq,
  };
}

function currentPath() {
  return window.location.pathname + window.location.search + window.location.hash;
}

function initialLiveRegions() {
  return node("div", { class: "live-announcer" },
    node("div", { "aria-live": "assertive", "aria-atomic": "true" }),
    node("div", { "aria-live": "polite", "aria-atomic": "true" }));
}

function commandError(error: unknown): UiError {
  if (error && typeof error === "object" && "state" in error && typeof error.state === "string"
    && "reason" in error && typeof error.reason === "string" && "message_key" in error && typeof error.message_key === "string"
    && "message_args" in error && Array.isArray(error.message_args)) return error as UiError;
  if (error && typeof error === "object" && "code" in error && typeof error.code === "string") {
    const args = "message_args" in error && Array.isArray(error.message_args) ? error.message_args : [];
    return {
      state: "error", reason: error.code,
      message_key: "message_key" in error && typeof error.message_key === "string" ? error.message_key : "The request failed",
      message_args: args.filter(value => value === null || ["string", "number", "boolean"].includes(typeof value)),
      trace_id: "trace_id" in error && typeof error.trace_id === "string" ? error.trace_id : undefined,
    };
  }
  return { state: "error", reason: "command_failed", message_key: "The request failed", message_args: [] };
}

export function App({
  store: providedStore, bridge, locale, lastFocusedWorkUid, serverClockOffsetMs = 0, workDetails, approvalDetails, submitPrompt, createWork,
}: AppProps) {
  const [localStore] = useState(createWorkbenchStore);
  const store = providedStore ?? localStore;
  const state = useSyncExternalStore(store.subscribe, store.getState);
  const api = useMemo(() => bridge && new DesktopApiClient({
    invoke(command, payload) {
      if (command === "approval_decide" && payload.decision === "allow_always") {
        const id = typeof payload.approval_id === "string" ? payload.approval_id : "";
        const detail = approvalDetails?.[id];
        const scope = payload.scope === "session" || payload.scope === "local" || payload.scope === "project"
          ? detail?.grant_scopes?.[payload.scope] : undefined;
        const current = store.getState().approvals.find(item => item.binding.approval_id === id);
        if (!scope || !current || detail?.binding.request_digest !== current.binding.request_digest
          || payload.decision_seq !== current.decision_seq || scope.expires_at_ms <= Date.now() + serverClockOffsetMs) {
          throw { state: "error", reason: "grant_preview_unavailable", message_key: "error.approval_scope_required", message_args: [] };
        }
        return bridge.invoke(command, { ...payload, scope });
      }
      return bridge.invoke(command, payload);
    },
  }, store.getState), [approvalDetails, bridge, serverClockOffsetMs, store]);
  const translator = useMemo(() => createTranslator(resolveLocale(locale, undefined, navigator.language)), [locale]);
  const translate: Translator = (key, args) => {
    try { return translator.t(key as MessageKey, args ?? []); } catch { return key; }
  };
  const [path, setPath] = useState(currentPath);
  const [mode, setMode] = useState<LayoutMode>("work");
  const [viewport, setViewport] = useState(() => classifyViewport(window.innerWidth, window.innerHeight));
  const [now, setNow] = useState(Date.now);
  const [batchIds, setBatchIds] = useState<readonly string[]>([]);
  const [error, setError] = useState<UiError>();
  const [review, setReview] = useState<ApprovalInput>();
  const reviewRequest = useRef<symbol | undefined>(undefined);
  const [batchErrors, setBatchErrors] = useState<readonly { id: string; reason: string }[]>([]);
  const [live, setLive] = useState<VNode>(initialLiveRegions);
  const [announcer] = useState(() => new LiveAnnouncer());
  const announcementTimer = useRef<number | undefined>(undefined);
  const observed = useRef<State | undefined>(undefined);
  const route = resolveRoute(path, state.activeWorkUid ?? lastFocusedWorkUid);
  const connection: ConnectionStatus = {
    state: { awaiting_snapshot: "starting", current: "ready", disconnected: "disconnected", resync_required: "resyncing" }[state.syncStatus] as ConnectionStatus["state"],
    as_of_seq: state.lastSeq,
    recovered: state.approvalsMayBeStale || state.factsMayBeStale,
  };

  function navigate(url: string) {
    window.history.pushState(null, "", url);
    setPath(currentPath());
    if (!url.startsWith("?")) requestAnimationFrame(() => {
      const hash = window.location.hash.slice(1);
      const target = hash && document.getElementById(hash);
      if (target) target.scrollIntoView();
      else document.getElementById("main-content")?.focus();
    });
  }

  useEffect(() => {
    function resize() { setViewport(classifyViewport(window.innerWidth, window.innerHeight)); }
    function pop() { setPath(currentPath()); }
    window.addEventListener("resize", resize);
    window.addEventListener("popstate", pop);
    return () => {
      window.removeEventListener("resize", resize);
      window.removeEventListener("popstate", pop);
    };
  }, []);
  useEffect(() => {
    document.documentElement.lang = translator.locale;
  }, [translator]);
  useEffect(() => {
    if (route.redirect) {
      window.history.replaceState(null, "", route.href);
      setPath(currentPath());
    }
  }, [route.redirect, route.href]);
  useEffect(() => {
    if (route.id !== "/approvals") {
      reviewRequest.current = undefined;
      setReview(undefined);
      return;
    }
    setNow(Date.now());
    const clock = window.setInterval(() => setNow(Date.now()), 250);
    return () => window.clearInterval(clock);
  }, [route.id]);
  useEffect(() => () => window.clearTimeout(announcementTimer.current), []);
  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.defaultPrevented || document.querySelector("dialog[open][aria-modal=true]")) return;
      if (event.target instanceof HTMLElement && event.target.closest("input,textarea,select,[contenteditable]")) return;
      const action = routeKey(event, { global: { "Ctrl+k": { action: "work-picker" }, "Meta+k": { action: "work-picker" } } });
      if (action === "work-picker") {
        event.preventDefault();
        navigate("/work");
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  useEffect(() => {
    const before = observed.current;
    observed.current = state;
    if (!before) return;
    function add(kind: AnnouncementKind, object: string, action: string) {
      const ready = announcer.enqueue(kind, object, action, performance.now());
      if (ready) setLive(ready);
      if (announcementTimer.current !== undefined) return;
      function flush() {
        const result = announcer.flush(performance.now());
        if (result) {
          setLive(result);
          announcementTimer.current = undefined;
        } else {
          announcementTimer.current = window.setTimeout(flush, 16);
        }
      }
      announcementTimer.current = window.setTimeout(flush, ANNOUNCEMENT_WINDOW_MS);
    }
    if (before.syncStatus !== state.syncStatus && state.syncStatus !== "current") add("blocking", "Workbench", "Switched to read-only");
    if (before.approvals !== state.approvals) for (const approval of state.approvals) {
      const id = approval.binding.approval_id;
      const prior = before.approvals.find(item => item.binding.approval_id === id);
      if (prior?.status !== approval.status) add("approval", `Approval ${id}`, approval.status);
    }
    if (before.inboxItems !== state.inboxItems) for (const item of Object.values(state.inboxItems)) {
      if (item && !before.inboxItems[item.id]) add("inbox", `Inbox item ${item.id}`, "Received");
    }
    if (before.works !== state.works) for (const work of Object.values(state.works)) {
      const status = work?.view.last_receipt_status;
      if (work && status && before.works[work.view.work_uid]?.view.last_receipt_status !== status) {
        add("receipt", `Work ${work.view.work_uid} receipt`, status);
      }
    }
  }, [announcer, state]);

  function applyApprovalDecision(result: DesktopResult<"approval_decide">) {
    const current = store.getState().approvals.find(item => item.binding.approval_id === result.approval_id);
    if (current && result.decision_seq > current.decision_seq) store.dispatch({
      type: "approval",
      approval: { ...current, decision_seq: result.decision_seq, status: result.status },
    });
  }

  const onAction: HandleAction = async (action, values = {}) => {
    try {
      if (action.kind === "layout") { setMode(action.mode); return; }
      if (action.kind === "copy") { await navigator.clipboard.writeText(action.value); return; }
      if (action.kind === "review-approval") {
        reviewRequest.current = undefined;
        setReview(undefined);
        if (!action.open || !api || approvalDetails?.[action.id]) return;
        const token = Symbol();
        reviewRequest.current = token;
        try {
          const result = await api.invokeWire("detail.read", { kind: "approval", id: action.id });
          if (reviewRequest.current !== token || !("view" in result) || result.view.kind !== "approval") return;
          const detail = result.view.data;
          // Request metadata alone cannot authorize an allow. A full payload must be supplied by the detail response.
          const args = !detail.payload.truncated && "args" in detail ? detail.args as Json : undefined;
          setReview({
            binding: detail.binding, state: detail.status, decision_seq: detail.decision_seq, args,
            deadline_at_ms: detail.deadline_at_ms, risk: detail.risk, reversibility: detail.reversibility,
            affected_resources: detail.affected_resources, reason: translate(detail.message_key, detail.message_args),
            high_risk: ["high", "critical"].includes(detail.risk), actions: detail.actions,
            grant_ttl_ms: detail.grant_preview ? detail.grant_preview.expires_at_ms - (Date.now() + serverClockOffsetMs) : undefined,
          });
        } catch {
          // The queue projection is still readable. Allows remain unavailable without the full request.
        }
        return;
      }
      if (action.kind === "select-approval") {
        setBatchIds(ids => ids.includes(action.id) ? ids.filter(id => id !== action.id) : [...ids, action.id]);
        return;
      }
      if (action.kind !== "command") return;
      setError(undefined);
      if (store.getState().readOnly || (action.expiresAt !== undefined && Date.now() + serverClockOffsetMs >= action.expiresAt)) {
        throw { state: "offline", reason: "read_only_or_expired", message_key: "error.read_only", message_args: [] };
      }
      const payload = { ...action.payload, ...values };
      if (action.name === "work.create" && createWork) { await createWork(); return; }
      if (action.name === "session.prompt" && submitPrompt) {
        if (typeof payload.text !== "string" || !payload.text) throw new Error();
        await submitPrompt({ ...payload, idempotency_key: crypto.randomUUID() });
        return;
      }
      if (!api) throw new Error();
      switch (action.name) {
        case "focus.use": {
          const result = await api.invokeWire("focus.use", payload as unknown as DesktopPayload<"focus_use">);
          navigate(workHref(result.work_uid));
          break;
        }
        case "inbox.read":
          await api.invokeWire("inbox.read", payload as unknown as DesktopPayload<"inbox_read">);
          break;
        case "inbox.ack":
          await api.invokeWire("inbox.ack", payload as unknown as DesktopPayload<"inbox_ack">);
          break;
        case "approval.decide": {
          const { risk_confirmed, ...request } = payload;
          const detail = typeof request.approval_id === "string" ? approvalDetails?.[request.approval_id] : undefined;
          if (request.decision !== "deny" && (detail ?? review)?.high_risk && !risk_confirmed) throw new Error();
          applyApprovalDecision(await api.invokeWire("approval.decide", request as unknown as DesktopPayload<"approval_decide">));
          break;
        }
        case "approval.decide_batch": {
          if (typeof payload.reason !== "string" || !payload.reason) throw new Error();
          const results = await api.invokeWire("approval.decide_batch", payload as unknown as DesktopPayload<"approval_decide_batch">);
          for (const item of results) if (item.result) applyApprovalDecision(item.result);
          setBatchErrors(results.flatMap(item => item.error ? [{ id: item.approval_id, reason: item.error.code }] : []));
          setBatchIds([]);
          break;
        }
        default: {
          const command = V1_WORK_COMMANDS.find(name => name === action.name);
          if (!command) throw new Error();
          const { work_uid = route.work_uid, expected_revision, expected_owner_epoch, expected_graph_rev,
            graph_hash, expected_focus_epoch, expected_repair_generation, acceptance_key, payload: body, ...rest } = action.payload;
          if (command === "memory.candidate.discard" && !values.reason) throw new Error();
          if (command === "acceptance.close_or_reconcile" && !values.detail) throw new Error();
          if (command === "acceptance.accept_unverified" && values.confirmed !== true) throw new Error();
          const { confirmed, ...formValues } = values;
          const request = { command, work_uid, expected_revision, expected_owner_epoch, expected_graph_rev, graph_hash,
            expected_focus_epoch, expected_repair_generation, acceptance_key,
            payload: { ...rest, ...(body && typeof body === "object" && !Array.isArray(body) ? body : {}),
              ...formValues, ...(confirmed ? { acknowledged_unverified: true } : {}) } };
          await api.invokeWire("work.command", request as unknown as DesktopPayload<"work_command">);
        }
      }
    } catch (cause) {
      setError(commandError(cause));
      throw cause;
    }
  };

  const shared = { mode, connection, readOnly: state.readOnly || !api, translate };
  const events = { onAction, onNavigate: navigate };
  const focus = state.focus;
  const focusEpoch = "focus_epoch" in focus ? focus.focus_epoch : undefined;
  const candidates = new Map(state.snapshot?.candidates.map(candidate => [candidate.work_uid, candidate.reference]));
  const works = Object.values(state.works).flatMap(work => work ? [{
    work_uid: work.view.work_uid, title: candidates.get(work.view.work_uid) ?? work.view.work_uid, layers: layers(work.view),
  }] : []);
  let body;
  switch (route.id) {
    case "/work":
      body = <WorkListRoute {...events} input={{ ...shared, works, picker: route.picker, create: createWork ? {} : undefined }} />;
      break;
    case "/work/:work_uid": {
      const uid = route.work_uid!;
      const work = state.works[uid];
      const detail = workDetails?.[uid];
      const params = new URL(window.location.href).searchParams;
      const lens = LENS_TABS.find(tab => tab === params.get("lens"));
      const timeline: WorkObject[] = [...(detail?.timeline ?? [])];
      if (work?.specTestConflict && !timeline.some(object => object.kind === "spec_test_conflict")) {
        timeline.push({ kind: "spec_test_conflict", input: {
          frozen_clauses: work.specTestConflict.frozen_clause_refs, reproduction: [],
          reproduction_refs: work.specTestConflict.reproduction_evidence_refs, applicable_version: work.view.header_revision,
        } });
      }
      if (work && !timeline.some(object => object.kind === "acceptance")) {
        timeline.push({ kind: "acceptance", input: {
          verdict: work.view.acceptance.verdict ?? undefined, gate_outcome: work.view.acceptance.gate_outcome ?? undefined,
          source_version: work.view.header_revision, as_of_seq: work.view.as_of_seq,
        } });
      }
      const failures = (Object.keys(state.reconciliation) as FailureState[]).flatMap(kind => {
        const failure = state.reconciliation[kind][uid];
        return failure ? [{ state: kind, detail: translate(failure.message_key, failure.message_args) }] : [];
      });
      if (work?.view.run_terminal.terminal === "Failed" && !failures.some(item => item.state === "Failed")) failures.push({ state: "Failed", detail: "" });
      if (!work && !detail && state.syncStatus === "current") {
        body = <WorkListRoute {...events} input={{ ...shared, works, picker: true }} />;
        break;
      }
      const enterFocusEpoch = focusEpoch ?? (focus.resolution === "none" || focus.resolution === "required" ? 0 : undefined);
      body = <WorkbenchRoute {...events} input={{ ...shared, ...detail, work_uid: uid, title: candidates.get(uid),
        layers: work && layers(work.view), lens, viewport, timeline, failures,
        expected_focus_epoch: uid === state.activeWorkUid ? focusEpoch : undefined,
        enter_focus_epoch: uid !== state.activeWorkUid && (work || candidates.has(uid)) ? enterFocusEpoch : undefined,
        prompt_available: !!submitPrompt }} />;
      break;
    }
    case "/inbox": {
      const items = Object.values(state.inboxItems).flatMap(item => item ? [{
        id: item.id, work_uid: item.work_uid, reason: translate(item.message_key, item.message_args),
        requested_action: item.kind,
        read: item.read || state.inboxRead[item.id] !== undefined,
        ack: item.acknowledged || state.inboxAck[item.id] !== undefined,
      }] : []);
      body = <InboxRoute {...events} input={{ ...shared, items, unread: state.snapshot?.inbox_counts.unread,
        completed: items.filter(item => item.ack).length }} />;
      break;
    }
    case "/approvals": {
      const requests = state.approvals.map(request => {
        const id = request.binding.approval_id;
        const conflict = state.approvalConflicts[id];
        const detail = approvalDetails?.[id] ?? (review?.binding.approval_id === id ? review : undefined);
        const matched = detail && detail.binding.request_digest === request.binding.request_digest
          && detail.decision_seq === request.decision_seq ? detail : undefined;
        const hasGrantScopes = Boolean(matched?.grant_scopes);
        return { ...matched, ...request, state: request.status,
          actions: matched?.actions?.filter(action => action !== "allow_always" || hasGrantScopes),
          conflict: conflict && conflict.decision_seq >= request.decision_seq
            ? { decided_by: conflict.client, decided_at_ms: conflict.time, decision: conflict.decision } : undefined };
      });
      body = <ApprovalsRoute {...events} input={{ ...shared, requests, batch_ids: batchIds, now_ms: now + serverClockOffsetMs }} />;
      break;
    }
    case "/settings":
      body = <SettingsRoute {...events} input={{ ...shared, locale: translator.locale }} />;
      break;
  }

  const navigation = [["/work", "route.work"], ["/inbox", "route.inbox"], ["/approvals", "route.approvals"], ["/settings", "route.settings"]] as const;
  return <>
    <a className="skip-link" href="#main-content">Skip to main content</a>
    <header className="app-header">
      <span className="wordmark">Kiana</span>
      <nav aria-label="Main navigation">
        {navigation.map(([href, key]) => <a key={href} href={href}
          aria-current={route.id === href || href === "/work" && route.id === "/work/:work_uid" ? "page" : undefined}
          onClick={event => {
            if (event.button || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
            event.preventDefault();
            navigate(href);
          }}>{translate(key)}</a>)}
      </nav>
    </header>
    <VNodeView tree={live} />
    {error && <div className="app-feedback" role="status"><VNodeView tree={buildUiError(error, translate)} onAction={onAction} /></div>}
    {route.id === "/approvals" && batchErrors.length > 0 && <ul className="app-feedback" aria-label="Batch denial conflicts">
      {batchErrors.map(item => <li key={item.id}>{item.id} · {item.reason}</li>)}
    </ul>}
    {route.id === "/approvals" && state.approvals.some(item => item.status === "OutcomeUnknown")
      && <div className="app-feedback"><VNodeView tree={buildFailureCard("OutcomeUnknown")} /></div>}
    {body}
  </>;
}
