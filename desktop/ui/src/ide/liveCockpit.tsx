/** Coordinates live cockpit projections, context inspection, and acceptance actions. */

import { createEffect, createMemo, createSignal, onCleanup, Show } from "solid-js";
import type { Accessor } from "solid-js";
import type { DaemonEvent, KianaDaemonClient } from "../api/kianaClient.ts";
import { DaemonError, isChangedPath, workspaceFileChanges } from "../api/kianaWire.ts";
import type { AcceptanceResponse, AcceptanceSnapshot } from "../api/schema.ts";
import { ContextXRayPanel, contextReportFromEvent, createContextControls } from "../cockpit/ContextXRayPanel.tsx";
import type { ContextCommand, ContextCommandFeedback } from "../cockpit/ContextXRayPanel.tsx";
import type { CockpitAvailability } from "../cockpit/model.ts";
import type { Locale } from "../i18n/index.ts";
import { projectAcceptance, verificationReferences } from "../state/cockpitProjection.ts";
import { record, string } from "../state/liveProjection.ts";
import type { Translator } from "../i18n/index.ts";
import type { LiveFileFootprint } from "./LiveGitPanels.tsx";
import type { IdeTransport } from "./search/ideTransport.ts";

/** Creates reactive cockpit state updated from daemon events and snapshots. */
export function createLiveCockpit() {
  const [reports, setReports] = createSignal(new Map<string | undefined, DaemonEvent>());
  const [footprints, setFootprints] = createSignal(new Map<string, ReadonlyMap<string, LiveFileFootprint>>());

  function onEvent(event: DaemonEvent) {
    const changes = workspaceFileChanges(event);
    const spaceId = changes?.spaceId ?? string(event.space_id);
    if (event.type === "cockpit.context_xray" && contextReportFromEvent(event)) {
      setReports(current => new Map(current).set(spaceId, event));
    }
    if (!spaceId || (event.type !== "cockpit.file_touch" && !changes)) return;
    const path = string(event.path);
    setFootprints(current => {
      const files = new Map(current.get(spaceId));
      if (changes) {
        const removed = event.op === "delete" || event.op === "rename";
        for (const [changed, previous] of files) {
          if (!isChangedPath(changes, changed)) continue;
          if (removed) files.delete(changed);
          else files.set(changed, { ...previous, verified: false });
        }
      } else {
        if (!path) return current;
        const touch = string(event.touch);
        if (touch !== "modified" && touch !== "conflict" && touch !== "verified") return current;
        const workIds = new Set(files.get(path)?.workIds);
        const workId = string(event.work_uid);
        if (touch === "modified" && workId) workIds.add(workId);
        files.set(path, { workIds, verified: touch === "verified" });
      }
      return new Map(current).set(spaceId, files);
    });
  }

  return {
    onEvent,
    reset() {
      setReports(new Map());
      setFootprints(new Map());
    },
    contextReport(spaceId: string | undefined, startupSpace: string | undefined) {
      if (!spaceId) return;
      const scoped = reports().get(spaceId);
      const foreground = spaceId === startupSpace ? reports().get(undefined) : undefined;
      return scoped && (!foreground || scoped.seq > foreground.seq) ? scoped : foreground;
    },
    fileFootprints: (spaceId: string | undefined) => spaceId ? footprints().get(spaceId) : undefined,
  };
}

interface LiveContextProps {
  spaceId?: string;
  sessionSpace?: boolean;
  wireReport?: DaemonEvent;
  availability: CockpitAvailability;
  locale: Locale;
  request?: IdeTransport;
  onCommand?: (command: ContextCommand) => Promise<ContextCommandFeedback>;
}

/** Renders the current session context report and available context controls. */
export function LiveContextXRay(props: LiveContextProps) {
  // The IDE routes accept context mutations only for the Space bound to the foreground agent.
  const controls = createMemo(() => props.spaceId && props.sessionSpace
    ? createContextControls(props.spaceId, props.request) : undefined);

  return <Show when={props.spaceId} keyed
    fallback={<ContextXRayPanel availability={props.availability} locale={props.locale} />}>
    {spaceId => <ContextXRayPanel spaceId={props.sessionSpace ? spaceId : undefined} wireReport={props.wireReport} controls={controls()}
      onCommand={props.onCommand} availability={props.availability} locale={props.locale} />}
  </Show>;
}

interface LiveAcceptanceOptions {
  client: Pick<KianaDaemonClient, "rpc">;
  connected: Accessor<boolean>;
  work: Accessor<Readonly<Record<string, unknown>> | undefined>;
  sessionId: Accessor<string | undefined>;
  spaceId: Accessor<string | undefined>;
  t: Translator;
}

/** Creates handlers and state for the active Work's acceptance actions. */
export function createLiveAcceptance(options: LiveAcceptanceOptions) {
  const workId = createMemo(() => string(options.work()?.work_uid));
  const identity = createMemo(() => {
    const work = options.work();
    const session = options.sessionId();
    const space = options.spaceId();
    if (!work || !session || !space || !workId()) return;
    return JSON.stringify([space, session, workId(), work.header_revision, work.as_of_seq, work.timeline_cursor,
      work.lifecycle, record(work.acceptance).verdict, record(work.acceptance).gate_outcome]);
  });
  const [snapshot, setSnapshot] = createSignal<{ identity: string; view?: AcceptanceSnapshot; details?: ReadonlyMap<string, unknown>; error?: string }>();
  createEffect(() => {
    const key = identity();
    const uid = workId();
    const space = options.spaceId();
    if (!key || !uid || !space || !options.connected()) return;
    let active = true;
    onCleanup(() => { active = false; });
    const errorCode = (error: unknown) => error instanceof DaemonError ? error.code : undefined;
    void options.client.rpc<AcceptanceResponse>("acceptance.get", { work_uid: uid, space_id: space }).then(async result => {
      if (!active) return;
      if (!result || !("view" in result) || !result.view) throw new Error("Acceptance view missing");
      const { view } = result;
      const details = new Map<string, unknown>();
      setSnapshot({ identity: key, view });
      let error: string | undefined;
      for (const id of verificationReferences(view)) {
        if (!active) return;
        try {
          const detail = await options.client.rpc("detail.read", {
            space_id: space, id, kind: "evidence", view: { kind: "text", max_bytes: 16000 },
          });
          details.set(id, record(record(detail).view).data);
        } catch (failure) {
          error ??= options.t("ide.works.evidence_failed", [errorCode(failure) ?? "—"]);
        }
        if (active) setSnapshot({ identity: key, view, details: new Map(details), error });
      }
    }).catch(failure => {
      if (active) setSnapshot({ identity: key, error: options.t("ide.works.acceptance_failed", [errorCode(failure) ?? "—"]) });
    });
  });
  return createMemo(() => {
    const current = snapshot();
    const selected = current?.identity === identity() ? current : undefined;
    return {
      data: projectAcceptance(options.work(), selected?.view, selected?.details, options.t),
      key: selected?.view?.acceptance_key ?? undefined,
      error: selected?.error,
    };
  });
}
