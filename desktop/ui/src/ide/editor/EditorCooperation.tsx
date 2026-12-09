/** Editor collaboration actions and display for steering and agent file activity. */

import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import type { editor } from "monaco-editor";
import type { AgentFileHunk } from "../../api/kianaWire.ts";
import { createTranslator } from "../../i18n/index.ts";
import type { MessageKey } from "../../i18n/index.ts";
import type { Translator } from "../../i18n/index.ts";
import { agentGutterDecorations, selectionAnchor } from "./editorAnchors.ts";
import type { FileRangeAnchor } from "./editorAnchors.ts";

const fallbackTranslator = createTranslator("en");

/** Optional live collaboration callbacks available to editor surfaces. */
export interface EditorCollaboration {
  onReference?: (text: string, anchor: FileRangeAnchor) => void;
  onSteer?: (text: string, anchor: FileRangeAnchor) => Promise<unknown>;
  onRevertHunk?: (path: string, etag: string, hunk: AgentFileHunk) => Promise<unknown>;
  decisionSummary?: (id: string) => string | undefined;
}

type Target = { anchor: FileRangeAnchor; text: string; top: number; left: number };
type Note = { anchor: FileRangeAnchor; kind: "rewrite" | "comment" };

/** Displays file-level collaboration controls and forwards steering actions. */
export function EditorCooperation(props: {
  path: string;
  view?: editor.IStandaloneCodeEditor;
  hunks: readonly AgentFileHunk[];
  stale: boolean;
  etag: string;
  canMutate: boolean;
  actions: EditorCollaboration;
  t?: Translator;
}) {
  const t: Translator = (key, args) => props.t ? props.t(key, args) : fallbackTranslator.t(key as MessageKey, args);
  const [selection, setSelection] = createSignal<Target>();
  const [hover, setHover] = createSignal<{ hunks: readonly AgentFileHunk[]; top: number }>();
  const [note, setNote] = createSignal<Note>();
  const [sending, setSending] = createSignal(false);
  const [error, setError] = createSignal<string>();
  let hoverTimer: ReturnType<typeof setTimeout> | undefined;

  function clearHover(delay = 0) {
    clearTimeout(hoverTimer);
    if (delay) hoverTimer = setTimeout(() => setHover(undefined), delay);
    else setHover(undefined);
  }

  createEffect(() => {
    const view = props.view;
    const model = view?.getModel();
    if (!view || !model) return;
    const decorations = view.createDecorationsCollection();
    const refresh = () => decorations.set(agentGutterDecorations(props.hunks, model.getLineCount(), props.stale)
      .map(({ range, options }) => ({ range, options })));
    refresh();
    const changes = model.onDidChangeContent(refresh);
    onCleanup(() => { changes.dispose(); decorations.clear(); });
  });

  createEffect(() => {
    const view = props.view;
    if (!view) return;
    function updateSelection() {
      const range = view?.getSelection();
      const anchor = range && selectionAnchor(props.path, range);
      const position = range && view?.getScrolledVisiblePosition(range.getEndPosition());
      const text = range && view?.getModel()?.getValueInRange(range);
      setSelection(anchor && position && text ? {
        anchor, text, top: Math.max(0, position.top - 36),
        left: Math.max(8, Math.min(position.left, (view?.getLayoutInfo().width ?? 0) - 260)),
      } : undefined);
    }
    const subscriptions = [
      view.onDidChangeCursorSelection(updateSelection),
      view.onDidScrollChange(updateSelection),
      view.onMouseMove(event => {
        const line = event.target.position?.lineNumber;
        if (!line || !event.target.element?.closest(".margin-view-overlays, .glyph-margin-widgets")) {
          clearHover(150);
          return;
        }
        const hunks = props.hunks.filter(item => item && line >= item.start_line && line <= item.end_line);
        const position = view.getScrolledVisiblePosition({ lineNumber: line, column: 1 });
        if (hunks.length && position) {
          clearTimeout(hoverTimer);
          setHover({ hunks, top: Math.min(position.top, view.getLayoutInfo().height - 100) });
        } else clearHover(150);
      }),
      view.onMouseLeave(() => clearHover(150)),
    ];
    updateSelection();
    onCleanup(() => {
      for (const subscription of subscriptions) subscription.dispose();
      clearHover();
      setSelection(undefined);
    });
  });

  function beginNote(kind: Note["kind"], anchor: FileRangeAnchor) {
    if (!props.actions.onSteer || sending()) return;
    setError(undefined);
    clearHover();
    setNote({ kind, anchor });
  }

  function reference(target: Target) {
    props.actions.onReference?.(target.text, target.anchor);
  }

  async function perform(action: () => Promise<unknown>, onSuccess?: () => void) {
    if (sending()) return;
    setError(undefined);
    setSending(true);
    try { await action(); onSuccess?.(); }
    catch { setError(t("ide.editor.action_failed")); }
    finally { setSending(false); }
  }

  return <div class="editor-cooperation" onKeyDown={event => {
    if (event.key === "Escape") { setNote(undefined); clearHover(); }
  }}>
    <Show when={props.view}>{view => {
      createEffect(() => {
        const node = view().getDomNode();
        const keydown = (event: KeyboardEvent) => {
          const target = selection();
          if (!target || !(event.metaKey || event.ctrlKey) || event.altKey) return;
          const key = event.key.toLowerCase();
          if (key === "l" && !event.shiftKey && props.actions.onReference) reference(target);
          else if (key === "i" && !event.shiftKey && props.actions.onSteer) beginNote("rewrite", target.anchor);
          else if (key === "m" && event.shiftKey && props.actions.onSteer) beginNote("comment", target.anchor);
          else return;
          event.preventDefault();
          event.stopPropagation();
        };
        node?.addEventListener("keydown", keydown, true);
        onCleanup(() => node?.removeEventListener("keydown", keydown, true));
      });
      return null;
    }}</Show>
    <Show when={!note() && (props.actions.onReference || props.actions.onSteer) && selection()}>{target =>
      <div class="editor-selection-actions" role="group" aria-label={t("ide.editor.selection_actions")}
        style={{ top: `${target().top}px`, left: `${target().left}px` }}>
        <Show when={props.actions.onReference}><button onClick={() => reference(target())}>{t("ide.editor.quote_in_chat")}</button></Show>
        <Show when={props.actions.onSteer}>
          <button onClick={() => beginNote("rewrite", target().anchor)}>{t("ide.editor.rewrite")}</button>
          <button onClick={() => beginNote("comment", target().anchor)}>{t("ide.editor.review_note")}</button>
        </Show>
      </div>
    }</Show>
    <Show when={hover()}>{target =>
      <aside class="editor-gutter-popup" aria-label={t("ide.editor.agent_changes")} style={{ top: `${Math.max(0, target().top)}px` }}
        onMouseEnter={() => clearTimeout(hoverTimer)} onMouseLeave={() => clearHover(150)}>
        <For each={target().hunks}>{hunk => {
          const anchor: FileRangeAnchor = { kind: "file_range", path: props.path, start_line: hunk.start_line, end_line: hunk.end_line };
          const reason = () => hunk.summary ?? (hunk.decision_id && props.actions.decisionSummary?.(hunk.decision_id));
          return <div class="editor-gutter-entry">
            <strong>{[hunk.worker ?? t("ide.editor.agent_default"), hunk.step_label].filter(Boolean).join(" · ")}</strong>
            <Show when={reason()}><div>{reason()}</div></Show>
            <button disabled={!props.actions.onRevertHunk || !props.canMutate || props.stale || sending()}
              onClick={() => props.actions.onRevertHunk && void perform(() => props.actions.onRevertHunk!(props.path, props.etag, hunk), () => clearHover())}>
              {t("ide.editor.revert_hunk")}
            </button>
            <Show when={props.actions.onSteer}><button onClick={() => beginNote("comment", anchor)}>{t("ide.editor.review_note")}</button></Show>
          </div>;
        }}</For>
      </aside>
    }</Show>
    <Show when={note()}>{target => <form class="editor-note" onSubmit={event => {
      event.preventDefault();
      const message = String(new FormData(event.currentTarget).get("note") ?? "").trim();
      if (!message || !props.actions.onSteer) return;
      const { kind, anchor } = target();
      void perform(() => props.actions.onSteer!(kind === "rewrite" ? `Rewrite the selected code. ${message}` : message, anchor),
        () => setNote(undefined));
    }}>
      <label>{t(target().kind === "rewrite" ? "ide.editor.request_rewrite" : "ide.editor.review_note")}
        <textarea name="note" required rows={3} autofocus />
      </label>
      <button type="submit" disabled={sending()}>{t("ide.editor.send_to_kiana")}</button>
      <button type="button" disabled={sending()} onClick={() => setNote(undefined)}>{t("cockpit.cancel")}</button>
    </form>}</Show>
    <Show when={error()}>{message => <p class="editor-cooperation-error" role="alert">{message()}</p>}</Show>
  </div>;
}
