/** Binds a workspace file buffer to the editor, preview, or merge view. */

import { createEffect, createMemo, createSignal, For, onCleanup, Show, untrack } from "solid-js";
import type { editor } from "monaco-editor";
import type { LspBridge, LspDiagnostic, LspDocumentSymbol } from "../../api/lspBridge.ts";
import { previewReason } from "../../state/editorStore.ts";
import type { createEditorStore } from "../../state/editorStore.ts";
import type { Translator } from "../../i18n/index.ts";
import { symbolBreadcrumbs, symbolPosition } from "../panels/StructurePanel.tsx";
import { EditorCooperation } from "./EditorCooperation.tsx";
import type { EditorCollaboration } from "./EditorCooperation.tsx";
import { MonacoHost } from "./MonacoHost.tsx";
import { MonacoMerge } from "./MonacoMerge.tsx";

/** Workspace path and optional caret location. */
export type EditorLocation = { path: string; line?: number; column?: number };

/** Renders the active file with its save, conflict, and collaboration state. */
export function FileBufferView(props: {
  path: string;
  store: ReturnType<typeof createEditorStore>;
  bridge: LspBridge;
  trusted: boolean;
  active: boolean;
  connected: boolean;
  mode: "light" | "dark";
  reveal?: { line: number; column?: number };
  symbols?: readonly LspDocumentSymbol[];
  diagnostics?: readonly LspDiagnostic[];
  actions: EditorCollaboration;
  managedKeymap?: boolean;
  onView?: (view: editor.IStandaloneCodeEditor | undefined) => void;
  onFocus: () => void;
  onMergeDirty: (dirty: boolean) => void;
  onOpen: (path: string, line: number, column: number) => boolean;
  openEditTargets: (paths: readonly string[], signal: AbortSignal) => Promise<void>;
  t: Translator;
}) {
  const [cursor, setCursor] = createSignal({ line: 1, column: 1 });
  const [reveal, setReveal] = createSignal<{ line: number; column?: number }>();
  const [view, setView] = createSignal<editor.IStandaloneCodeEditor>();
  const [merge, setMerge] = createSignal<{ etag: string; base: string; disk: string; local: string; draft: string }>();
  const file = createMemo(() => props.store.files().get(props.path));
  const buffer = () => file()?.buffer;
  const disk = () => {
    const item = buffer();
    return item?.kind === "conflict" ? item.disk : undefined;
  };
  const reason = () => { const item = buffer(); return item && previewReason(item.base); };
  const lspLanguage = createMemo(() => {
    const item = buffer();
    return props.trusted && item && !previewReason(item.base) ? item.base.language_id || "plaintext" : undefined;
  });
  // Monaco reads these during its own editor and language-provider callbacks.
  const active = createMemo(() => props.active && !merge());
  const semanticReady = createMemo(() => props.connected && buffer()?.kind !== "conflict" && !reason());
  const diskEditable = () => { const item = disk()?.file; return !!item && !previewReason(item); };
  const canSave = () => props.connected && buffer()?.kind === "dirty" && !reason() && !file()?.saving;
  const breadcrumbs = () => symbolBreadcrumbs(props.symbols, cursor().line, cursor().column);
  const comparisonNeedsRefresh = () => {
    const compare = merge();
    return !!compare && (compare.etag !== disk()?.etag || compare.local !== buffer()?.text);
  };
  createEffect(() => setReveal(props.reveal));
  createEffect(() => {
    const language = lspLanguage();
    if (language) onCleanup(props.bridge.trackDocument(props.path, language, untrack(() => buffer()!.text)));
  });
  createEffect(() => {
    const compare = merge();
    props.onMergeDirty(!!compare && compare.draft !== compare.local);
  });

  function openComparison(draft?: string) {
    const item = buffer();
    if (item?.kind !== "conflict" || !diskEditable()) return;
    setMerge({ etag: item.disk.etag, base: item.base.content, disk: item.disk.content,
      local: item.text, draft: draft ?? item.text });
  }

  function resolve(choice: "disk" | "local" | { text: string }) {
    const current = disk();
    if (current) props.store.resolve(props.path, current.etag, choice);
    setMerge(undefined);
  }

  return <div class="editor-buffer">
    <nav class="editor-breadcrumb" aria-label={props.t("ide.editor.breadcrumb")}>
      <span>{props.path.split("/").join(" / ")}</span>
      <For each={breadcrumbs()}>{symbol => <button type="button" onClick={() => setReveal(symbolPosition(symbol))}>{symbol.name}</button>}</For>
      <Show when={buffer()?.kind !== "clean" && buffer()}><small>{props.t("ide.live.file.dirty")}</small></Show>
      <Show when={reason()}>{value => <small>{props.t("ide.live.file.preview_only")} · {props.t(value() === "large" ? "ide.editor.large_file" : "ide.editor.binary_file")}</small>}</Show>
      <button type="button" class="editor-save" disabled={!canSave()} onClick={() => void props.store.save(props.path)}>{props.t("ide.live.file.save")}</button>
    </nav>
    <Show when={disk()}>
      <div class="editor-conflict" role="status">
        <span>{props.t("ide.live.file.conflict")}</span>
        <button type="button" disabled={!!merge() || !disk()?.file} onClick={() => resolve("disk")}>{props.t("ide.live.file.use_disk")}</button>
        <button type="button" disabled={!!merge() || !diskEditable()} onClick={() => resolve("local")}>{props.t("ide.live.file.keep_draft")}</button>
        <button type="button" disabled={!!merge() || !diskEditable()} onClick={() => openComparison()}>{props.t("ide.editor.compare_merge")}</button>
      </div>
    </Show>
    <Show when={file()?.readError}><p class="editor-message" role="status">{props.t("ide.fileUnavailable")}{" "}
      <button type="button" disabled={!props.connected} onClick={() => void props.store.refresh(props.path)}>{props.t("ide.editor.retry")}</button>
    </p></Show>
    <Show when={file()?.writeError}><p class="editor-message" role="alert">{props.t("ide.live.file.save_failed")}</p></Show>
    <Show when={file()?.loading}><p class="editor-message" role="status">{props.t("ide.fileLoading")}</p></Show>
    <Show when={buffer()}>
      <div class="editor-view" hidden={!!merge()}>
        <Show when={reason() !== "binary"} fallback={<p class="editor-message">{props.t("ide.live.file.preview_only")}</p>}>
          <MonacoHost modelScope={props.store} path={props.path} text={buffer()!.text} bridge={lspLanguage() ? props.bridge : undefined}
            language={buffer()!.base.language_id ?? undefined} mode={props.mode} active={active()}
            readOnly={!props.connected || !!reason()} semanticReady={semanticReady()}
            reveal={reveal()} diagnostics={props.diagnostics} managedKeymap={props.managedKeymap} onView={view => {
              setView(view);
              props.onView?.(view);
            }}
            onCursor={(line, column) => setCursor({ line, column })} onFocus={props.onFocus}
            onOpenFile={props.onOpen} openEditTargets={props.openEditTargets} onChange={text => props.store.edit(props.path, text)}
            onSave={() => void props.store.save(props.path)} loadingLabel={props.t("ide.editorLoading")} t={props.t} />
          <EditorCooperation path={props.path} view={view()} hunks={file()?.hunks ?? []}
            stale={!!file()?.stale || buffer()?.kind !== "clean" || !!file()?.readError} etag={buffer()!.base.etag}
            canMutate={props.connected && !file()?.saving && !reason()} actions={props.actions} t={props.t} />
        </Show>
      </div>
      <Show when={merge()}>{comparison => <div class="editor-merge" onFocusIn={props.onFocus}>
        <MonacoMerge path={props.path} language={buffer()!.base.language_id ?? undefined}
          base={comparison().base} disk={comparison().disk} text={comparison().draft}
          mode={props.mode} onChange={draft => setMerge(current => current && { ...current, draft })} t={props.t} />
        <div class="editor-merge-controls">
          <Show when={comparisonNeedsRefresh()}>
            <span role="status">{props.t("ide.editor.merge_changed")}</span>
            <button type="button" disabled={!diskEditable()} onClick={() => openComparison(comparison().draft)}>{props.t("ide.editor.merge_refresh")}</button>
          </Show>
          <button type="button" onClick={() => setMerge(undefined)}>{props.t("ide.editor.merge_discard")}</button>
          <button type="button" disabled={comparisonNeedsRefresh()} onClick={() => {
            if (!comparisonNeedsRefresh()) resolve({ text: comparison().draft });
          }}>{props.t("ide.editor.merge_apply")}</button>
        </div>
      </div>}</Show>
    </Show>
  </div>;
}
