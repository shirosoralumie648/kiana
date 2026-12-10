/** Composes the daemon-backed desktop workbench and its reactive controllers. */

import { createEffect, createMemo, createSignal, For, on, onCleanup, onMount, Show } from "solid-js";
import { DaemonError, hasDaemonFolderPicker, KianaDaemonClient, pickDaemonFolder } from "../api/kianaClient.ts";
import type { AgentFileHunk, DaemonStatus, GitDiffHunk, LiveWorkHeader, SpaceInfo } from "../api/kianaClient.ts";
import { isNativeDesktop } from "../api/native.ts";
import type { HostStatus } from "../api/native.ts";
import type { WorkCommand } from "../api/schema.ts";
import { DecisionCard, ExecCellGroup, FourLayerAcceptance, InlineApprovalCard, MissionPulseBar, PlanDagDrawer } from "../cockpit/index.ts";
import { FleetTreePanel } from "../cockpit/FleetTreePanel.tsx";
import { RoleCharterEditor } from "../cockpit/RoleCharterEditor.tsx";
import { WorkflowStepsPanel } from "../cockpit/WorkflowStepsPanel.tsx";
import { createLiveFleet } from "../cockpit/fleet/liveFleet.ts";
import type { CockpitAvailability, FileReference, MissionPulse } from "../cockpit/model.ts";
import { CockpitConnectionNoticeContext, InlineNote } from "../cockpit/shared.tsx";
import { createTranslator, resolveLocale } from "../i18n/index.ts";
import type { Locale, MessageKey } from "../i18n/index.ts";
import { Button, Dialog, Icon, themes, useTheme } from "../kit/index.ts";
import { LiveChat } from "../session/LiveChat.tsx";
import { flattenFleetAgents, projectFleetWorkers, projectMission, projectMissionStep, projectPlan } from "../state/cockpitProjection.ts";
import { contextLimit, contextReportFromEvent, contextTotal } from "../state/contextXRay.ts";
import { number, record, string, workPulse } from "../state/liveProjection.ts";
import { createLiveSession } from "../state/liveSession.ts";
import type { ChatMode } from "../state/liveSession.ts";
import type { MissionWorkView } from "../state/cockpitProjection.ts";
import type { Translator } from "../i18n/index.ts";
import type { FileRangeAnchor } from "./editor/editorAnchors.ts";
import type { EditorTab, WorkbenchPreset } from "./layout.ts";
import { createLiveAcceptance, createLiveCockpit, LiveContextXRay } from "./liveCockpit.tsx";
import { createExtensionUi, ExtensionNotifications, ExtensionPrompt } from "./ExtensionUi.tsx";
import { HostMaintenance } from "./HostMaintenance.tsx";
import { LiveChangesDiff } from "./LiveGitPanels.tsx";
import { createLiveWorkspace } from "./liveWorkspace.tsx";
import { createLiveWorks, LiveWorks } from "./LiveWorks.tsx";
import { ModelsSettings } from "./settings/ModelsSettings.tsx";
import { WorkbenchShell } from "./WorkbenchShell.tsx";
import "./liveWorkbench.css";

function matchGitHunk(hunks: readonly GitDiffHunk[], target: AgentFileHunk): GitDiffHunk | undefined {
  const overlapping = hunks.find(item => {
    const start = item.new_lines > 0 ? item.new_start : Math.max(1, item.new_start);
    const end = item.new_lines > 0 ? item.new_start + item.new_lines - 1 : start;
    return start <= target.end_line && target.start_line <= end;
  });
  if (overlapping) return overlapping;
  if (hunks.length === 1 && target.kind === "delete") return hunks[0];
  return undefined;
}

function storedLocale() {
  try { return localStorage.getItem("kiana.locale"); } catch { return null; }
}

const workbenchProject = (space: SpaceInfo) => ({ id: space.space_id, name: space.name, path: space.root_path });

