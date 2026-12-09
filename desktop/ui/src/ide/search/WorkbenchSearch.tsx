/** Composes workspace search modes and search-everywhere actions in the workbench. */

import { createSignal, onCleanup, onMount } from "solid-js";
import type { JSX } from "solid-js";
import type { SpaceInfo } from "../../api/kianaWire.ts";
import { bindKeymap, createKeymapStore } from "../../state/keymapStore.ts";
import type { KeymapAction, KeymapStore } from "../../state/keymapStore.ts";
import type { Translator } from "../../i18n/index.ts";
import { SearchEverywhere } from "./SearchEverywhere.tsx";
import type { OpenSearchFile, SearchEntry, SearchTab } from "./SearchEverywhere.tsx";
import { WorkspaceSearch } from "./WorkspaceSearch.tsx";
import type { WorkspaceSearchMode } from "./WorkspaceSearch.tsx";
import type { IdeTransport } from "./ideTransport.ts";
import { searchLabels } from "./searchLabels.ts";

interface SearchControls {
  keymap: KeymapStore;
  openEverywhere(category?: SearchTab): void;
  openWorkspace(mode?: WorkspaceSearchMode): void;
}

/** Active workspace, navigation callbacks, and search state. */
export interface WorkbenchSearchProps {
  t: Translator;
  entries: readonly SearchEntry[];
  space?: Pick<SpaceInfo, "space_id" | "root_path" | "trusted">;
  connected?: boolean;
  revision?: number;
  activePath?: string;
  locale?: string;
  onOpenFile?: OpenSearchFile;
  onMutated?(spaceId: string): void;
  onKeymapAction?(action: KeymapAction): boolean | void;
  keymap?: KeymapStore;
  transport?: IdeTransport;
  children?(controls: SearchControls): JSX.Element;
}

/** Renders the search surfaces for the current workbench workspace. */
export function WorkbenchSearch(props: WorkbenchSearchProps) {
  const keymap = props.keymap ?? createKeymapStore();
  const [open, setOpen] = createSignal<"everywhere" | "workspace">();
  const [category, setCategory] = createSignal<SearchTab>("All");
  const [mode, setMode] = createSignal<WorkspaceSearchMode>("find");
  let opener: HTMLElement | undefined;
  const entries = (): readonly SearchEntry[] => {
    const labels = searchLabels(props.locale);
    const replaceShortcut = keymap.scheme() === "vscode" ? "Ctrl/⌘+Shift+H" : "Ctrl/⌘+Shift+R";
    return [...props.entries,
      { id: "workspace.find", category: "Actions", label: labels.find, detail: "Ctrl/⌘+Shift+F", onSelect: () => openWorkspace() },
      { id: "workspace.replace", category: "Actions", label: labels.replace, detail: replaceShortcut, onSelect: () => openWorkspace("replace") },
    ];
  };

  function rememberOpener() {
    if (!open() && document.activeElement instanceof HTMLElement) opener = document.activeElement;
  }

  function openEverywhere(next: SearchTab = "All") {
    rememberOpener();
    setCategory(next);
    setOpen("everywhere");
  }

  function openWorkspace(next: WorkspaceSearchMode = "find") {
    rememberOpener();
    setMode(next);
    setOpen("workspace");
  }

  function close(source: "everywhere" | "workspace") {
    if (open() !== source) return;
    setOpen(undefined);
    const previous = opener;
    opener = undefined;
    queueMicrotask(() => { if (!open() && previous?.isConnected) previous.focus(); });
  }

  function dispatch(action: KeymapAction) {
    switch (action) {
      case "search.everywhere": openEverywhere(); return true;
      case "search.files": openEverywhere("Files"); return true;
      case "search.actions": openEverywhere("Actions"); return true;
      case "workspace.find": openWorkspace(); return true;
      case "workspace.replace": openWorkspace("replace"); return true;
      default: {
        if (open()) return false;
        if (props.onKeymapAction) return props.onKeymapAction(action);
        return action.startsWith("layout.");
      }
    }
  }

  onMount(() => onCleanup(bindKeymap(window, keymap, dispatch)));

  return <>
    {props.children?.({ keymap, openEverywhere, openWorkspace })}
    <SearchEverywhere open={open() === "everywhere"} onOpenChange={next => { if (!next) close("everywhere"); }}
      entries={entries()} initialCategory={category()} t={props.t} locale={props.locale} space={props.space}
      connected={props.connected} revision={props.revision} activePath={props.activePath} onOpenFile={props.onOpenFile} transport={props.transport} />
    <WorkspaceSearch open={open() === "workspace"} onOpenChange={next => { if (!next) close("workspace"); }} mode={mode()} onModeChange={setMode}
      spaceId={props.space?.space_id} connected={props.connected} revision={props.revision} locale={props.locale} onOpenFile={props.onOpenFile}
      transport={props.transport} onMutated={props.onMutated} />
  </>;
}
