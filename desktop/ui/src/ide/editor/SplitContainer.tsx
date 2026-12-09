/** Manages open editor tabs, split groups, and actions across the workspace editor. */

import { batch, createEffect, createMemo, createRoot, createSignal, For, onCleanup, Show, untrack } from "solid-js";
import type { editor } from "monaco-editor";
import type { Accessor, JSX } from "solid-js";
import { LspBridge, liveLspCapabilities } from "../../api/lspBridge.ts";
import type { LspDiagnostic, LspDocumentSymbol } from "../../api/lspBridge.ts";
import type { DaemonEvent, KianaDaemonClient, SpaceInfo } from "../../api/kianaClient.ts";
import { createEditorStore, previewReason } from "../../state/editorStore.ts";
import type { KeymapAction } from "../../state/keymapStore.ts";
import type { Translator } from "../../i18n/index.ts";
import { ProblemsVerifyPanel } from "../panels/ProblemsVerifyPanel.tsx";
import type { EditorDiagnostic } from "../panels/ProblemsVerifyPanel.tsx";
import { StructurePanel } from "../panels/StructurePanel.tsx";
import type { EditorCollaboration } from "./EditorCooperation.tsx";
import { layoutBounds, removeGroup, splitLayout } from "./editorLayout.ts";
import type { Layout, SplitDirection } from "./editorLayout.ts";
import { FileBufferView } from "./FileBufferView.tsx";
import type { EditorLocation } from "./FileBufferView.tsx";
import { editorTabDragType, fileTabId, TabBar } from "./TabBar.tsx";
import type { FileTab } from "./TabBar.tsx";
import { WorkspaceSymbols } from "./WorkspaceSymbols.tsx";
import "./splitEditor.css";

type Group = { tabs: readonly FileTab[]; active?: string; reveal?: EditorLocation; mergeDrafts?: ReadonlySet<string> };

/** Keymap actions dispatched to the editor. */
export type EditorAction = Extract<KeymapAction, `editor.${string}`>;

/** Actions and queries exposed by the split editor to the workbench. */
export interface SplitEditorControls {
  activePath: Accessor<string | undefined>;
  symbols: Accessor<readonly LspDocumentSymbol[] | undefined>;
  symbolsLoading: Accessor<boolean>;
  diagnostics: Accessor<readonly EditorDiagnostic[] | undefined>;
  onEvent(event: DaemonEvent): void;
  revealSymbol(line: number, column: number): void;
  runAction(action: EditorAction): boolean;
}

const editorActions = {
  "editor.definition": ["definition", "editor.action.revealDefinition"],
  "editor.rename": ["rename", "editor.action.rename"],
  "editor.quick-fix": ["codeAction", "editor.action.quickFix"],
} as const satisfies Record<EditorAction, readonly [keyof typeof liveLspCapabilities, string]>;

/** Workspace, editor store, and collaboration inputs for split editing. */
export interface SplitContainerProps extends EditorCollaboration {
  /** Mount one instance per Space. A fresh request object also reveals an already open location. */
  space: Pick<SpaceInfo, "space_id" | "root_path" | "trusted">;
  client: Pick<KianaDaemonClient, "readFile" | "writeFile">;
  bridge?: LspBridge;
  request?: EditorLocation;
  revision?: number;
  connected: boolean;
  mode: "light" | "dark";
  t: Translator;
  subscribeEvents?: (listener: (event: DaemonEvent) => void) => () => void;
  verification?: JSX.Element;
  onSaved?: () => void;
  /** The Workbench hosts the tool drawers and dispatches the live keymap. */
  registerWorkbench?: (controls: SplitEditorControls) => () => void;
}

