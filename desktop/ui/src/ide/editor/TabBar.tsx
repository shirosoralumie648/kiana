/** Editor tabs and drag-and-drop controls for moving files between groups. */

import { For } from "solid-js";
import { createTranslator } from "../../i18n/index.ts";
import type { MessageKey } from "../../i18n/index.ts";
import { Icon } from "../../kit";
import type { Translator } from "../../i18n/index.ts";
import type { SplitDirection } from "./editorLayout.ts";

const fallbackTranslator = createTranslator("en");

/** File path and state displayed in an editor tab. */
export interface FileTab {
  path: string;
  pinned: boolean;
}

/** Data transfer format for dragged workbench editor tabs. */
export const editorTabDragType = "application/x-kiana-editor-tab";

/** Renders file tabs and handles selection, closing, and dragging. */
export function TabBar(props: {
  id: string;
  tabs: readonly FileTab[];
  active?: string;
  unsaved: (path: string) => boolean;
  onActivate: (path: string) => void;
  onClose: (path: string) => void;
  onPin: (path: string) => void;
  onDrag: (path?: string) => void;
  onSplit: (direction: SplitDirection) => void;
  onSymbols: () => void;
  symbolsAvailable: boolean;
  t?: Translator;
}) {
  const t: Translator = (key, args) => props.t ? props.t(key, args) : fallbackTranslator.t(key as MessageKey, args);
  const ordered = () => [...props.tabs.filter(tab => tab.pinned), ...props.tabs.filter(tab => !tab.pinned)];
  const tabId = (path: string) => fileTabId(props.id, path);
  return <div class="editor-tab-bar">
    <div class="editor-tab-list" role="tablist" aria-label={t("ide.editor.open_files")} onKeyDown={event => {
      if (!(event.target instanceof HTMLElement) || event.target.getAttribute("role") !== "tab") return;
      const tabs = ordered();
      const current = tabs.findIndex(tab => tab.path === props.active);
      const index = event.key === "Home" ? 0 : event.key === "End" ? tabs.length - 1
        : event.key === "ArrowLeft" ? (current + tabs.length - 1) % tabs.length
          : event.key === "ArrowRight" ? (current + 1) % tabs.length : -1;
      const tab = tabs[index];
      if (!tab) return;
      event.preventDefault();
      props.onActivate(tab.path);
      document.getElementById(tabId(tab.path))?.focus();
    }}>
      <For each={ordered()}>{tab => {
        const name = tab.path.split("/").at(-1) ?? tab.path;
        return <div class="editor-file-tab" data-active={props.active === tab.path}
          draggable={true} onDragStart={event => {
            if (!event.dataTransfer) return;
            event.dataTransfer.effectAllowed = "copy";
            event.dataTransfer.setData(editorTabDragType, tab.path);
            props.onDrag(tab.path);
          }} onDragEnd={() => props.onDrag()} onAuxClick={event => {
            if (event.button !== 1) return;
            event.preventDefault();
            props.onClose(tab.path);
          }}>
          <button type="button" role="tab" aria-selected={props.active === tab.path}
            aria-controls={`${tabId(tab.path)}-panel`} id={tabId(tab.path)} title={tab.path}
            tabIndex={props.active === tab.path ? 0 : -1} onClick={() => props.onActivate(tab.path)}>
            <span>{name}</span><span class="editor-tab-dirty" title={t("ide.live.file.dirty")}>{props.unsaved(tab.path) ? "●" : ""}</span>
          </button>
          <button type="button" aria-label={t(tab.pinned ? "ide.editor.unpin_file" : "ide.editor.pin_file", [name])} aria-pressed={tab.pinned}
            title={t(tab.pinned ? "ide.editor.unpin" : "ide.editor.pin")} onClick={() => props.onPin(tab.path)}>
            <Icon name="pin" size={13} />
          </button>
          <button type="button" aria-label={t("ide.editor.close_file", [name])} title={t("ide.close")} disabled={tab.pinned}
            onClick={() => props.onClose(tab.path)}><Icon name="close" size={13} /></button>
        </div>;
      }}</For>
    </div>
    <div class="editor-tab-tools" role="group" aria-label={t("ide.editor.groups")}>
      <button type="button" disabled={!props.symbolsAvailable} onClick={props.onSymbols}>{t("ide.editor.workspace_symbols")}</button>
      <button type="button" disabled={!props.active} onClick={() => props.onSplit("side-by-side")}>{t("ide.editor.split_right")}</button>
      <button type="button" disabled={!props.active} onClick={() => props.onSplit("stacked")}>{t("ide.editor.split_down")}</button>
    </div>
  </div>;
}

/** Builds a tab ID scoped to an editor group and file path. */
export function fileTabId(group: string, path: string) {
  return `${group}-${encodeURIComponent(path)}`;
}