/** Renders the live workspace, conversation, cockpit, and settings around the daemon connection. */
export function LiveWorkbench() {
  const client = new KianaDaemonClient();
  const theme = useTheme();
  const [locale, setLocale] = createSignal(resolveLocale(storedLocale(), navigator.language));
  const translator = createMemo(() => createTranslator(locale()));
  const t: Translator = (key, args) => translator().t(key as MessageKey, args);
  const [status, setStatus] = createSignal<DaemonStatus>("connecting");
  const [sequence, setSequence] = createSignal(0);
  const [spaces, setSpaces] = createSignal<readonly SpaceInfo[]>([]);
  const [space, setSpace] = createSignal<SpaceInfo>();
  const [registeredSpaces, setRegisteredSpaces] = createSignal<ReadonlySet<string>>(new Set());
  const [restoreFailed, setRestoreFailed] = createSignal(false);
  const [startupSpace, setStartupSpace] = createSignal<string>();
  const [sessionSpace, setSessionSpace] = createSignal<string>();
  const [unavailableSessionSpace, setUnavailableSessionSpace] = createSignal<string>();
  const [workspaceRevision, setWorkspaceRevision] = createSignal(0);
  const [folderOpen, setFolderOpen] = createSignal(false);
  const [folderPath, setFolderPath] = createSignal("");
  const [folderError, setFolderError] = createSignal<string>();
  const [opening, setOpening] = createSignal(false);
  const [trusting, setTrusting] = createSignal(false);
  const [trustError, setTrustError] = createSignal<string>();
  const [modelsOpen, setModelsOpen] = createSignal(false);
  const [maintenanceOpen, setMaintenanceOpen] = createSignal(false);
  const [tabRequest, setTabRequest] = createSignal<{ tab: EditorTab }>();
  const [rightToolRequest, setRightToolRequest] = createSignal<{ tool: "cockpit" | "plan" | "context" | "inbox" }>();
  const [charterId, setCharterId] = createSignal<string>();
  const [workflowId, setWorkflowId] = createSignal<string>();
  const [missionSteerOpen, setMissionSteerOpen] = createSignal(false);
  const [chatCollapsed, setChatCollapsed] = createSignal(false);
  const [now, setNow] = createSignal(Date.now());
  const online = () => status() === "online";
  const spaceId = () => space()?.space_id;
  const spaceConnected = (id: string) => online() && registeredSpaces().has(id);
  const usable = () => online() && (!spaceId() || spaceConnected(spaceId()!));
  const canManageWorks = () => usable() && space()?.trusted === true;
  const works = createLiveWorks(client, spaceId, canManageWorks);
  const activeWorkUid = () => works.active()?.workUid;
  const session = createLiveSession(client, t, usable, activeWorkUid);
  const extension = createExtensionUi(() => spaceId() ?? startupSpace(), session.sessionId);
  const liveCockpit = createLiveCockpit();
  const liveFleet = createLiveFleet();
  const fleetTree = () => liveFleet.tree(spaceId(), currentSpaceIsSession());
  const fleetRuns = () => liveFleet.runs(spaceId(), currentSpaceIsSession());
  const fleetCharters = () => liveFleet.charters(spaceId(), currentSpaceIsSession());
  const revision = () => workspaceRevision() + (session.fileChanges().get(spaceId() ?? "") ?? 0);
  const availability = (): CockpitAvailability => usable() ? "ready" : "offline";
  const currentSpaceIsSession = () => spaceId() !== undefined && spaceId() === startupSpace();
  const selectedSessionSpace = () => {
    const selected = space();
    if (selected?.trusted && !currentSpaceIsSession() && spaceConnected(selected.space_id)
      && unavailableSessionSpace() !== selected.space_id) return selected.space_id;
  };
  const currentSpaceHasSession = () => currentSpaceIsSession()
    ? sessionSpace() === undefined
    : spaceId() !== undefined && spaceId() === sessionSpace() && spaceId() === selectedSessionSpace();
  const extensionConnected = createMemo(() => usable() && (space() === undefined || currentSpaceHasSession()));
  const workViews = createMemo(() => {
    const views = new Map(session.work().map(view => [string(view.work_uid), view]));
    if (currentSpaceHasSession()) for (const work of works.list().works) {
      views.set(work.workUid, {
        ...views.get(work.workUid), work_uid: work.workUid, title: work.objective, header_revision: work.revision,
      });
    }
    return [...views.values()];
  });
  const focusedWork = createMemo(() => session.mode() === "work" && currentSpaceHasSession()
    ? workViews().find(view => view.work_uid === activeWorkUid()) : undefined);
  const fleetAvailability = (): CockpitAvailability => usable() && currentSpaceHasSession() ? "ready" : "offline";
  const acceptance = createLiveAcceptance({ client, connected: usable, work: focusedWork, sessionId: session.sessionId, spaceId, t });
  const openSessionFile = (reference: FileReference) => workspace.openFile(reference.path, reference.line);
  const sessionOpenFile = createMemo(() => currentSpaceHasSession() ? openSessionFile : undefined);
  const sessionExecSteer = createMemo(() => currentSpaceHasSession()
    ? (note: string, source?: string) => session.steerMany(note, source ? [{ kind: "plan_step", step_id: source }] : [])
    : undefined);
  const sessionPlanComment = createMemo(() => currentSpaceHasSession()
    ? (stepId: string, note: string) => session.steer(note, { kind: "plan_step", step_id: stepId })
    : undefined);
  const sessionContextCommand = createMemo(() => currentSpaceHasSession() ? session.sendContextCommand : undefined);
  const sessionChangesFeedback = createMemo(() => currentSpaceHasSession() ? session.steerMany : undefined);
  const acceptanceActions = createMemo(() => {
    if (!focusedWork() || !acceptance().key || acceptance().data?.specTestConflict) return [];
    const lifecycle = works.active()?.state;
    const actions: { command: WorkCommand; label: MessageKey }[] = [];
    if (lifecycle === "submitted") actions.push({ command: "acceptance.prove", label: "ide.works.verify" });
    if (lifecycle === "submitted" || lifecycle === "rejected") actions.push(
      { command: "acceptance.accept_unverified", label: "ide.works.accept_unverified" },
      { command: "acceptance.replan", label: "ide.works.rework" },
    );
    if (["submitted", "rejected", "accepted", "user_accepted_unverified"].includes(lifecycle ?? "")) {
      actions.push({ command: "acceptance.close_or_reconcile", label: "ide.works.close" });
    }
    return actions;
  });
  async function mutateWork(work: LiveWorkHeader, command: WorkCommand, reasonCode?: string) {
    const reason = reasonCode?.trim();
    if (command === "acceptance.accept_unverified" && !reason) return;
    const target = spaceId();
    const view = workViews().find(item => item.work_uid === work.workUid);
    const success = await works.command(work, command, {
      repairGeneration: number(record(view?.local_repair).generation),
      acceptanceKey: command.startsWith("acceptance.") && command !== "acceptance.submit" ? acceptance().key : undefined,
      payload: command === "acceptance.accept_unverified" ? { confirm: true, reason_code: reason }
        : command === "acceptance.close_or_reconcile" ? { confirm: true } : {},
    });
    if (success && target === spaceId() && currentSpaceHasSession()) await session.refreshSnapshot();
  }
  const acceptanceCommandError = () => {
    const error = works.error();
    if (error?.key === "ide.works.command_failed") return t(error.key, error.args);
  };
  const renderAcceptance = () => <FourLayerAcceptance data={acceptance().data} readError={acceptance().error}
    commandError={acceptanceCommandError()} actions={acceptanceActions()} actionsDisabled={!canManageWorks() || works.pending()}
    acceptanceScope={JSON.stringify([spaceId(), acceptance().key])}
    availability={availability()} locale={locale()} onOpenFile={sessionOpenFile()} onCommand={(command, reasonCode) => {
      const work = works.active();
      if (work) void mutateWork(work, command, reasonCode);
    }} />;

  const workspace = createLiveWorkspace({ client, space, connected: usable, spaceConnected, revision, mode: theme.mode, t,
    verification: renderAcceptance,
    onOpenFile: () => setTabRequest({ tab: "code" }),
    onSaved: id => { if (id === spaceId()) setWorkspaceRevision(value => value + 1); },
    onReference: quoteSelection,
    onEditorSteer: (text, anchor) => {
      if (!currentSpaceHasSession()) return Promise.reject(new Error(t("ide.live.session_unavailable")));
      return session.steer(text, anchor);
    },
    onRevertHunk: async (targetSpaceId, path, _etag, hunk) => {
      if (!spaceConnected(targetSpaceId)) throw new Error(t("ide.live.reconnecting"));
      const diff = await client.gitDiff(targetSpaceId, { scope: "worktree", group: "logical" });
      const file = diff.groups.flatMap(group => group.files).find(item => item.path === path);
      const matched = file && matchGitHunk(file.hunks, hunk);
      if (!matched) throw new Error(t("ide.live.hunk_not_found"));
      await client.gitHunk(targetSpaceId, { path, hunk_id: matched.hunk_id, action: "revert" });
      workspaceMutated(targetSpaceId);
    },
    decisionSummary: id => session.decisions().get(id)?.conclusion,
  });

  function quoteSelection(text: string, anchor: FileRangeAnchor) {
    const draft = session.draft();
    const label = t("ide.live.file.reference", [anchor.path, anchor.start_line, anchor.end_line]);
    const code = text.split(/\r?\n/).map(line => `    ${line}`).join("\n");
    session.setDraft([draft, `${label}\n\n${code}`].filter(Boolean).join("\n\n") + "\n\n");
    setChatCollapsed(false);
    queueMicrotask(() => document.getElementById("live-chat-message")?.focus());
  }

  function workspaceMutated(id: string) {
    workspace.refreshEditors(id);
    if (id === spaceId()) setWorkspaceRevision(value => value + 1);
  }

  let spaceRefresh = 0;
  let observedSession: string | undefined;
  async function refreshSpaces() {
    const request = ++spaceRefresh;
    const previous = space();
    setRestoreFailed(false);
    try {
      const available = await client.listSpaces();
      if (request !== spaceRefresh || !online()) return;
      setRegisteredSpaces(items => new Set([...items, ...available.map(item => item.space_id)]));
      setSpaces(available);
      if (available.length === 1) setStartupSpace(available[0].space_id);
      else if (!available.some(item => item.space_id === startupSpace())) {
        // A relative directory is resolved against the daemon's startup Space.
        void client.openSpace(".").then(startup => {
          if (request === spaceRefresh && online()) setStartupSpace(startup.space_id);
        }, () => { /* Session actions stay gated until its Space can be identified. */ });
      }
      if (!previous || space()?.root_path !== previous.root_path) return;
      const restored = available.find(item => item.root_path === previous.root_path) ?? await client.openSpace(previous.root_path);
      if (request === spaceRefresh && online() && space()?.root_path === previous.root_path) {
        setRegisteredSpaces(items => new Set(items).add(restored.space_id));
        setSpaces(items => items.some(item => item.space_id === restored.space_id) ? items : [...items, restored]);
        setSpace(restored);
      }
    } catch {
      if (request === spaceRefresh && online() && previous && space()?.root_path === previous.root_path) setRestoreFailed(true);
    } finally {
      if (request === spaceRefresh && online()) setWorkspaceRevision(current => current + 1);
    }
  }

  let disconnect: (() => void) | undefined;
  let disposed = false;
  function connect() {
    disconnect = client.start({
      onStatus(next) {
        const previous = status();
        if (next !== "online") {
          ++spaceRefresh;
          setRegisteredSpaces(new Set<string>());
        }
        setStatus(next);
        if (next === "online" && previous !== "online") {
          void refreshSpaces();
          void client.getActiveModel().then(active => {
            if (active.configured) {
              session.setEffort({ requested: active.thinking_level, effective: active.effective_thinking });
            }
          }, () => { /* Active model endpoint may not be hydrated yet. */ });
        }
      },
      onSnapshot(snapshot, selectedSpace, daemonSessionId = snapshot.session_id, resnapshot = false) {
        const daemonChanged = observedSession !== undefined && observedSession !== daemonSessionId;
        if (daemonChanged) setStartupSpace(undefined);
        if (daemonChanged || resnapshot) {
          liveCockpit.reset();
          liveFleet.reset();
          works.reset();
          extension.reset();
          setCharterId(undefined);
          setWorkflowId(undefined);
        }
        observedSession = daemonSessionId;
        setSessionSpace(selectedSpace);
        session.acceptSnapshot(snapshot, true, selectedSpace, resnapshot);
      },
      onSessionUnavailable(spaceId) {
        setUnavailableSessionSpace(spaceId);
        session.setError("ide.live.send_failed");
      },
      onEvent(event) {
        workspace.onEvent(event);
        liveCockpit.onEvent(event);
        liveFleet.onEvent(event);
        session.onEvent(event);
        extension.onEvent(event);
        if (event.type === "work.updated" && event.space_id === spaceId()) {
          void works.refresh();
          if (event.session_id === session.sessionId()) void session.refreshSnapshot();
        }
      },
      onSequence: setSequence,
      onSessionEvent: session.onSessionEvent,
    });
  }

  onMount(connect);
  onCleanup(() => {
    disposed = true;
    disconnect?.();
  });

  async function restartConnection(restart: () => Promise<HostStatus>) {
    disconnect?.();
    ++spaceRefresh;
    setRegisteredSpaces(new Set<string>());
    setStatus("reconnecting");
    try {
      return await restart();
    } finally {
      if (!disposed) connect();
    }
  }
  createEffect(() => { document.documentElement.lang = locale(); });
  createEffect(() => { if (session.needsModel()) setModelsOpen(true); });
  createEffect(() => client.selectSessionSpace(selectedSessionSpace()));
  createEffect(on(spaceId, () => { setCharterId(undefined); setWorkflowId(undefined); }, { defer: true }));
  createEffect(() => {
    if (session.runStartedAt() === undefined) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    onCleanup(() => window.clearInterval(timer));
  });

  function changeLocale(value: Locale) {
    setLocale(value);
    try { localStorage.setItem("kiana.locale", value); } catch { /* Browser storage may be disabled. */ }
  }

  async function openFolder(path: string) {
    if (!online() || opening() || !path.trim()) return;
    setOpening(true);
    setFolderError(undefined);
    try {
      const opened = await client.openSpace(path.trim());
      if (online()) setRegisteredSpaces(items => new Set(items).add(opened.space_id));
      setSpaces(previous => [...previous.filter(item => item.space_id !== opened.space_id), opened]);
      setUnavailableSessionSpace(undefined);
      setTrustError(undefined);
      setSpace(opened);
      setRestoreFailed(false);
      setFolderOpen(false);
      setFolderPath("");
      setTabRequest({ tab: "code" });
    } catch {
      setFolderError("ide.live.folder_failed");
      setFolderOpen(true);
    } finally {
      setOpening(false);
    }
  }

  async function pickFolder() {
    setFolderError(undefined);
    if (hasDaemonFolderPicker() && online()) {
      try {
        const picked = await pickDaemonFolder();
        if (picked) await openFolder(picked);
        return;
      } catch {
        setFolderError("ide.live.picker_failed");
      }
    }
    setFolderOpen(true);
  }

  async function trustCurrentSpace() {
    const current = space();
    if (!current || current.trusted || !online() || trusting()) return;
    setTrusting(true);
    setTrustError(undefined);
    try {
      const updated = await client.trustSpace(current.space_id);
      setSpaces(previous => previous.map(item => item.space_id === updated.space_id ? updated : item));
      if (space()?.space_id === updated.space_id) setSpace(updated);
      setUnavailableSessionSpace(undefined);
      workspace.refreshEditors(updated.space_id);
      setWorkspaceRevision(value => value + 1);
    } catch (error) {
      const message = error instanceof DaemonError
        ? error.message
        : error instanceof Error && error.message
          ? error.message
          : t("ide.live.send_failed");
      setTrustError(message);
    } finally {
      setTrusting(false);
    }
  }

  const activeWorkflowEntry = createMemo(() => {
    const runs = fleetRuns();
    const selected = workflowId();
    if (selected && runs.has(selected)) return [selected, runs.get(selected)!] as const;
    const workUid = string(focusedWork()?.work_uid);
    if (workUid) {
      for (const entry of runs.entries()) {
        if (entry[1].work_uid === workUid) return entry;
      }
    }
    for (const entry of runs.entries()) {
      if (["running", "awaiting_human", "paused"].includes(entry[1].status)) return entry;
    }
    return [...runs.entries()][0];
  });

  const plan = createMemo(() => {
    const stages = session.runStages(spaceId());
    const phases = stages.length ? stages : session.execution(spaceId());
    return projectPlan({
      workflowRun: activeWorkflowEntry()?.[1],
      phases,
      work: focusedWork(),
      comments: session.planComments(),
    });
  });

  const mission = createMemo<MissionPulse | undefined>(() => {
    const work = focusedWork();
    const goal = work ? string(work.title) ?? string(work.work_uid) : space()?.name;
    if (!goal) return;
    const stages = session.runStages(spaceId());
    const phases = stages.length ? stages : session.execution(spaceId());
    const projected = work?.budget_summary && work.run_terminal && work.acceptance
      ? projectMission(work as unknown as MissionWorkView, goal, phases) : undefined;
    const fleetSummary = projectFleetWorkers(fleetTree());
    const mergedWorkers = new Map((projected?.workers ?? []).map(worker => [worker.id, worker]));
    for (const worker of fleetSummary.workers) mergedWorkers.set(worker.id, worker);
    const workers = mergedWorkers.size ? [...mergedWorkers.values()] : undefined;
    const contextReport = contextReportFromEvent(liveCockpit.contextReport(spaceId(), startupSpace()));
    const limitTokens = contextLimit(contextReport);
    const usedTokens = contextTotal(contextReport);
    const cachePercent = contextReport?.cacheHitRatio !== undefined ? contextReport.cacheHitRatio * 100 : undefined;
    const budget = limitTokens > 0
      ? { usedTokens, limitTokens, cachePercent, estimatedUsd: fleetSummary.costUsd }
      : undefined;
    const workflowBudget = activeWorkflowEntry()?.[1].budget;
    const spend = projected?.spend
      ?? (workflowBudget ? { usedUsd: workflowBudget.spent_usd, limitUsd: workflowBudget.limit_usd }
        : fleetSummary.costUsd !== undefined && !budget ? { usedUsd: fleetSummary.costUsd } : undefined);
    const startedAt = session.runStartedAt();
    const elapsedSeconds = startedAt !== undefined
      ? Math.max(0, Math.floor((now() - startedAt) / 1000))
      : session.lastRunElapsedSeconds() ?? fleetSummary.elapsedSeconds;
    const hasPendingApproval = [...session.reviews().values()].some(review => review.card.status === "pending");
    const current = hasPendingApproval ? "waiting" : work ? workPulse(work) : session.status();
    return {
      ...projected, goal, step: projected?.step ?? projectMissionStep(phases),
      status: current, sequence: sequence() > 0 ? sequence() : undefined,
      elapsedSeconds, workers, budget, spend,
    };
  });

  function pauseMission() {
    const space = spaceId();
    if (!space || !usable() || !currentSpaceHasSession()) return;
    const workflow = activeWorkflowEntry();
    if (workflow && workflow[1].status === "running" && !workflow[1].pause_requested) {
      void client.controlWorkflow(space, workflow[0], { action: "run", command: "pause" }).catch(() => {});
      return;
    }
    const runningAgent = flattenFleetAgents(fleetTree()).find(agent => agent.status === "running");
    if (runningAgent) {
      void client.controlFleet(space, { action: "pause", agent_id: runningAgent.agent_id }).catch(() => {});
      return;
    }
    void session.interrupt().catch(() => {});
  }

  function stopMission() {
    if (!usable() || !currentSpaceHasSession()) return;
    void session.interrupt().catch(() => {});
  }

  let openCockpitPane: () => void = () => { setRightToolRequest({ tool: "cockpit" }); };
  let openWorksPane: () => void = () => {};
  const sessionMissionDecision = createMemo(() => currentSpaceHasSession() ? () => {
    openCockpitPane();
    queueMicrotask(() => {
      const target = document.querySelector<HTMLElement>('[data-cockpit="approval"], [data-cockpit="decision"]');
      target?.scrollIntoView?.({ block: "nearest" });
      target?.querySelector<HTMLElement>("button, textarea, input")?.focus();
    });
  } : undefined);
  const sessionMissionSelectWorker = createMemo(() => currentSpaceHasSession() ? () => openWorksPane() : undefined);
  const sessionMissionPause = createMemo(() => currentSpaceHasSession() ? pauseMission : undefined);
  const sessionMissionSteer = createMemo(() => currentSpaceHasSession() ? () => setMissionSteerOpen(open => !open) : undefined);
  const sessionMissionStop = createMemo(() => currentSpaceHasSession() ? stopMission : undefined);

  function handlePresetChange(preset: WorkbenchPreset) {
    setChatCollapsed(preset === "focus");
  }

  const connectionNotice = () => usable() ? undefined : t({
    connecting: "ide.live.connecting", reconnecting: "ide.live.reconnecting", unconfigured: "ide.live.unconfigured",
    online: restoreFailed() ? "ide.live.restore_failed" : "ide.live.reconnecting",
  }[status()]);
  const chat = () => <LiveChat t={t} locale={locale()} messages={session.messages()} draft={session.draft()} onDraft={session.setDraft}
    readOnly={!usable() || Boolean(space() && !currentSpaceHasSession())} sending={session.sending()} error={session.error()} needsModel={session.needsModel()}
    onDismissError={() => session.setError(undefined)} onConfigure={() => setModelsOpen(true)} onSubmit={() => void session.submit()} />;

  const cockpit = () => <div class="cockpit-pane">
    <ExecCellGroup data={session.execution(space()?.space_id)} availability={availability()} locale={locale()}
      onSteer={sessionExecSteer()} />
    <For each={[...session.decisions()].flatMap(([id, decision]) => !decision.space || decision.space === spaceId() ? [id] : [])}>
      {id => <DecisionCard data={session.decisions().get(id)} locale={locale()}
      availability={availability()} onOpenFile={sessionOpenFile()}
      onSteer={(note, source) => source && currentSpaceHasSession()
        ? session.steer(note, { kind: "decision", decision_id: source }) : Promise.reject(new Error(t("ide.live.decision_unavailable")))} />}</For>
    <For each={[...session.reviews().keys()]}>{id => <InlineApprovalCard data={session.reviews().get(id)?.card} locale={locale()}
      availability={availability()} onDecision={session.decide} />}</For>
  </div>;

  async function selectWork(work?: LiveWorkHeader) {
    if (!await works.select(work)) return;
    if (work) session.setMode("work");
    else await session.releaseFocus().catch(() => session.setError("ide.live.focus_required"));
    if (currentSpaceHasSession()) void session.refreshSnapshot();
  }

  async function changeChatMode(mode: ChatMode) {
    if (mode === "agent" && works.active() && canManageWorks()) {
      if (!await works.select()) return;
      await session.releaseFocus().catch(() => session.setError("ide.live.focus_required"));
    }
    session.setMode(mode);
  }

  const searchEntries = createMemo(() => works.list().works.map(work => ({
    id: work.workUid, label: work.objective, category: "Works" as const, onSelect: () => void selectWork(work),
  })));

  const trustBanner = () => {
    const current = space();
    if (!current || current.trusted) return undefined;
    return <div class="live-trust-banner" role="region" aria-label={t("ide.trust.banner_title")}>
      <div class="live-trust-copy">
        <strong>{t("ide.trust.banner_title")}</strong>
        <span>{t("ide.trust.banner_body", [current.root_path])}</span>
        <Show when={trustError()}>{message => <span class="live-trust-error" role="alert">{t("ide.trust.failed", [message()])}</span>}</Show>
      </div>
      <Button type="button" size="sm" variant="primary" disabled={!usable() || trusting()} onClick={() => void trustCurrentSpace()}>
        {t(trusting() ? "ide.trust.trusting" : "ide.trust.action")}
      </Button>
    </div>;
  };

  const feedback = () => <>
    {trustBanner()}
    <ExtensionNotifications notices={extension.notifications()} onDismiss={extension.dismiss} t={t} />
    <Show when={isNativeDesktop() && !usable()}>
      <div class="live-recovery-actions">
        <Button type="button" size="sm" variant="secondary" onClick={() => setMaintenanceOpen(true)}>
          {t("ide.maintenance.title")}
        </Button>
      </div>
    </Show>
    <Show when={missionSteerOpen() && currentSpaceHasSession()}>
      <div class="live-mission-steer">
        <InlineNote defaultOpen trigger={t("cockpit.steer")} label={t("cockpit.steering_note")}
          availability={availability()} locale={locale()} onCancel={() => setMissionSteerOpen(false)}
          onSend={async note => {
            await session.steerMany(note, []);
            setMissionSteerOpen(false);
          }} />
      </div>
    </Show>
  </>;

  return <CockpitConnectionNoticeContext.Provider value={true}>
    <WorkbenchShell t={t} locale={locale()} onLocaleChange={changeLocale} connected={online()} hideConnectionStatus workspaceReady={Boolean(space())}
      feedback={feedback()}
      onPresetChange={handlePresetChange}
      theme={{ id: theme.themeId(), mode: theme.mode(), options: themes, onThemeChange: theme.setThemeId, onModeChange: theme.setMode }}
      project={space() && workbenchProject(space()!)} projects={spaces().map(workbenchProject)} worktree={space()?.git_branch ?? undefined}
      onProjectChange={id => { const selected = spaces().find(item => item.space_id === id); if (selected) void openFolder(selected.root_path); }}
      onOpenProject={() => void pickFolder()} onConfigure={() => setModelsOpen(true)} tabRequest={tabRequest()}
      rightToolRequest={rightToolRequest()}
      searchEntries={searchEntries()} liveSearch={{ space: space(), connected: usable(), revision: revision(), activePath: workspace.activeFile(),
        onOpenFile: workspace.openFile, onMutated: workspaceMutated }} onEditorAction={workspace.onEditorAction}
      toolbarControls={<label class="wb-select live-mode">
        <span class="wb-visually-hidden">{t("ide.live.mode")}</span>
        <select value={session.mode()} disabled={works.pending()} onChange={event => {
          const next = event.currentTarget.value as ChatMode;
          event.currentTarget.value = session.mode();
          void changeChatMode(next);
        }}>
          <option value="agent">{t("ide.live.agent_mode")}</option><option value="work">{t("ide.live.work_mode")}</option>
        </select>
      </label>}
      mission={({ openPlan, openCockpit, openWorks, planOpen }) => {
        openCockpitPane = openCockpit;
        openWorksPane = openWorks;
        return <MissionPulseBar locale={locale()} data={mission()}
          availability={availability()} connectionNotice={connectionNotice()} planOpen={planOpen()}
          onOpenPlan={openPlan}
          onOpenDecision={sessionMissionDecision()}
          onSelectWorker={sessionMissionSelectWorker()}
          onPause={sessionMissionPause()}
          onSteer={sessionMissionSteer()}
          onStop={sessionMissionStop()} />;
      }}
      projectPanel={workspace.projectPanel} worksPanel={<LiveWorks work={works} connected={canManageWorks()} t={t}
        onSelect={selectWork} onCommand={mutateWork} />} cockpitPanel={cockpit()} structurePanel={workspace.structurePanel}
      fleetPanel={<Show when={currentSpaceHasSession() && spaceId()} keyed>{id => <FleetTreePanel client={client} spaceId={id} tree={fleetTree()}
        availability={fleetAvailability()} locale={locale()} onOpenCharter={id => {
          setCharterId(id);
          setRightToolRequest({ tool: "context" });
        }} />}</Show>}
      planPanel={<div class="cockpit-pane"><PlanDagDrawer data={plan()} availability={availability()} locale={locale()}
        onComment={sessionPlanComment()} />
        <Show when={currentSpaceHasSession() && spaceId()} keyed>{id => <WorkflowStepsPanel client={client} spaceId={id} selected={workflowId()} onSelect={setWorkflowId} runs={fleetRuns()}
          availability={fleetAvailability()} locale={locale()} />}</Show>
      </div>}
      contextPanel={<div class="cockpit-pane">
        <LiveContextXRay spaceId={spaceId()} wireReport={liveCockpit.contextReport(spaceId(), startupSpace())}
          sessionSpace={currentSpaceHasSession()} availability={availability()} locale={locale()}
          onCommand={sessionContextCommand()} />
        <Show when={currentSpaceHasSession() && spaceId()} keyed>{id => <RoleCharterEditor client={client} spaceId={id} selected={charterId()} onSelect={setCharterId} issued={fleetCharters()}
          availability={fleetAvailability()} locale={locale()} />}</Show>
      </div>}
      problemsPanel={workspace.problemsPanel} verificationPanel={renderAcceptance()}
      sharedChangesPanel={() => <LiveChangesDiff spaceId={spaceId()} connected={usable()} revision={revision()} mode={theme.mode()}
        locale={locale()} t={t} work={workViews()} footprints={liveCockpit.fileFootprints(spaceId())}
        onOpenFile={workspace.openFile} onFeedback={sessionChangesFeedback()} onMutated={workspaceMutated} />}
      terminalPanel={workspace.terminalPanel}
      renderEditor={tab => <div class="live-editor" data-file={Boolean(workspace.activeFile())} hidden={tab() === "diff"}>
        <div class="live-editor-file" hidden={tab() !== "code" || !workspace.activeFile()}>{workspace.filePanel}</div>
        <Show when={tab() === "review"}>{renderAcceptance()}</Show>
        <div class="live-editor-chat" data-collapsed={Boolean(workspace.activeFile()) && chatCollapsed() ? "true" : undefined} hidden={tab() !== "code"}>
          <Show when={workspace.activeFile()}>
            <div class="live-editor-chat-bar">
              <span>{t("ide.live.chat")}</span>
              <button type="button" class="wb-icon-button live-chat-toggle"
                aria-expanded={!chatCollapsed()}
                aria-label={t(chatCollapsed() ? "ide.live.chat_expand" : "ide.live.chat_collapse")}
                title={t(chatCollapsed() ? "ide.live.chat_expand" : "ide.live.chat_collapse")}
                onClick={() => setChatCollapsed(value => !value)}>
                <Icon name="chevron" size={14} />
                <span>{t(chatCollapsed() ? "ide.live.chat_expand" : "ide.live.chat_collapse")}</span>
              </button>
            </div>
          </Show>
          <div class="live-editor-chat-body" hidden={Boolean(workspace.activeFile()) && chatCollapsed()}>
            {chat()}
          </div>
        </div>
      </div>}
      status={<div class="live-status"><button type="button" class="live-effort" onClick={() => setModelsOpen(true)}
        title={t("ide.live.effort_open")} aria-label={t("ide.live.effort_open")}>
        {t("ide.live.effort", [session.effort().requested ?? "—", session.effort().effective ?? "—"])}
      </button>
        <For each={extension.statuses()}>{status => <span class="live-extension-status" role="status">{status.text}</span>}</For>
        <Show when={isNativeDesktop() && usable()}>
          <button type="button" class="wb-icon-button" aria-label={t("ide.maintenance.title")}
            title={t("ide.maintenance.title")} onClick={() => setMaintenanceOpen(true)}><Icon name="problems" size={15} /></button>
        </Show>
      </div>}
    />
    <Show when={isNativeDesktop()}>
      <HostMaintenance client={client} t={t} open={maintenanceOpen()} onOpenChange={setMaintenanceOpen} onRestart={restartConnection} />
    </Show>
    <Show when={extension.prompt()} keyed>{prompt => <ExtensionPrompt prompt={prompt} t={t}
      connected={extensionConnected()}
      onReply={(id, reply) => client.respondToExtension(id, reply)} onClose={extension.close} />}</Show>
    <Dialog open={modelsOpen()} onOpenChange={setModelsOpen} title={t("ide.models.title")}
      class="models-settings-dialog" closeLabel={t("app.dismiss")}>
      <ModelsSettings t={t} client={client} connected={online()} onActiveModelApplied={applied => {
        session.clearModelRequired({ requested: applied.thinking_level, effective: applied.effective_thinking });
      }} />
    </Dialog>
    <Dialog open={folderOpen()} onOpenChange={setFolderOpen} title={t("ide.openFolder")} description={t("ide.live.folder_hint")}
      class="live-folder-dialog" closeLabel={t("app.dismiss")}>
      <form onSubmit={event => { event.preventDefault(); void openFolder(folderPath()); }}>
        <label>{t("ide.live.folder_path")}<input type="text" value={folderPath()} placeholder={t("ide.live.folder_example")} required
          onInput={event => setFolderPath(event.currentTarget.value)} /></label>
        <Show when={folderError()}>{error => <p role="alert">{t(error())}</p>}</Show>
        <Button type="submit" variant="primary" disabled={!online() || opening() || !folderPath().trim()}>{t("ide.live.open")}</Button>
      </form>
    </Dialog>
  </CockpitConnectionNoticeContext.Provider>;
}
