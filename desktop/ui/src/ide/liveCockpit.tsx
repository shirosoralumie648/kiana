/** Coordinates live cockpit projections, context inspection, and acceptance actions. */

import { createEffect, createMemo, createSignal, onCleanup, Show } from "solid-js";
import type { Accessor } from "solid-js";
import type { DaemonEvent, KianaDaemonClient } from "../api/kianaClient.ts";
import { isChangedPath, workspaceFileChanges } from "../api/kianaWire.ts";
import { ContextXRayPanel, contextReportFromEvent, createContextControls } from "../cockpit/ContextXRayPanel.tsx";
import type { ContextCommand } from "../cockpit/ContextXRayPanel.tsx";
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
  onCommand?: (command: ContextCommand) => unknown | Promise<unknown>;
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
  t: Translator;
}

/** Creates handlers and state for the active Work's acceptance actions. */
export function createLiveAcceptance(options: LiveAcceptanceOptions) {
  const workId = createMemo(() => string(options.work()?.work_uid));
  const identity = createMemo(() => {
    const work = options.work();
    const session = options.sessionId();
    if (!work || !session || !workId()) return;
    return JSON.stringify([session, workId(), work.header_revision, work.as_of_seq, work.timeline_cursor,
      work.lifecycle, record(work.acceptance).verdict, record(work.acceptance).gate_outcome]);
  });
  const [snapshot, setSnapshot] = createSignal<{ identity: string; view: unknown; details?: ReadonlyMap<string, unknown> }>();
  createEffect(() => {
    const key = identity();
    const uid = workId();
    if (!key || !uid || !options.connected()) return;
    let active = true;
    onCleanup(() => { active = false; });
    void options.client.rpc<{ view: unknown }>("acceptance.get", { work_uid: uid }).then(async result => {
      if (!active || !result?.view) return;
      const { view } = result;
      const details = new Map<string, unknown>();
      setSnapshot({ identity: key, view });
      // Resolve bounded daemon text previews for the advertised independent-verification references.
      const references = verificationReferences(view);
      for (const id of references) {
        if (!active) return;
        try {
          const detail = await options.client.rpc("detail.read", { id, kind: "evidence", view: { kind: "text", max_bytes: 16000 } });
          details.set(id, record(record(detail).view).data);
        } catch {
          // An external artifact may be referenced by the verifier without a populated detail route.
        }
        if (active) setSnapshot({ identity: key, view, details: new Map(details) });
      }
    }).catch(() => {
      // Keep the matching foreground summary when acceptance details are unavailable.
    });
  });
  return createMemo(() => {
    const current = snapshot();
    return current && current.identity === identity()
      ? projectAcceptance(options.work(), current.view, current.details, options.t)
      : projectAcceptance(options.work(), undefined, undefined, options.t);
  });
}
