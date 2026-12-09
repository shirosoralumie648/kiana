/** Workspace text search and replacement preview with file navigation. */

import { Toast, toaster } from "@kobalte/core/toast";
import { createEffect, createMemo, createSignal, createUniqueId, For, on, onCleanup, Show } from "solid-js";
import type { FileReadResponse } from "../../api/kianaWire.ts";
import { DaemonError } from "../../api/kianaWire.ts";
import { Button, Dialog, Icon } from "../../kit/index.ts";
import { ideSpaceRoute, requestIde } from "./ideTransport.ts";
import type { IdeTransport } from "./ideTransport.ts";
import type { OpenSearchFile } from "./SearchEverywhere.tsx";
import { searchLabels } from "./searchLabels.ts";
import {
  applyWorkspaceReplace, previewWorkspaceReplace, searchWorkspace, undoWorkspaceReplace, workspaceMatchParts, WORKSPACE_SEARCH_LIMIT,
} from "./searchRequests.ts";
import type { WorkspaceFileMatches, WorkspaceMatch, WorkspaceReplacePreview } from "./searchRequests.ts";
import "./search.css";

/** Find-only or find-and-replace view. */
export type WorkspaceSearchMode = "find" | "replace";

interface WorkspaceSearchProps {
  open: boolean;
  onOpenChange(open: boolean): void;
  mode: WorkspaceSearchMode;
  onModeChange(mode: WorkspaceSearchMode): void;
  spaceId?: string;
  connected?: boolean;
  revision?: number;
  locale?: string;
  onOpenFile?: OpenSearchFile;
  onMutated?(spaceId: string): void;
  transport?: IdeTransport;
}

type Labels = ReturnType<typeof searchLabels>;

function errorLabel(error: unknown, labels: Labels, undo = false): string {
  if (!(error instanceof DaemonError)) return labels.failed;
  if (error.code === "E_ETAG_CONFLICT") return undo ? labels.undoConflict : labels.conflict;
  if (error.code === "E_REPLACE_LIMIT") return labels.replaceLimit;
  if (error.code === "E_NOT_FOUND" && undo) return labels.undoExpired;
  return typeof error.details.message === "string" ? error.details.message : labels.failed;
}

function MatchLine(props: {
  path: string;
  match: WorkspaceMatch;
  spaceId: string;
  labels: Labels;
  transport: IdeTransport;
  onOpenFile?: OpenSearchFile;
}) {
  const [expanded, setExpanded] = createSignal(false);
  const [context, setContext] = createSignal<readonly { line: number; content: string }[]>();
  const [failed, setFailed] = createSignal(false);
  const row = createMemo(() => workspaceMatchParts(props.match));
  const id = createUniqueId();

  createEffect(() => {
    if (!expanded()) return;
    const line = props.match.line;
    const controller = new AbortController();
    onCleanup(() => controller.abort());
    setFailed(false);
    setContext(undefined);
    void props.transport<FileReadResponse>(ideSpaceRoute(props.spaceId, "file", { path: props.path }), { signal: controller.signal })
      .then(file => {
        if (controller.signal.aborted) return;
        const lines = file.content.split(/\r?\n/);
        if (file.encoding !== "utf-8" || line < 1 || line > lines.length) {
          setFailed(true);
          return;
        }
        const first = Math.max(1, line - 2);
        setContext(lines.slice(first - 1, line + 2).map((content, index) => ({ line: first + index, content })));
      }, () => { if (!controller.signal.aborted) setFailed(true); });
  });

  return <li class="u2-workspace-match">
    <div class="u2-workspace-match-row">
      <button type="button" class="u2-match-line" disabled={!props.onOpenFile}
        aria-label={`${props.labels.openLine} ${props.match.line}: ${props.match.preview}`}
        onClick={() => props.onOpenFile?.(props.path, props.match.line, row().column)}>
        <span aria-hidden="true">{props.match.line}</span>
        <code><For each={row().parts}>{part => <Show when={part.matched} fallback={part.text}><mark>{part.text}</mark></Show>}</For></code>
      </button>
      <Button type="button" size="sm" variant="ghost" aria-expanded={expanded()} aria-controls={expanded() ? id : undefined}
        onClick={() => setExpanded(value => !value)}>{props.labels.showContext}</Button>
    </div>
    <Show when={expanded()}>
      <div id={id} class="u2-match-context" aria-busy={!context() && !failed()}>
        <Show when={!failed()} fallback={<p role="status">{props.labels.contextUnavailable}</p>}>
          <Show when={context()} fallback={<p role="status">{props.labels.searching}</p>}>
            <pre><For each={context()}>{line => <span class="u2-context-line" data-current={line.line === props.match.line}>
              <span aria-hidden="true">{line.line}</span><code>{line.content}</code>
            </span>}</For></pre>
          </Show>
        </Show>
      </div>
    </Show>
  </li>;
}