/** Renders editor groups and coordinates focus, movement, and tab state. */
export function SplitContainer(props: SplitContainerProps) {
  const space = props.space;
  const suppliedBridge = props.bridge;
  const bridge = suppliedBridge ?? new LspBridge({ spaceId: space.space_id, rootPath: space.root_path });
  const store = createEditorStore({
    spaceId: space.space_id, client: props.client, connected: () => props.connected,
    onSaved(path, text) { bridge.saveDocument(path, text); props.onSaved?.(); },
  });
  const [groups, setGroups] = createSignal<ReadonlyMap<number, Group>>(new Map([[0, { tabs: [] }]]));
  const [layout, setLayout] = createSignal<Layout>({ group: 0 });
  const [focused, setFocused] = createSignal(0);
  const [dragged, setDragged] = createSignal<string>();
  const [panel, setPanel] = createSignal<"structure" | "problems">();
  const [searching, setSearching] = createSignal(false);
  const [confirmClose, setConfirmClose] = createSignal<{ path: string; id: number }>();
  const [symbols, setSymbols] = createSignal<readonly LspDocumentSymbol[]>();
  const [symbolsLoading, setSymbolsLoading] = createSignal(false);
  const [diagnostics, setDiagnostics] = createSignal<ReadonlyMap<string, readonly LspDiagnostic[]>>(new Map());
  const [viewRevision, setViewRevision] = createSignal(0);
  const views = new Map<number, Map<string, editor.IStandaloneCodeEditor>>();
  const workbench = props.registerWorkbench;
  const groupEntries = createMemo(() => [...groups().keys()]);
  const bounds = createMemo(() => layoutBounds(layout()));
  const activePath = createMemo(() => groups().get(focused())?.active);
  const activeFile = createMemo(() => store.files().get(activePath() ?? ""));
  const symbolRevision = createMemo(() => {
    const buffer = activeFile()?.buffer;
    return buffer?.kind === "clean" && !previewReason(buffer.base) ? buffer.base.etag : undefined;
  });
  const spaceDiagnostics = () => props.space.trusted && props.connected && bridge.capabilities.diagnostics
    ? [...diagnostics()].flatMap(([path, items]) => items.map(item => ({ ...item, path }))) : undefined;
  let nextGroup = 0;

  function updateGroup(id: number, update: (group: Group) => Group) {
    setGroups(current => {
      const group = current.get(id);
      if (!group) return current;
      const next = update(group);
      return group === next ? current : new Map(current).set(id, next);
    });
  }

  function openFile(id: number, request: EditorLocation): boolean {
    if (!groups().has(id)) return false;
    try { bridge.uriForPath(request.path); } catch { return false; }
    batch(() => {
      store.open(request.path);
      updateGroup(id, group => ({
        ...group,
        tabs: group.tabs.some(tab => tab.path === request.path) ? group.tabs : [...group.tabs, { path: request.path, pinned: false }],
        active: request.path, reveal: request,
      }));
      setFocused(id);
    });
    return true;
  }

  function split(id: number, path: string | undefined, direction: SplitDirection) {
    if (!path || !groups().has(id)) return;
    const next = ++nextGroup;
    batch(() => {
      setGroups(current => new Map(current).set(next, { tabs: [] }));
      setLayout(current => splitLayout(current, id, next, direction));
      openFile(next, { path });
    });
  }

  function closeTab(id: number, path: string, discard = false) {
    const group = groups().get(id);
    if (!group || group.tabs.find(tab => tab.path === path)?.pinned) return;
    const last = ![...groups()].some(([other, item]) => id !== other && item.tabs.some(tab => tab.path === path));
    const file = store.files().get(path);
    if (last && file?.saving) return;
    if (!discard && (group.mergeDrafts?.has(path) || (last && file?.buffer && file.buffer.kind !== "clean"))) {
      setConfirmClose({ id, path });
      return;
    }
    const index = group.tabs.findIndex(tab => tab.path === path);
    if (index === -1) return;
    batch(() => {
      const tabs = group.tabs.filter(tab => tab.path !== path);
      const rest = tabs[Math.min(index, tabs.length - 1)]?.path;
      if (tabs.length || groups().size === 1) updateGroup(id, item => ({
        ...item, tabs, active: item.active === path ? rest : item.active, reveal: undefined,
        mergeDrafts: new Set([...item.mergeDrafts ?? []].filter(item => item !== path)),
      }));
      else {
        const remaining = new Map(groups());
        remaining.delete(id);
        setGroups(remaining);
        setLayout(current => removeGroup(current, id) ?? current);
        if (focused() === id) setFocused(remaining.keys().next().value!);
      }
      if (last) store.forget(path);
    });
  }

  createEffect(() => {
    const request = props.request;
    if (request) untrack(() => openFile(focused(), request));
  });
  createEffect(() => {
    props.revision;
    if (props.connected) untrack(() => { for (const path of store.files().keys()) void store.refresh(path); });
  });
  createEffect(() => {
    const unsubscribe = props.subscribeEvents?.(store.onEvent);
    if (unsubscribe) onCleanup(unsubscribe);
  });
  onCleanup(bridge.onDiagnostics((uri, items) => {
    const path = bridge.pathForUri(uri);
    if (path) setDiagnostics(current => {
      const next = new Map(current);
      if (items.length) next.set(path, items);
      else next.delete(path);
      return next;
    });
  }));
  onCleanup(() => {
    store.dispose();
    if (!suppliedBridge) bridge.dispose();
  });
  createEffect(() => {
    const path = activePath();
    const revision = symbolRevision();
    setSymbols(undefined);
    setSymbolsLoading(false);
    if (!props.space.trusted || !props.connected || !path || !revision) return;
    const controller = new AbortController();
    setSymbolsLoading(true);
    void bridge.documentSymbols(path, controller.signal).then(result => {
      if (!controller.signal.aborted) setSymbols(result);
    }, () => {}).finally(() => {
      if (!controller.signal.aborted) setSymbolsLoading(false);
    });
    onCleanup(() => controller.abort());
  });

  function togglePanel(next: "structure" | "problems") {
    setPanel(current => current === next ? undefined : next);
  }

  function revealSymbol(line: number, column: number) {
    const path = activePath();
    if (path) openFile(focused(), { path, line, column });
  }

  function setView(id: number, path: string, view: editor.IStandaloneCodeEditor | undefined) {
    const group = views.get(id);
    if (!view) {
      group?.delete(path);
      if (!group?.size) views.delete(id);
    } else if (group) group.set(path, view);
    else views.set(id, new Map([[path, view]]));
    setViewRevision(value => value + 1);
  }

  function openEditTargets(id: number, paths: readonly string[], signal: AbortSignal): Promise<void> {
    const wait = AbortSignal.any([signal, AbortSignal.timeout(5000)]);
    wait.throwIfAborted();
    const missing = paths.filter(path => !store.files().has(path));
    if (missing.length) batch(() => {
      for (const path of missing) store.open(path);
      updateGroup(id, group => ({ ...group, tabs: [...group.tabs, ...missing.map(path => ({ path, pinned: false }))] }));
    });
    return new Promise<void>((resolve, reject) => createRoot(dispose => {
      const stop = () => { dispose(); reject(wait.reason); };
      wait.addEventListener("abort", stop, { once: true });
      onCleanup(() => wait.removeEventListener("abort", stop));
      createEffect(() => {
        viewRevision();
        const files = store.files();
        const unavailable = paths.find(path => {
          const file = files.get(path);
          return !file || file.readError || file.stale || file.saving
            || (file.buffer && (file.buffer.kind !== "clean" || previewReason(file.buffer.base)));
        });
        if (unavailable) {
          dispose();
          reject(new Error(props.t("ide.editor.save_or_reload", [unavailable])));
        } else if (paths.every(path => [...views.values()].some(group => group.get(path)?.getModel()))) {
          dispose();
          resolve();
        }
      });
    }));
  }

  function runAction(action: EditorAction) {
    const [capability, command] = editorActions[action];
    const path = activePath();
    if (!bridge.capabilities[capability] || !props.connected || !props.space.trusted || !path || !symbolRevision()) return false;
    const view = views.get(focused())?.get(path);
    const target = view?.getAction(command);
    if (!view || !target?.isSupported()) return false;
    view.focus();
    void target.run().catch(() => {});
    return true;
  }

  if (workbench) onCleanup(workbench({ activePath, symbols, symbolsLoading, diagnostics: spaceDiagnostics,
    onEvent: store.onEvent, revealSymbol, runAction }));

  return <section class="editor-workspace" aria-label={props.t("ide.editor.code_editor")} onKeyDown={event => {
    const key = event.key.toLowerCase();
    const drawer = event.code === "Digit6" || key === "6" ? "problems"
      : event.code === "Digit7" || key === "7" ? "structure" : undefined;
    if (!workbench && event.altKey && !event.ctrlKey && !event.metaKey && drawer) {
      togglePanel(drawer);
    } else if ((event.ctrlKey || event.metaKey) && !event.shiftKey && !event.altKey && key === "w" && activePath()) {
      closeTab(focused(), activePath()!);
    } else return;
    event.stopPropagation();
    event.preventDefault();
  }}>
    <Show when={!workbench}><div class="editor-workspace-tools">
      <button type="button" aria-pressed={panel() === "problems"} onClick={() => togglePanel("problems")}>{props.t("ide.problems")}</button>
      <button type="button" aria-pressed={panel() === "structure"} onClick={() => togglePanel("structure")}>{props.t("ide.structure")}</button>
    </div></Show>
    <div class="editor-workspace-body">
      <div class="editor-splits">
        <For each={groupEntries()}>{id => {
          const group = () => groups().get(id);
          const area = () => bounds().get(id);
          const groupKey = `editor-${encodeURIComponent(space.space_id)}-${id}`;
          return <div class="editor-group" data-focused={focused() === id} style={{
            left: `${area()?.x ?? 0}%`, top: `${area()?.y ?? 0}%`, width: `${area()?.width ?? 100}%`, height: `${area()?.height ?? 100}%`,
          }}>
            <TabBar id={groupKey} tabs={group()?.tabs ?? []} active={group()?.active}
              unsaved={path => {
                const item = store.files().get(path)?.buffer;
                return !!item && item.kind !== "clean";
              }}
              onActivate={path => openFile(id, { path })} onClose={path => closeTab(id, path)}
              onPin={path => updateGroup(id, item => ({ ...item, tabs: item.tabs.map(tab => tab.path === path ? { ...tab, pinned: !tab.pinned } : tab) }))}
              onDrag={setDragged} onSplit={direction => split(id, group()?.active, direction)}
              onSymbols={() => { setFocused(id); setSearching(true); }}
              symbolsAvailable={props.space.trusted && props.connected && !!group()?.active} t={props.t} />
            <Show when={group()?.active} fallback={<p class="editor-message">{props.t("ide.fileSelect")}</p>}>
              <For each={group()?.tabs.map(tab => tab.path)}>{path => {
                const tab = fileTabId(groupKey, path);
                const visible = () => group()?.active === path;
                const requested = createMemo(() => group()?.reveal);
                const location = createMemo(() => {
                  const value = requested();
                  return value?.path === path && value.line !== undefined ? { line: value.line, column: value.column } : undefined;
                });
                return <div class="editor-tab-panel" role="tabpanel" id={`${tab}-panel`} aria-labelledby={tab} hidden={!visible()}>
                  <FileBufferView path={path} store={store} bridge={bridge} mode={props.mode} connected={props.connected} trusted={props.space.trusted}
                    t={props.t} active={visible()} reveal={location()} diagnostics={diagnostics().get(path)}
                    symbols={activePath() === path ? symbols() : undefined} actions={props} managedKeymap={Boolean(workbench)}
                    onView={view => setView(id, path, view)}
                    onMergeDirty={dirty => updateGroup(id, item => {
                      if (Boolean(item.mergeDrafts?.has(path)) === dirty) return item;
                      const mergeDrafts = new Set(item.mergeDrafts);
                      if (dirty) mergeDrafts.add(path);
                      else mergeDrafts.delete(path);
                      return { ...item, mergeDrafts };
                    })}
                    onFocus={() => setFocused(id)} onOpen={(path, line, column) => openFile(id, { path, line, column })}
                    openEditTargets={(paths, signal) => openEditTargets(id, paths, signal)} />
                </div>;
              }}</For>
            </Show>
            <Show when={dragged()}>
              <For each={["side-by-side", "stacked"] as const}>{direction =>
                <div class={`editor-drop editor-drop-${direction}`} onDragOver={event => {
                  if (event.dataTransfer?.types.includes(editorTabDragType)) event.preventDefault();
                }} onDrop={event => {
                  if (event.dataTransfer?.getData(editorTabDragType) !== dragged()) return;
                  event.preventDefault();
                  split(id, dragged(), direction);
                  setDragged(undefined);
                }}>{props.t(direction === "side-by-side" ? "ide.editor.split_right" : "ide.editor.split_down")}</div>}
              </For>
            </Show>
          </div>;
        }}</For>
      </div>
      <Show when={panel()}>{current => <aside class="editor-tool-panel">
        <Show when={current() === "structure"} fallback={<ProblemsVerifyPanel t={props.t} diagnostics={spaceDiagnostics()}
          onOpenLocation={(path, line, column) => openFile(focused(), { path, line, column })}
          onSteer={props.onSteer} verification={props.verification} />}>
          <StructurePanel t={props.t} symbols={symbols()} loading={symbolsLoading()} onOpenLocation={revealSymbol} />
        </Show>
      </aside>}</Show>
    </div>
    <Show when={searching() && activePath()}>{path => <WorkspaceSymbols path={path()} bridge={bridge} t={props.t}
      onOpen={(path, line, column) => openFile(focused(), { path, line, column })} onClose={() => setSearching(false)} />}</Show>
    <Show when={confirmClose()}>{target => <aside class="editor-close-prompt" role="alert">
      <span>{props.t("ide.editor.discard_unsaved", [target().path])}</span>
      <button type="button" onClick={() => setConfirmClose(undefined)}>{props.t("ide.editor.keep_editing")}</button>
      <button type="button" onClick={() => { closeTab(target().id, target().path, true); setConfirmClose(undefined); }}>{props.t("ide.editor.discard_and_close")}</button>
    </aside>}</Show>
  </section>;
}
