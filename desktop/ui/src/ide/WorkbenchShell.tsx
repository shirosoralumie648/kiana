/** Workbench layout and panel composition shared by live and local project views. */

import { children, createEffect, createMemo, createSignal, createUniqueId, For, Match, on, onCleanup, onMount, Show, Switch } from "solid-js";
import type { JSX } from "solid-js";
import { Portal } from "solid-js/web";
import { Button, Icon } from "../kit";
import type { IconName } from "../kit";
import type { Locale } from "../i18n/index.ts";
import { createKeymapStore, keymapSchemes, layoutPresets } from "../state/keymapStore.ts";
import type { KeymapAction, KeymapScheme, LayoutPreset } from "../state/keymapStore.ts";
import type { Translator } from "../i18n/index.ts";
import { createDoubleShift, createWorkbenchLayout, EDITOR_TABS, panelLimits, PRESETS, transitionWorkbench, workbenchShortcut } from "./layout.ts";
import type { Edge, EditorTab, WorkbenchAction, WorkbenchPreset } from "./layout.ts";
import { FilePreview, FileTree, readLocalProject } from "./localProject.tsx";
import type { LocalProject, ProjectFile, WorkbenchProject } from "./localProject.tsx";
import { SearchEverywhere } from "./SearchEverywhere.tsx";
import type { SearchEntry } from "./SearchEverywhere.tsx";
import { WorkbenchSearch } from "./search/WorkbenchSearch.tsx";
import type { WorkbenchSearchProps } from "./search/WorkbenchSearch.tsx";
import "./workbench.css";

export type { WorkbenchProject, SearchEntry };

/** Workbench data and render hooks supplied by its owner. */
export interface WorkbenchShellProps {
  t: Translator;
  locale: Locale;
  onLocaleChange: (locale: Locale) => void;
  theme: {
    id: string;
    mode: "dark" | "light";
    options: readonly { id: string; name: string }[];
    onThemeChange: (id: string) => void;
    onModeChange: (mode: "dark" | "light") => void;
  };
  connected: boolean;
  workspaceReady?: boolean;
  project?: WorkbenchProject;
  projects?: readonly WorkbenchProject[];
  onProjectChange?: (id: string) => void;
  worktree?: string;
  worktrees?: readonly string[];
  onWorktreeChange?: (worktree: string) => void;
  onOpenProject?: () => void;
  onConfigure?: () => void;
  onConnect?: () => void;
  searchEntries?: readonly SearchEntry[];
  liveSearch?: Pick<WorkbenchSearchProps, "space" | "connected" | "revision" | "activePath" | "onOpenFile" | "onMutated">;
  onEditorAction?: (action: Extract<KeymapAction, `editor.${string}`>) => boolean;
  onTabChange?: (tab: EditorTab) => void;
  onPresetChange?: (preset: WorkbenchPreset) => void;
  tabRequest?: { tab: EditorTab };
  leftToolRequest?: { tool: Extract<Tool, "projectFiles" | "works" | "structure"> };
  rightToolRequest?: { tool: Extract<Tool, "cockpit" | "plan" | "context" | "inbox"> };
  toolbarControls?: JSX.Element;
  hideConnectionStatus?: boolean;
  mission?: JSX.Element | ((controls: {
    openPlan: () => void;
    openCockpit: () => void;
    openWorks: () => void;
    planOpen: () => boolean;
  }) => JSX.Element);
  projectPanel?: JSX.Element;
  worksPanel?: JSX.Element;
  fleetPanel?: JSX.Element;
  structurePanel?: JSX.Element;
  renderEditor?: (activeTab: () => EditorTab) => JSX.Element;
  renderFile?: (file: File | undefined) => JSX.Element;
  feedback?: JSX.Element;
  codePanel?: JSX.Element;
  diffPanel?: JSX.Element;
  reviewPanel?: JSX.Element;
  cockpitPanel?: JSX.Element;
  planPanel?: JSX.Element;
  contextPanel?: JSX.Element;
  inboxPanel?: JSX.Element;
  problemsPanel?: JSX.Element;
  verificationPanel?: JSX.Element;
  changesPanel?: JSX.Element;
  sharedChangesPanel?: () => JSX.Element;
  terminalPanel?: JSX.Element;
  status?: JSX.Element;
  children?: JSX.Element;
}

