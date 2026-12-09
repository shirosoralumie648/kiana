/** Coordinates daemon-backed workspace selection, file tools, and editor services. */

import { createEffect, createMemo, createSignal, For } from "solid-js";
import type { Accessor, JSX } from "solid-js";
import type { AgentFileHunk, DaemonEvent, KianaDaemonClient, SpaceInfo } from "../api/kianaClient.ts";
import type { Translator } from "../i18n/index.ts";
import { LiveTerminalTabs } from "../session/LiveTerminalTabs.tsx";
import type { FileRangeAnchor } from "./editor/editorAnchors.ts";
import type { EditorLocation } from "./editor/FileBufferView.tsx";
import { SplitContainer } from "./editor/SplitContainer.tsx";
import type { EditorAction, SplitEditorControls } from "./editor/SplitContainer.tsx";
import { LiveFileTree } from "./LiveFileTree.tsx";
import { ProblemsVerifyPanel } from "./panels/ProblemsVerifyPanel.tsx";
import { StructurePanel } from "./panels/StructurePanel.tsx";
import "./liveWorkspace.css";

interface LiveWorkspaceOptions {
  client: KianaDaemonClient;
  space: Accessor<SpaceInfo | undefined>;
  connected: Accessor<boolean>;
  spaceConnected?: (spaceId: string) => boolean;
  revision?: Accessor<number>;
  mode: Accessor<"dark" | "light">;
  t: Translator;
  verification?: () => JSX.Element;
  onOpenFile?: () => void;
  onSaved?: (spaceId: string) => void;
  onReference?: (text: string, anchor: FileRangeAnchor) => void;
  onEditorSteer?: (text: string, anchor: FileRangeAnchor) => Promise<unknown>;
  onRevertHunk?: (spaceId: string, path: string, etag: string, hunk: AgentFileHunk) => Promise<unknown>;
  decisionSummary?: (id: string) => string | undefined;
}

/** Builds the live workspace controller for the supplied connection and UI callbacks. */
export function createLiveWorkspace(options: LiveWorkspaceOptions) {
  const [visited, setVisited] = createSignal<ReadonlyMap<string, SpaceInfo>>(new Map());
  const [requests, setRequests] = createSignal<ReadonlyMap<string, EditorLocation>>(new Map());
  const [editors, setEditors] = createSignal<ReadonlyMap<string, SplitEditorControls>>(new Map());
  const [editorRevisions, setEditorRevisions] = createSignal<ReadonlyMap<string, number>>(new Map());
  const [writes, setWrites] = createSignal(0);
  const spaceId = createMemo(() => options.space()?.space_id);
  const activeEditor = createMemo(() => editors().get(spaceId() ?? ""));
  const activeFile = createMemo(() => activeEditor()?.activePath());
  const revision = createMemo(() => writes() + (options.revision?.() ?? 0));

  createEffect(() => {
    const space = options.space();
    if (space) setVisited(current => new Map(current).set(space.space_id, space));
  });

  function openFile(path: string, line?: number, column?: number) {
    const id = spaceId();
    if (!id) return;
    setRequests(current => new Map(current).set(id, { path, line, column }));
    options.onOpenFile?.();
  }

  function registerWorkbench(id: string, controls: SplitEditorControls) {
    setEditors(current => new Map(current).set(id, controls));
    return () => setEditors(current => {
      const remaining = new Map(current);
      remaining.delete(id);
      return remaining;
    });
  }

  function onEvent(event: DaemonEvent) {
    if (event.type !== "workspace.fs_changed" && event.type !== "workspace.files.changed"
      && event.type !== "cockpit.file_touch") return;
    const id = event.data?.space_id ?? event.space_id;
    if (typeof id === "string") editors().get(id)?.onEvent(event);
  }

  function refreshEditors(id: string) {
    setEditorRevisions(current => new Map(current).set(id, (current.get(id) ?? 0) + 1));
  }

  function onEditorAction(action: EditorAction) {
    return activeEditor()?.runAction(action) ?? false;
  }

  const props = { client: options.client, spaceId, connected: options.connected, revision, t: options.t };
  const projectPanel = <LiveFileTree {...props} activeFile={activeFile} openFile={openFile}
    writable={() => options.space()?.trusted === true} />;
  const filePanel = <For each={[...visited().keys()]}>{id => {
    const space = createMemo(() => visited().get(id)!);
    const request = createMemo(() => requests().get(id));
    const revision = createMemo(() => editorRevisions().get(id));
    const onReference = createMemo(() => spaceId() === id ? options.onReference : undefined);
    const onSteer = createMemo(() => spaceId() === id ? options.onEditorSteer : undefined);
    const onRevertHunk = createMemo(() => spaceId() === id && options.onRevertHunk
      ? (path: string, etag: string, hunk: AgentFileHunk) => options.onRevertHunk!(id, path, etag, hunk)
      : undefined);
    return <div class="live-space-editor" hidden={spaceId() !== id}>
      <SplitContainer space={space()} client={options.client} request={request()} revision={revision()}
        connected={options.spaceConnected?.(id) ?? options.connected()} mode={options.mode()} t={options.t}
        onReference={onReference()}
        onSteer={onSteer()}
        onRevertHunk={onRevertHunk()}
        decisionSummary={options.decisionSummary}
        registerWorkbench={controls => registerWorkbench(id, controls)} onSaved={() => {
          setWrites(value => value + 1);
          options.onSaved?.(id);
        }} />
    </div>;
  }}</For>;
  const structurePanel = <StructurePanel t={options.t} symbols={activeEditor()?.symbols()} loading={activeEditor()?.symbolsLoading()}
    onOpenLocation={(line, column) => {
      options.onOpenFile?.();
      activeEditor()?.revealSymbol(line, column);
    }} />;
  const problemsPanel = <ProblemsVerifyPanel t={options.t} diagnostics={activeEditor()?.diagnostics()}
    onOpenLocation={openFile} onSteer={options.onEditorSteer} verification={options.verification?.()} />;
  const terminalPanel = <LiveTerminalTabs client={options.client} space={options.space} connected={options.connected} t={options.t} />;
  return { projectPanel, filePanel, structurePanel, problemsPanel, terminalPanel, activeFile, openFile, onEvent, refreshEditors, onEditorAction };
}