/** Renders text matches and coordinates preview, apply, and undo actions. */
export function WorkspaceSearch(props: WorkspaceSearchProps) {
  const [query, setQuery] = createSignal("");
  const [replacement, setReplacement] = createSignal("");
  const [regex, setRegex] = createSignal(false);
  const [caseSensitive, setCaseSensitive] = createSignal(false);
  const [glob, setGlob] = createSignal("");
  const [matches, setMatches] = createSignal<readonly WorkspaceFileMatches[]>();
  const [searching, setSearching] = createSignal(false);
  const [searchError, setSearchError] = createSignal<unknown>();
  const [replaceError, setReplaceError] = createSignal<unknown>();
  const [preview, setPreview] = createSignal<WorkspaceReplacePreview>();
  const [previewing, setPreviewing] = createSignal(false);
  const [applying, setApplying] = createSignal(false);
  const [localRevision, setLocalRevision] = createSignal(0);
  const regionId = createUniqueId();
  const toastIds = new Set<number>();
  let queryInput: HTMLInputElement | undefined;
  let previewRequest: AbortController | undefined;
  let disposed = false;
  const mode = () => props.mode;
  const isReplace = () => mode() === "replace";
  const selectedSpace = () => props.connected === false ? undefined : props.spaceId;
  const transport = () => props.transport ?? requestIde;
  const labels = () => searchLabels(props.locale);
  const matchCount = createMemo(() => matches()?.reduce((sum, file) => sum + file.matches.length, 0) ?? 0);

  createEffect(() => {
    const space = selectedSpace();
    const q = query();
    const search = { q, regex: !isReplace() && regex(), case: isReplace() || caseSensitive(), glob: glob() || undefined };
    const call = transport();
    props.revision;
    localRevision();
    setMatches(undefined);
    setSearchError(undefined);
    setSearching(false);
    if (!props.open || !space || !q.length) return;
    setSearching(true);
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      void searchWorkspace(call, space, search, controller.signal).then(result => {
        if (!controller.signal.aborted) {
          setMatches(result);
          setSearching(false);
        }
      }, (error: unknown) => {
        if (!controller.signal.aborted) {
          setSearchError(() => error);
          setSearching(false);
        }
      });
    }, 160);
    onCleanup(() => { window.clearTimeout(timer); controller.abort(); });
  });

  function clearPreview() {
    previewRequest?.abort();
    previewRequest = undefined;
    setPreview(undefined);
    setPreviewing(false);
    setReplaceError(undefined);
  }

  createEffect(on([() => props.open, selectedSpace, mode, query, replacement, glob], clearPreview));
  onCleanup(() => {
    disposed = true;
    previewRequest?.abort();
    for (const id of toastIds) toaster.dismiss(id);
  });

  async function reviewReplacement() {
    const space = selectedSpace();
    if (!space || !isReplace() || !query().length || previewing() || applying()) return;
    clearPreview();
    const controller = new AbortController();
    previewRequest = controller;
    setPreviewing(true);
    try {
      const result = await previewWorkspaceReplace(transport(), space, { q: query(), replacement: replacement(), glob: glob() || undefined },
        controller.signal);
      if (!controller.signal.aborted) setPreview(result);
    } catch (error) {
      if (!controller.signal.aborted) setReplaceError(() => error);
    } finally {
      if (!controller.signal.aborted) {
        previewRequest = undefined;
        setPreviewing(false);
      }
    }
  }

  function changed(space: string) {
    if (selectedSpace() === space) setLocalRevision(value => value + 1);
    props.onMutated?.(space);
  }

  function notifyReplacement(call: IdeTransport, space: string, count: number, token: string | undefined) {
    const id = toaster.show(({ toastId }) => {
      const [restored, setRestored] = createSignal(false);
      const [busy, setBusy] = createSignal(false);
      const [failure, setFailure] = createSignal<unknown>();
      const canUndo = () => {
        const error = failure();
        return Boolean(token) && !restored() && !(error instanceof DaemonError && error.code === "E_NOT_FOUND");
      };
      async function undo() {
        if (!token || !canUndo() || busy()) return;
        setBusy(true);
        setFailure(undefined);
        try {
          await undoWorkspaceReplace(call, space, token);
          setRestored(true);
          if (!disposed) changed(space);
        } catch (error) {
          setFailure(() => error);
        } finally {
          setBusy(false);
        }
      }

      return <Toast toastId={toastId} persistent={Boolean(token)} data-kit="toast" data-variant="success"
        translations={{ close: labels().dismiss }}>
        <div class="u2-toast-content">
          <Toast.Title>{restored() ? labels().restored : labels().replaced(count)}</Toast.Title>
          <Show when={failure()}><p role="alert">{errorLabel(failure(), labels(), true)}</p></Show>
          <Show when={canUndo()}><Button type="button" variant="secondary" size="sm" disabled={busy()} onClick={() => void undo()}>
            {labels().undo}
          </Button></Show>
        </div>
        <Toast.CloseButton data-kit="button" data-variant="ghost" data-size="icon" aria-label={labels().dismiss}
          onClick={() => toastIds.delete(toastId)}><Icon name="close" /></Toast.CloseButton>
      </Toast>;
    }, { region: regionId });
    toastIds.add(id);
  }

  async function confirmReplacement() {
    const current = preview();
    if (!current?.files.length || !isReplace() || selectedSpace() !== current.spaceId || applying()) return;
    const call = transport();
    setApplying(true);
    setReplaceError(undefined);
    try {
      const result = await applyWorkspaceReplace(call, current);
      if (!disposed) {
        if (preview() === current) {
          setPreview(undefined);
          if (props.open && isReplace() && selectedSpace() === current.spaceId) props.onOpenChange(false);
        }
        changed(current.spaceId);
        notifyReplacement(call, current.spaceId, result.replacements, result.undo_token);
      }
    } catch (error) {
      if (!disposed && preview() === current) {
        setPreview(undefined);
        setReplaceError(() => error);
      }
    } finally {
      if (!disposed) setApplying(false);
    }
  }

  return <>
    <Dialog open={props.open} onOpenChange={props.onOpenChange} title={isReplace() ? labels().replace : labels().find}
      closeLabel={labels().dismiss} class="u2-workspace-dialog" onOpenAutoFocus={event => { event.preventDefault(); queryInput?.focus(); }}>
      <div class="u2-workspace-search">
        <div role="group" class="u2-workspace-controls" aria-label={labels().find}>
          <Button type="button" size="sm" variant={isReplace() ? "secondary" : "primary"} aria-pressed={!isReplace()}
            onClick={() => props.onModeChange("find")}>{labels().find}</Button>
          <Button type="button" size="sm" variant={isReplace() ? "primary" : "secondary"} aria-pressed={isReplace()}
            onClick={() => props.onModeChange("replace")}>{labels().replace}</Button>
        </div>
        <form class="u2-workspace-filters" onSubmit={event => { event.preventDefault(); if (isReplace()) void reviewReplacement(); }}>
          <label>{labels().query}<input ref={queryInput} value={query()} spellcheck={false}
            onInput={event => setQuery(event.currentTarget.value)} /></label>
          <Show when={isReplace()}><label>{labels().replacement}<input value={replacement()} spellcheck={false}
            onInput={event => setReplacement(event.currentTarget.value)} /></label></Show>
          <label>{labels().glob}<input value={glob()} placeholder={labels().globExample} spellcheck={false}
            onInput={event => setGlob(event.currentTarget.value)} /></label>
          <Show when={!isReplace()} fallback={<p class="u2-search-hint">{labels().literalReplace}</p>}>
            <div class="u2-workspace-controls">
              <label><input type="checkbox" checked={regex()} onChange={event => setRegex(event.currentTarget.checked)} />{labels().regex}</label>
              <label><input type="checkbox" checked={caseSensitive()} onChange={event => setCaseSensitive(event.currentTarget.checked)} />{labels().caseSensitive}</label>
            </div>
          </Show>
          <Show when={isReplace()}><div class="u2-workspace-controls">
            <Button type="submit" variant="primary" disabled={!selectedSpace() || !query().length || previewing() || applying()}>
              {labels().preview}
            </Button>
            <Show when={previewing()}><span role="status">{labels().previewing}</span></Show>
          </div></Show>
        </form>

        <Show when={!selectedSpace()}><p role="status">{labels().offline}</p></Show>
        <Show when={searching()}><p role="status">{labels().searching}</p></Show>
        <Show when={searchError()}><p role="alert">{errorLabel(searchError(), labels())}</p></Show>
        <Show when={replaceError()}><p role="alert">{errorLabel(replaceError(), labels())}</p></Show>

        <Show when={preview()} keyed>{review => <section class="u2-replace-preview" aria-label={labels().preview}>
          <Show when={review.files.length} fallback={<p role="status">{labels().noChanges}</p>}>
            <h3>{labels().previewCount(review.replacements)}</h3>
            <For each={review.files}>{file => <details open>
              <summary><code>{file.path}</code> <small>{labels().previewCount(file.replacements)}</small></summary>
              <pre><code>{file.patch}</code></pre>
            </details>}</For>
            <Button type="button" variant="danger" disabled={applying()} onClick={() => void confirmReplacement()}>
              {applying() ? labels().applying : labels().confirm}
            </Button>
          </Show>
        </section>}</Show>

        <Show when={!preview() && matches() !== undefined}>
          <Show when={matchCount()} fallback={<p role="status">{labels().noMatches}</p>}>
            <p role="status">{labels().results(matchCount())}</p>
            <Show when={matchCount() >= WORKSPACE_SEARCH_LIMIT}><p class="u2-search-hint">{labels().changeSearch}</p></Show>
            <For each={matches()}>{file => <details open class="u2-workspace-file-results">
              <summary><code>{file.path}</code> <small>{labels().results(file.matches.length)}</small></summary>
              <ul><For each={file.matches}>{match => <MatchLine path={file.path} match={match} spaceId={selectedSpace() ?? ""}
                labels={labels()} transport={transport()} onOpenFile={props.onOpenFile && ((...args) => {
                  props.onOpenChange(false);
                  props.onOpenFile?.(...args);
                })} />}</For></ul>
            </details>}</For>
          </Show>
        </Show>
      </div>
    </Dialog>
    <Toast.Region regionId={regionId} aria-label={labels().replace} data-kit="toast-region" limit={10}>
      <Toast.List data-kit="toast-list" />
    </Toast.Region>
  </>;
}