type ToolAction = Extract<WorkbenchAction, { tool: string }>;
type Tool = ToolAction["tool"];
const toolDetails: Record<Tool, { icon: IconName; shortcut?: string; vscodeShortcut?: string }> = {
  projectFiles: { icon: "folder", shortcut: "Alt+1", vscodeShortcut: "Ctrl/⌘+Shift+E" },
  works: { icon: "fleet", shortcut: "Alt+2", vscodeShortcut: "Alt+2" },
  structure: { icon: "structure", shortcut: "Alt+7", vscodeShortcut: "Ctrl/⌘+Shift+O" },
  cockpit: { icon: "cockpit" },
  plan: { icon: "plan" },
  context: { icon: "context" },
  inbox: { icon: "inbox" },
  problems: { icon: "problems", shortcut: "Alt+6", vscodeShortcut: "Ctrl/⌘+Shift+M" },
  changes: { icon: "changes", shortcut: "Alt+9", vscodeShortcut: "Ctrl/⌘+Shift+G" },
  terminal: { icon: "terminal", shortcut: "Alt+F12", vscodeShortcut: "Ctrl/⌘+`" },
};

const toolActions = {
  left: [
    { type: "toggle-tool", edge: "left", tool: "projectFiles" }, { type: "toggle-tool", edge: "left", tool: "works" },
    { type: "toggle-tool", edge: "left", tool: "structure" },
  ],
  right: [
    { type: "toggle-tool", edge: "right", tool: "cockpit" }, { type: "toggle-tool", edge: "right", tool: "plan" },
    { type: "toggle-tool", edge: "right", tool: "context" }, { type: "toggle-tool", edge: "right", tool: "inbox" },
  ],
  bottom: [
    { type: "toggle-tool", edge: "bottom", tool: "problems" }, { type: "toggle-tool", edge: "bottom", tool: "changes" },
    { type: "toggle-tool", edge: "bottom", tool: "terminal" }, { type: "toggle-tool", edge: "bottom", tool: "context" },
  ],
} as const satisfies Record<Edge, readonly ToolAction[]>;

const presetByKeymap: Record<LayoutPreset, WorkbenchPreset> = {
  "ide-split": "dual", "agent-focus": "focus", "review-diff": "command",
};
const keymapByPreset: Record<WorkbenchPreset, LayoutPreset> = {
  dual: "ide-split", focus: "agent-focus", command: "review-diff",
};
const keymapToolActions: Record<Extract<KeymapAction, `tool.${string}`>, ToolAction> = {
  "tool.project": toolActions.left[0], "tool.works": toolActions.left[1], "tool.structure": toolActions.left[2],
  "tool.run": toolActions.bottom[0], "tool.problems": toolActions.bottom[0], "tool.changes": toolActions.bottom[1],
  "tool.terminal": toolActions.bottom[2],
};

const editorIcons = { code: "code", diff: "changes", review: "check" } as const;
const viewDimensions = () => typeof window === "undefined" ? { width: 1440, height: 900 }
  : { width: window.innerWidth, height: window.innerHeight };

/** Renders the resizable workbench and wires its panel and navigation actions. */
export function WorkbenchShell(props: WorkbenchShellProps) {
  const keymap = props.liveSearch && createKeymapStore();
  const [layout, setLayout] = createSignal(createWorkbenchLayout(keymap && presetByKeymap[keymap.layout()]));
  const [dimensions, setDimensions] = createSignal(viewDimensions());
  const [dragging, setDragging] = createSignal(false);
  const [inspected, setInspected] = createSignal<Partial<Record<Edge, boolean>>>({});
  const [searchOpen, setSearchOpen] = createSignal(false);
  const [localProjects, setLocalProjects] = createSignal<readonly LocalProject[]>([]);
  const [localId, setLocalId] = createSignal<string>();
  const [previewFile, setPreviewFile] = createSignal<ProjectFile>();
  const [folderError, setFolderError] = createSignal(false);
  const [changesDiffDock, setChangesDiffDock] = createSignal<HTMLDivElement>();
  const [changesBottomDock, setChangesBottomDock] = createSignal<HTMLDivElement>();
  const [changesParking, setChangesParking] = createSignal<HTMLDivElement>();
  const [changesVisited, setChangesVisited] = createSignal(false);
  const id = createUniqueId();
  const doubleShift = createDoubleShift();
  let localProjectSequence = 0;
  let folderInput: HTMLInputElement | undefined;
  let opener: HTMLElement | undefined;
  let searchButton: HTMLButtonElement | undefined;
  const localProject = createMemo(() => localProjects().find(project => project.id === localId()));
  const project = () => localProject() ?? props.project;
  const projects = createMemo(() => [...new Map([...localProjects(), ...props.projects ?? [], ...props.project ? [props.project] : []]
    .map(item => [item.id, item])).values()]);
  const resolvedChildren = children(() => props.children);
  const hasWorkspace = () => props.workspaceReady ?? (project() !== undefined || resolvedChildren() != null);
  const toolAvailable = (tool: Tool) => tool !== "inbox" || props.inboxPanel !== undefined;
  const activeTool = (edge: Edge) => {
    const tool = layout().tools[edge];
    return tool && toolAvailable(tool) ? tool : undefined;
  };
  const compact = () => dimensions().width <= 860;
  const drawerOpen = (edge: Edge) => Boolean(activeTool(edge)) && (edge === "bottom" || inspected()[edge] || hasWorkspace() && !compact());
  const leftOpen = () => drawerOpen("left");
  const rightOpen = () => drawerOpen("right");
  const activeTab = () => layout().tab;
  const changesMount = () => (activeTool("bottom") === "changes" ? changesBottomDock() : activeTab() === "diff" ? changesDiffDock() : undefined) ?? changesParking();
  const tabId = (tab: EditorTab) => `${id}-tab-${tab}`;
  const sharedEditor = () => !localProject() && props.renderEditor;
  const editorPanelId = (tab: EditorTab) => sharedEditor() ? `${id}-editor-panel` : `${tabId(tab)}-panel`;
  const drawerId = (edge: Edge) => `${id}-drawer-${edge}`;
  const toolId = (edge: Edge, tool: Tool) => `${id}-${edge}-${tool}`;
  const commandLayout = () => layout().preset === "command";
  const bottomProblems = createMemo(() => activeTool("bottom") === "problems" ? props.problemsPanel : undefined);
  const fallbackPanel = () => <p class="wb-empty">{props.t("ide.panelEmpty")}</p>;
  const localPreview = () => props.renderFile ? props.renderFile(previewFile()?.file) : <FilePreview entry={previewFile()} mode={props.theme.mode} t={props.t} />;
  function PanelOutlet(outlet: { render: () => JSX.Element | undefined; fallback?: () => JSX.Element }) {
    const content = createMemo(outlet.render);
    return <Show when={content() != null} fallback={(outlet.fallback ?? fallbackPanel)()}>{content()}</Show>;
  }
  function dispatch(action: WorkbenchAction) {
    const previous = layout();
    let nextAction = action;
    if (action.type === "toggle-tool" || action.type === "open-tool") {
      if (action.tool === "inbox" && props.inboxPanel === undefined) return;
      if (action.edge !== "bottom" && (!hasWorkspace() || compact()) && !inspected()[action.edge]) {
        setInspected(state => compact() ? { [action.edge]: true } : { ...state, [action.edge]: true });
        nextAction = { ...action, type: "open-tool" };
      }
    }
    if (action.type === "preset" && !hasWorkspace()) setInspected({});
    let next = transitionWorkbench(previous, nextAction);
    if (props.sharedChangesPanel && next.tools.bottom === "changes" && next.tab === "diff") {
      next = transitionWorkbench(next, action.type === "tab" ? { type: "close-tool", edge: "bottom" } : { type: "tab", tab: "code" });
    }
    if (props.sharedChangesPanel && (next.tab === "diff" || next.tools.bottom === "changes")) setChangesVisited(true);
    setLayout(next);
    if (next.tab !== previous.tab) props.onTabChange?.(next.tab);
    if (next.preset !== previous.preset) props.onPresetChange?.(next.preset);
  }
  function selectPreset(preset: WorkbenchPreset) {
    keymap?.setLayout(keymapByPreset[preset]);
    dispatch({ type: "preset", preset });
  }
  const openPlan = () => dispatch({ type: "open-tool", edge: "right", tool: "plan" });
  const openCockpit = () => {
    if (!commandLayout()) dispatch({ type: "open-tool", edge: "right", tool: "cockpit" });
  };
  const openWorks = () => dispatch({ type: "open-tool", edge: "left", tool: "works" });
  const planOpen = () => rightOpen() && activeTool("right") === "plan";
  createEffect(on(() => props.tabRequest, request => {
    if (request) dispatch({ type: "tab", tab: request.tab });
  }));
  createEffect(on(() => props.leftToolRequest, request => {
    if (request) dispatch({ type: "open-tool", edge: "left", tool: request.tool });
  }));
  createEffect(on(() => props.rightToolRequest, request => {
    if (request) dispatch({ type: "open-tool", edge: "right", tool: request.tool });
  }));

  function selectProject(projectId: string) {
    const isLocal = localProjects().some(item => item.id === projectId);
    setLocalId(isLocal ? projectId : undefined);
    setPreviewFile(undefined);
    setFolderError(false);
    if (!isLocal) props.onProjectChange?.(projectId);
  }

  function openProject() {
    if (props.onOpenProject) props.onOpenProject();
    else folderInput?.click();
  }

  function selectFiles(files: FileList | null) {
    const local = readLocalProject(Array.from(files ?? []), `${id}-local-${++localProjectSequence}`);
    if (!local) {
      setFolderError(true);
      return;
    }
    setLocalProjects(items => [local, ...items].slice(0, 12));
    selectProject(local.id);
    dispatch({ type: "open-tool", edge: "left", tool: "projectFiles" });
    dispatch({ type: "tab", tab: "code" });
  }

  function showFile(file: ProjectFile) {
    setPreviewFile(file);
    dispatch({ type: "tab", tab: "code" });
  }

  function setSearch(open: boolean) {
    if (open) opener = document.activeElement instanceof HTMLElement ? document.activeElement : searchButton;
    setSearchOpen(open);
    if (!open) queueMicrotask(() => opener?.isConnected ? opener.focus() : searchButton?.focus());
  }

  function keyboardTool(action: ToolAction) {
    dispatch(action);
    queueMicrotask(() => {
      const elementId = activeTool(action.edge) ? `${drawerId(action.edge)}-heading` : toolId(action.edge, action.tool);
      document.getElementById(elementId)?.focus();
    });
  }

  function onKeymapAction(action: KeymapAction) {
    const preset = layoutPresets.find(preset => action === `layout.${preset}`);
    if (preset) {
      dispatch({ type: "preset", preset: presetByKeymap[preset] });
      return true;
    }
    if (action.startsWith("tool.")) {
      keyboardTool(keymapToolActions[action as keyof typeof keymapToolActions]);
      return true;
    }
    if (action === "editor.definition" || action === "editor.rename" || action === "editor.quick-fix") {
      return activeTab() === "code" && (props.onEditorAction?.(action) ?? false);
    }
    return false;
  }

  onMount(() => {
    function keydown(event: KeyboardEvent) {
      doubleShift("keydown", event, performance.now());
      if (event.defaultPrevented || searchOpen() || event.keyCode === 229) return;
      const action = workbenchShortcut(event);
      if (!action) return;
      event.preventDefault();
      if (action.type === "search") setSearch(true);
      else if (action.type === "toggle-tool" || action.type === "open-tool") keyboardTool(action);
      else dispatch(action);
    }
    function keyup(event: KeyboardEvent) {
      if (doubleShift("keyup", event, performance.now()) && !searchOpen()) setSearch(true);
    }
    function resize() { setDimensions(viewDimensions()); }
    if (!keymap) {
      window.addEventListener("keydown", keydown);
      window.addEventListener("keyup", keyup);
    }
    window.addEventListener("resize", resize);
    onCleanup(() => {
      window.removeEventListener("keydown", keydown);
      window.removeEventListener("keyup", keyup);
      window.removeEventListener("resize", resize);
    });
  });

  const searchItems = createMemo<readonly SearchEntry[]>(() => {
    const toolEntries = Object.values(toolActions).flatMap(actions => actions.filter(action => toolAvailable(action.tool)).map(action => ({
      id: toolId(action.edge, action.tool), category: "Actions" as const, label: props.t(`ide.${action.tool}`),
      detail: keymap?.scheme() === "vscode" ? toolDetails[action.tool].vscodeShortcut : toolDetails[action.tool].shortcut,
      onSelect: () => dispatch({ ...action, type: "open-tool" }),
    })));
    const presetEntries = PRESETS.map(preset => ({
      id: preset, category: "Actions" as const, label: props.t(`ide.${preset}`),
      onSelect: () => selectPreset(preset),
    }));
    const settingsEntries = props.theme.options.map(option => ({
      id: `theme-${option.id}`, category: "Settings" as const, label: option.name,
      detail: props.t("ide.theme"), onSelect: () => props.theme.onThemeChange(option.id),
    }));
    const files = localProject()?.files.map(file => ({
      id: `file-${file.path}`, category: "Files" as const, label: file.file.name, detail: file.path, onSelect: () => showFile(file),
    })) ?? [];
    const settings = props.onConfigure ? [{ id: "models", category: "Settings" as const,
      label: props.t("ide.configureModels"), onSelect: props.onConfigure }] : [];
    const keymaps = keymap ? keymapSchemes.map(scheme => ({
      id: `keymap-${scheme}`, category: "Settings" as const, label: props.t(`ide.keymap.${scheme}`),
      detail: props.t("ide.keymap"), onSelect: () => keymap.setScheme(scheme),
    })) : [];
    return [...props.searchEntries ?? [], ...toolEntries, ...presetEntries, ...settings, ...settingsEntries, ...keymaps, ...files];
  });

  function searchTrigger(open: () => void) {
    const vsCode = () => keymap?.scheme() === "vscode";
    return <button ref={searchButton} class="wb-search-trigger wb-icon-button" type="button" onClick={open}
      title={props.t("ide.search")} aria-label={props.t("ide.search")} aria-haspopup="dialog"
      aria-keyshortcuts={vsCode() ? "Control+p Meta+p Control+Shift+p Meta+Shift+p" : "Control+k Meta+k"}>
      <Icon name="search" size={17} /><kbd>{vsCode() ? "Ctrl/⌘ P" : "⇧ ⇧"}</kbd>
    </button>;
  }

  function sizeLimits(edge: Edge) {
    const { width, height } = dimensions();
    return panelLimits(edge, width, height);
  }

  function clampSize(edge: Edge, size: number) {
    const { min, max } = sizeLimits(edge);
    return Math.max(min, Math.min(max, Math.round(size)));
  }

  const size = (edge: Edge) => clampSize(edge, layout().sizes[edge]);
  function resize(edge: Edge, next: number) { dispatch({ type: "resize", edge, size: clampSize(edge, next) }); }

  function ToolStrip(strip: { edge: Edge; label: string }) {
    return <nav class={`wb-strip wb-strip-${strip.edge}`} aria-label={strip.label}>
      <For each={(toolActions[strip.edge] as readonly ToolAction[]).filter(action => toolAvailable(action.tool))}>{action => {
        const details = toolDetails[action.tool];
        const shortcut = () => keymap?.scheme() === "vscode" ? details.vscodeShortcut : details.shortcut;
        const active = () => activeTool(strip.edge) === action.tool && drawerOpen(strip.edge);
        return <button id={toolId(strip.edge, action.tool)} type="button" class="wb-tool"
          title={[props.t(`ide.${action.tool}`), shortcut()].filter(Boolean).join(" · ")}
          aria-label={props.t(`ide.${action.tool}`)} aria-keyshortcuts={shortcut()} aria-controls={drawerOpen(strip.edge) ? drawerId(strip.edge) : undefined}
          aria-pressed={active()} onClick={() => dispatch(action)}>
          <Icon name={details.icon} size={17} />
          <Show when={strip.edge === "bottom"}>
            <span>{props.t(`ide.${action.tool}`)}</span>
            <Show when={shortcut()}><kbd>{shortcut()}</kbd></Show>
          </Show>
        </button>;
      }}</For>
    </nav>;
  }

  function Divider(divider: { edge: Edge; tool: Tool }) {
    const direction = divider.edge === "left" ? 1 : -1;
    const horizontal = divider.edge === "bottom";
    const axis = (event: PointerEvent) => horizontal ? event.clientY : event.clientX;
    let start: { value: number; position: number } | undefined;
    function end() { start = undefined; setDragging(false); }
    onCleanup(end);

    function key(event: KeyboardEvent) {
      const step = event.shiftKey ? 32 : 12;
      const keys = horizontal ? ["ArrowUp", "ArrowDown"] : ["ArrowLeft", "ArrowRight"];
      const current = sizeLimits(divider.edge);
      const changes: Record<string, number> = {
        Home: current.min, End: current.max,
        [keys[0]]: size(divider.edge) - step * direction, [keys[1]]: size(divider.edge) + step * direction,
      };
      if (!Object.hasOwn(changes, event.key)) return;
      event.preventDefault();
      resize(divider.edge, changes[event.key]);
    }
    return <div class={`wb-divider wb-divider-${divider.edge}`} role="separator" tabindex="0"
      aria-orientation={horizontal ? "horizontal" : "vertical"} aria-controls={drawerId(divider.edge)}
      aria-label={props.t("ide.resizePanel", [props.t(`ide.${divider.tool}`)])}
      aria-valuemin={sizeLimits(divider.edge).min} aria-valuemax={sizeLimits(divider.edge).max} aria-valuenow={size(divider.edge)}
      onKeyDown={key} onPointerDown={event => {
        if (event.button !== 0) return;
        start = { value: size(divider.edge), position: axis(event) };
        event.currentTarget.setPointerCapture?.(event.pointerId);
        setDragging(true);
      }} onPointerMove={event => {
        if (start) resize(divider.edge, start.value + (axis(event) - start.position) * direction);
      }} onPointerUp={end} onPointerCancel={end} onLostPointerCapture={end} />;
  }

  function Drawer(drawer: { edge: Edge; panel: Tool; children: JSX.Element }) {
    const label = () => props.t(`ide.${drawer.panel}`);
    return <>
      <Divider edge={drawer.edge} tool={drawer.panel} />
      <section class={`wb-island wb-drawer wb-drawer-${drawer.edge}`} id={drawerId(drawer.edge)}
        aria-labelledby={`${drawerId(drawer.edge)}-heading`}>
        <div class="wb-drawer-header">
          <span><Icon name={toolDetails[drawer.panel].icon} size={16} />
            <h2 id={`${drawerId(drawer.edge)}-heading`} tabindex="-1">{label()}</h2>
          </span>
          <button type="button" class="wb-icon-button" title={props.t("ide.closePanel", [label()])}
            aria-label={props.t("ide.closePanel", [label()])} onClick={() => {
              const tool = drawer.panel;
              dispatch({ type: "close-tool", edge: drawer.edge });
              document.getElementById(toolId(drawer.edge, tool))?.focus();
            }}><Icon name="close" size={15} /></button>
        </div>
        <div class="wb-drawer-body">{drawer.children}</div>
      </section>
    </>;
  }

  function Welcome() {
    return <div class="wb-welcome">
      <div class="wb-welcome-inner">
        <div class="wb-welcome-mark" aria-hidden="true"><Icon name="code" size={32} /></div>
        <h1>{props.t("ide.welcome")}</h1>
        <p>{props.t("ide.welcomeDescription")}</p>
        <div class="wb-welcome-actions">
          <Button variant="primary" onClick={openProject}><Icon name="folder" size={17} /> {props.t("ide.openFolder")}</Button>
          <Show when={props.onConfigure}><Button variant="secondary" onClick={props.onConfigure}>
            <Icon name="settings" size={16} /> {props.t("ide.configureModels")}
          </Button></Show>
          <Show when={props.onConnect && !props.connected}><Button variant="secondary" onClick={props.onConnect}>
            <Icon name="terminal" size={16} /> {props.t("ide.connectDaemon")}
          </Button></Show>
        </div>
        <Show when={folderError()}><p role="alert" class="wb-folder-error">{props.t("ide.localFolderEmpty")}</p></Show>
        <section class="wb-recent">
          <h2>{props.t("ide.recentProjects")}</h2>
          <Show when={projects().length} fallback={<p>{props.t("ide.noRecent")}</p>}>
            <ul>
              <For each={projects()}>{item => <li><button type="button" onClick={() => selectProject(item.id)}>
                <Icon name="folder" size={17} /><span><strong>{item.name}</strong><Show when={item.path}><small>{item.path}</small></Show></span>
                <Icon name="chevron" size={15} />
              </button></li>}</For>
            </ul>
          </Show>
        </section>
        <Show when={import.meta.env.DEV}><a class="wb-lab-link" href="/?lab=1">{props.t("ide.lab")}</a></Show>
      </div>
    </div>;
  }

  function tabKey(event: KeyboardEvent) {
    if (event.isComposing) return;
    const index = EDITOR_TABS.indexOf(layout().tab);
    const target = event.key === "Home" ? EDITOR_TABS[0] : event.key === "End" ? EDITOR_TABS.at(-1)
      : event.key === "ArrowLeft" ? EDITOR_TABS.at(index - 1)
        : event.key === "ArrowRight" ? EDITOR_TABS[(index + 1) % EDITOR_TABS.length] : undefined;
    if (!target) return;
    event.preventDefault();
    dispatch({ type: "tab", tab: target });
    document.getElementById(tabId(target))?.focus();
  }

  return <div class="wb-shell" data-preset={layout().preset} data-dragging={dragging() ? "true" : undefined}>
    <a class="wb-skip" href="#main-content" onClick={event => { event.preventDefault(); document.getElementById("main-content")?.focus(); }}>{props.t("ide.skip")}</a>
    <input ref={element => { folderInput = element; element.setAttribute("webkitdirectory", ""); }} type="file" multiple hidden
      aria-hidden="true" onChange={event => { selectFiles(event.currentTarget.files); event.currentTarget.value = ""; }} />
    <header class="wb-toolbar" aria-label={props.t("ide.toolbar")}>
      <div class="wb-toolbar-group wb-identify">
        <span class="wb-brand"><span class="wb-brand-icon" aria-hidden="true">K</span><span>Kiana</span></span>
        <label class="wb-select wb-project-select">
          <Icon name="folder" size={15} />
          <span class="wb-visually-hidden">{props.t("ide.project")}</span>
          <select value={project()?.id ?? ""} onChange={event => {
            if (event.currentTarget.value === "open-folder") {
              openProject();
              event.currentTarget.value = project()?.id ?? "";
            } else selectProject(event.currentTarget.value);
          }}>
            <Show when={!project()}><option value="" disabled>{props.t("ide.noProject")}</option></Show>
            <For each={projects()}>{item => <option value={item.id}>{item.name}</option>}</For>
            <option value="open-folder">{props.t("ide.openFolder")}</option>
          </select>
        </label>
        <Show when={!localProject() && props.worktree}>{worktree =>
          <label class="wb-select wb-worktree-select"><Icon name="branch" size={15} />
            <span class="wb-visually-hidden">{props.t("ide.worktree")}</span>
            <select value={worktree()} onChange={event => props.onWorktreeChange?.(event.currentTarget.value)}>
              <For each={[...new Set([worktree(), ...props.worktrees ?? []])]}>{item => <option value={item}>{item}</option>}</For>
            </select>
          </label>
        }</Show>
      </div>
      <div class="wb-toolbar-mission">{typeof props.mission === "function" ? props.mission({ openPlan, openCockpit, openWorks, planOpen }) : props.mission}</div>
      <div class="wb-toolbar-group wb-toolbar-controls">
        {props.toolbarControls}
        <label class="wb-select wb-preset-select" title={props.t("ide.preset")}>
          <Icon name="layout" size={16} />
          <span class="wb-visually-hidden">{props.t("ide.preset")}</span>
          <select value={layout().preset} onChange={event => selectPreset(event.currentTarget.value as WorkbenchPreset)}>
            <For each={PRESETS}>{preset => <option value={preset}>{props.t(`ide.${preset}`)}</option>}</For>
          </select>
        </label>
        <Show when={keymap}>{store => <label class="wb-select" title={props.t("ide.keymap")}>
          <span class="wb-visually-hidden">{props.t("ide.keymap")}</span>
          <select value={store().scheme()} onChange={event => store().setScheme(event.currentTarget.value as KeymapScheme)}>
            <For each={keymapSchemes}>{scheme => <option value={scheme}>{props.t(`ide.keymap.${scheme}`)}</option>}</For>
          </select>
        </label>}</Show>
        <Show when={props.liveSearch} fallback={searchTrigger(() => setSearch(true))}>
          <WorkbenchSearch t={props.t} locale={props.locale} entries={searchItems()} keymap={keymap}
            space={props.liveSearch?.space} connected={props.liveSearch?.connected} revision={props.liveSearch?.revision}
            activePath={props.liveSearch?.activePath} onOpenFile={props.liveSearch?.onOpenFile} onMutated={props.liveSearch?.onMutated}
            onKeymapAction={onKeymapAction}>
            {controls => searchTrigger(() => controls.openEverywhere())}
          </WorkbenchSearch>
        </Show>
        <label class="wb-select wb-settings-select" title={props.t("ide.theme")}>
          <Icon name="settings" size={16} /><span class="wb-visually-hidden">{props.t("ide.theme")}</span>
          <select value={props.theme.id} onChange={event => props.theme.onThemeChange(event.currentTarget.value)}>
            <For each={props.theme.options}>{option => <option value={option.id}>{option.name}</option>}</For>
          </select>
        </label>
        <button class="wb-icon-button" type="button" onClick={() => props.theme.onModeChange(props.theme.mode === "dark" ? "light" : "dark")}
          title={props.t(props.theme.mode === "dark" ? "ide.light" : "ide.dark")}
          aria-label={props.t("ide.colorMode")} aria-pressed={props.theme.mode === "dark"}>
          <Icon name={props.theme.mode === "dark" ? "moon" : "sun"} size={16} />
        </button>
        <label class="wb-select wb-language-select" title={props.t("ide.language")}>
          <Icon name="globe" size={16} /><span class="wb-visually-hidden">{props.t("ide.language")}</span>
          <select value={props.locale} onChange={event => props.onLocaleChange(event.currentTarget.value as Locale)}>
            <option value="en">{props.t("ide.language.en")}</option><option value="zh-CN">{props.t("ide.language.zh-CN")}</option>
          </select>
        </label>
      </div>
    </header>
    <div class="wb-notices">{props.feedback}</div>

    <div class="wb-work-area" data-left={leftOpen()} data-right={rightOpen()}
      style={{ "--wb-left-size": `${size("left")}px`, "--wb-right-size": `${size("right")}px` }}>
      <ToolStrip edge="left" label={props.t("ide.leftTools")} />
      <Show when={leftOpen() && activeTool("left")}>
        {tool => <Drawer edge="left" panel={tool()}><Switch fallback={fallbackPanel()}>
          <Match when={tool() === "projectFiles" && localProject()}>{local =>
            <FileTree directory={local().tree} active={previewFile()} onSelect={showFile} />
          }</Match>
          <Match when={tool() === "projectFiles"}><PanelOutlet render={() => props.projectPanel} /></Match>
          <Match when={tool() === "works"}>
            {(() => {
              const works = createMemo(() => props.worksPanel);
              const fleet = createMemo(() => !commandLayout() ? props.fleetPanel : undefined);
              return <Show when={works() != null || fleet() != null} fallback={fallbackPanel()}>
                {works()}{fleet()}
              </Show>;
            })()}
          </Match>
          <Match when={tool() === "structure"}><PanelOutlet render={() => props.structurePanel} /></Match>
        </Switch></Drawer>}
      </Show>
      <main id="main-content" class="wb-island wb-editor" aria-label={props.t("ide.editor")} tabindex="-1">
        <Show when={hasWorkspace()} fallback={<Welcome />}>
          <Show when={resolvedChildren() == null} fallback={resolvedChildren()}>
            <div class="wb-tabs" role="tablist" aria-label={props.t("ide.tabs")} onKeyDown={tabKey}>
              <For each={EDITOR_TABS}>{tab => <button type="button" id={tabId(tab)} class="wb-tab" role="tab"
                aria-selected={activeTab() === tab} aria-controls={editorPanelId(tab)} tabindex={activeTab() === tab ? 0 : -1}
                onClick={() => dispatch({ type: "tab", tab })}><Icon name={editorIcons[tab]} size={15} />{props.t(`ide.${tab}`)}</button>}</For>
            </div>
            <Show when={commandLayout()}>
              {(() => {
                const flow = createMemo(() => props.cockpitPanel);
                return <Show when={flow() != null}>
                  <div class="wb-command-flow" aria-label={props.t("ide.cockpit")}>{flow()}</div>
                </Show>;
              })()}
            </Show>
            <Show when={sharedEditor()} fallback={<For each={EDITOR_TABS}>{tab => <div id={editorPanelId(tab)}
              class="wb-tab-panel" role="tabpanel" tabindex="0" aria-labelledby={tabId(tab)} hidden={activeTab() !== tab}>
              <Switch fallback={fallbackPanel()}>
                <Match when={tab === "code"}>
                  <Show when={!localProject()} fallback={localPreview()}>
                    <PanelOutlet render={() => props.codePanel} fallback={localPreview} />
                  </Show>
                </Match>
                <Match when={tab === "diff"}><PanelOutlet render={() => props.diffPanel} /></Match>
                <Match when={tab === "review"}><PanelOutlet render={() => props.reviewPanel} /></Match>
              </Switch>
            </div>}</For>}>
              {render => <div id={editorPanelId(activeTab())} class="wb-tab-panel" role="tabpanel" tabindex="0"
                aria-labelledby={tabId(activeTab())}>
                {render()(activeTab)}
                <Show when={props.sharedChangesPanel != null}>
                  <div class="wb-changes-diff-dock" ref={setChangesDiffDock} hidden={activeTab() !== "diff"} />
                </Show>
              </div>}
            </Show>
          </Show>
        </Show>
      </main>
      <Show when={rightOpen() && activeTool("right")}>
        {tool => <Drawer edge="right" panel={tool()}><Switch fallback={fallbackPanel()}>
          <Match when={tool() === "cockpit" && commandLayout()}>
            {(() => {
              const fleet = createMemo(() => props.fleetPanel);
              const verification = createMemo(() => (activeTool("bottom") !== "problems" || bottomProblems() != null)
                ? props.verificationPanel : undefined);
              const context = createMemo(() => activeTool("bottom") !== "context" ? props.contextPanel : undefined);
              return <Show when={fleet() != null || verification() != null || context() != null} fallback={fallbackPanel()}>
                {fleet()}{verification()}{context()}
              </Show>;
            })()}
          </Match>
          <Match when={tool() === "cockpit" && !commandLayout()}><PanelOutlet render={() => props.cockpitPanel} /></Match>
          <Match when={tool() === "plan"}><PanelOutlet render={() => props.planPanel} /></Match>
          <Match when={tool() === "context"}><PanelOutlet render={() => props.contextPanel} /></Match>
          <Match when={tool() === "inbox"}><PanelOutlet render={() => props.inboxPanel} /></Match>
        </Switch></Drawer>}
      </Show>
      <ToolStrip edge="right" label={props.t("ide.rightTools")} />
    </div>

    <div class="wb-bottom-area" style={{ "--wb-bottom-size": `${size("bottom")}px` }}>
      <Show when={activeTool("bottom")}>
        {tool => <Drawer edge="bottom" panel={tool()}><Switch fallback={fallbackPanel()}>
          <Match when={tool() === "problems"}>
            <Show when={bottomProblems() != null} fallback={<PanelOutlet render={() => props.verificationPanel} />}>
              {bottomProblems()}
            </Show>
          </Match>
          <Match when={tool() === "changes" && props.sharedChangesPanel != null}><div ref={setChangesBottomDock} /></Match>
          <Match when={tool() === "changes"}><PanelOutlet render={() => props.changesPanel} /></Match>
          <Match when={tool() === "terminal"}><PanelOutlet render={() => props.terminalPanel} /></Match>
          <Match when={tool() === "context"}><PanelOutlet render={() => props.contextPanel} /></Match>
        </Switch></Drawer>}
      </Show>
      <ToolStrip edge="bottom" label={props.t("ide.bottomTools")} />
    </div>
    <footer class="wb-status" aria-label={props.t("ide.status")}>
      <Show when={!props.hideConnectionStatus}>
        <span class="wb-status-connection" data-connected={props.connected} role="status">
          <i aria-hidden="true" />{props.t(props.connected ? "ide.connected" : localProject() ? "ide.local" : "ide.disconnected")}
        </span>
      </Show>
      <Show when={!localProject() && props.worktree}><span><Icon name="branch" size={14} />{props.worktree}</span></Show>
      <div>{props.status}</div>
      <Show when={props.onConfigure}><button type="button" class="wb-icon-button" aria-label={props.t("ide.models.title")}
        title={props.t("ide.models.title")} onClick={props.onConfigure}><Icon name="settings" size={15} /></button></Show>
    </footer>
    <Show when={!keymap}>
      <SearchEverywhere open={searchOpen()} onOpenChange={setSearch} entries={searchItems()} t={props.t} />
    </Show>
    <Show when={props.sharedChangesPanel}>
      <div hidden ref={setChangesParking} />
      <Show when={changesVisited()}>
        <Portal mount={changesMount()}>{props.sharedChangesPanel?.()}</Portal>
      </Show>
    </Show>
  </div>;
}
