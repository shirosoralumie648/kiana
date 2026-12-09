/** Displays workspace changes, diffs, and actions for the active Work. */

import { createEffect, createMemo, createSignal, For, onCleanup, Show, untrack } from "solid-js";
import type { AnnotationSide, DiffLineAnnotation, FileDiff, FileDiffMetadata } from "@pierre/diffs";
import { DaemonError, KianaDaemonClient } from "../../api/kianaClient.ts";
import type { GitDiffFile, GitDiffHunk, GitDiffResponse, GitStatusResponse, SteerAnchor } from "../../api/kianaClient.ts";
import { createTranslator } from "../../i18n/index.ts";
import type { Locale, MessageKey } from "../../i18n/index.ts";
import { Badge, Button, Dialog } from "../../kit/index.ts";
import type { Translator } from "../../i18n/index.ts";
import type { IdeTransport } from "../search/ideTransport.ts";
import { ideSpaceRoute, requestIde } from "../search/ideTransport.ts";

type Scope = "worktree" | "staged";
type Grouping = "logical" | "changelist" | "work";
type HunkAction = "revert" | "stage" | "unstage";
type DiffAnchor = Extract<SteerAnchor, { kind: "diff_hunk" }>;

const hunkLabelKeys: Record<HunkAction, MessageKey> = {
  revert: "ide.changes.hunk.revert",
  stage: "ide.changes.hunk.stage",
  unstage: "ide.changes.hunk.unstage",
};
const appliedLabelKeys: Record<HunkAction, MessageKey> = {
  revert: "ide.changes.hunk.reverted",
  stage: "ide.changes.hunk.staged",
  unstage: "ide.changes.hunk.unstaged",
};
const worktreeActions: readonly HunkAction[] = ["stage", "revert"];
const stagedActions: readonly HunkAction[] = ["unstage"];

interface BlameRange {
  start_line: number;
  end_line: number;
  sha: string;
  author: string;
  timestamp: string;
  summary: string;
}

interface SecretLocation { path: string; line: number }
interface PendingUndo { id: string; label: string }
interface LineTarget { hunkId: string; side: AnnotationSide; line: number }
interface Note extends LineTarget { id: number; scope: Scope; path: string; text: string }
interface ChangesGroup { id: string; title: string; files: readonly GitDiffFile[] }

/** Work identity and change context represented in the diff panel. */
export interface ChangesWork {
  id: string;
  title: string;
}

/** Changed paths, diff data, and commands for the change panel. */
export interface ChangesDiffPanelProps {
  spaceId: string | undefined;
  connected?: boolean;
  revision?: number;
  mode?: "light" | "dark";
  locale?: Locale;
  t?: Translator;
  request?: IdeTransport;
  /** Set only for the Space that owns this foreground session. */
  sessionId?: string;
  worksByPath?: ReadonlyMap<string, readonly ChangesWork[]>;
  verifiedPaths?: ReadonlySet<string>;
  onOpenFile?: (path: string, line?: number) => void;
  onFeedback?: (text: string, anchors: readonly DiffAnchor[]) => Promise<unknown>;
  onMutated?: (spaceId: string) => void;
}

/** Renders file changes and the selected diff with available actions. */
export function ChangesDiffPanel(props: ChangesDiffPanelProps) {
  const translator = createMemo(() => createTranslator(props.locale ?? "en"));
  const t: Translator = (key, args) => props.t ? props.t(key, args) : translator().t(key as MessageKey, args);
  return <Show when={props.spaceId} keyed fallback={<p class="wb-empty">{t("ide.changes.open_workspace")}</p>}>
    {spaceId => <SpaceChanges {...props} spaceId={spaceId} t={t} />}
  </Show>;
}

function SpaceChanges(props: ChangesDiffPanelProps & { spaceId: string; t: Translator }) {
  const [scope, setScope] = createSignal<Scope>("worktree");
  const [grouping, setGrouping] = createSignal<Grouping>("logical");
  const [layout, setLayout] = createSignal<"unified" | "split">("unified");
  const [status, setStatus] = createSignal<GitStatusResponse>();
  const [diff, setDiff] = createSignal<{ scope: Scope; result: GitDiffResponse }>();
  const [refresh, setRefresh] = createSignal(0);
  const [loading, setLoading] = createSignal(true);
  const [busy, setBusy] = createSignal(false);
  const [readError, setReadError] = createSignal<string>();
  const [actionError, setActionError] = createSignal<string>();
  const [notice, setNotice] = createSignal<string>();
  const [undos, setUndos] = createSignal<PendingUndo[]>([]);
  const [notes, setNotes] = createSignal<Note[]>([]);
  const [reviewing, setReviewing] = createSignal(false);
  const [commitOpen, setCommitOpen] = createSignal(false);
  const [message, setMessage] = createSignal("");
  const [selected, setSelected] = createSignal<ReadonlySet<string>>(new Set());
  const [shield, setShield] = createSignal<SecretLocation[]>([]);
  const [commitError, setCommitError] = createSignal<string>();
  const [committing, setCommitting] = createSignal(false);
  const undoTimers = new Map<string, ReturnType<typeof setTimeout>>();
  const daemon = new KianaDaemonClient();
  let noteId = 0;
  let disposed = false;

  const request = () => props.request ?? requestIde;
  const connected = () => props.connected !== false;
  const currentDiff = () => diff()?.scope === scope() ? diff()?.result : undefined;
  const files = createMemo(() => currentDiff()?.groups.flatMap(group => group.files) ?? []);
  const groups = createMemo<readonly ChangesGroup[]>(() => {
    if (grouping() === "logical") return (currentDiff()?.groups ?? []).map(group => ({
      ...group, id: `logical:${group.title}`,
    }));
    const byPath = new Map(files().map(file => [file.path, file]));
    const changelists = status()?.changelists ?? [];
    if (grouping() === "changelist") {
      const result = changelists.filter(list => list.id === scope() || list.work_uid).map(list => ({
        id: `list:${list.id}`,
        title: list.label,
        files: list.files.flatMap(file => byPath.get(file.path) ?? []),
      })).filter(list => list.files.length);
      const seen = new Set(result.flatMap(list => list.files.map(file => file.path)));
      const unlisted = files().filter(file => !seen.has(file.path));
      if (unlisted.length) result.push({ id: "list:unlisted", title: props.t(scope() === "staged" ? "ide.changes.scope_staged" : "ide.changes.scope_worktree"), files: unlisted });
      return result;
    }
    const attributed = new Map<string, ChangesGroup & { files: GitDiffFile[] }>();
    for (const file of files()) {
      const evidence = worksFor(file.path);
      for (const work of evidence.length ? evidence : [{ id: "", title: props.t("ide.changes.unassigned_work") }]) {
        const group = attributed.get(work.id) ?? { id: `work:${work.id}`, title: work.title, files: [] };
        group.files.push(file);
        attributed.set(work.id, group);
      }
    }
    return [...attributed.values()];
  });
  const groupsById = createMemo(() => new Map(groups().map(group => [group.id, group])));
  const canChange = () => connected() && !loading() && !readError() && !busy() && !reviewing();
  const scopeNotes = createMemo(() => notes().filter(note => note.scope === scope()));
  const validNotes = createMemo(() => scopeNotes().filter(note =>
    files().some(file => file.path === note.path && file.hunks.some(hunk => hunk.hunk_id === note.hunkId))));
  const staleNotes = createMemo(() => scopeNotes().filter(note => !validNotes().includes(note)));
  const canComment = () => Boolean(props.onFeedback || props.sessionId);
  const commitFiles = createMemo(() => {
    const paths = new Map<string, string>();
    for (const list of status()?.changelists ?? []) {
      for (const file of list.files) {
        if (list.id === "staged" || !paths.has(file.path)) paths.set(file.path, list.label);
      }
    }
    return [...paths];
  });

  createEffect(() => {
    const activeScope = scope();
    const fetchIde = request();
    props.revision;
    refresh();
    if (!connected()) {
      setLoading(false);
      return;
    }
    const controller = new AbortController();
    const { signal } = controller;
    onCleanup(() => controller.abort());
    setLoading(true);
    setReadError(undefined);
    void Promise.all([
      fetchIde<GitStatusResponse>(ideSpaceRoute(props.spaceId, "git/status"), { signal }),
      fetchIde<GitDiffResponse>(ideSpaceRoute(props.spaceId, "git/diff", { scope: activeScope, group: "logical" }), { signal }),
    ]).then(([nextStatus, result]) => {
      if (signal.aborted) return;
      setStatus(nextStatus);
      setDiff({ scope: activeScope, result });
      setLoading(false);
    }, error => {
      if (signal.aborted) return;
      setReadError(errorText(error, props.t("ide.changes.load_failed")));
      setLoading(false);
    });
  });
  onCleanup(() => {
    disposed = true;
    undoTimers.forEach(timer => clearTimeout(timer));
  });

  function worksFor(path: string): readonly ChangesWork[] {
    const byId = new Map((props.worksByPath?.get(path) ?? []).map(work => [work.id, work]));
    for (const list of status()?.changelists ?? []) {
      if (list.work_uid && !byId.has(list.work_uid) && list.files.some(file => file.path === path)) {
        byId.set(list.work_uid, { id: list.work_uid, title: list.label });
      }
    }
    return [...byId.values()];
  }

  function setUndo(undo: PendingUndo) {
    if (disposed) return;
    if (undos().length >= 10) dismissUndo(undos()[0].id);
    undoTimers.set(undo.id, setTimeout(() => dismissUndo(undo.id), 10_000));
    setUndos(items => [...items, undo]);
  }

  function dismissUndo(id: string) {
    clearTimeout(undoTimers.get(id));
    undoTimers.delete(id);
    setUndos(items => items.filter(item => item.id !== id));
  }

  async function applyHunk(file: GitDiffFile, hunk: GitDiffHunk, action: HunkAction) {
    if (!canChange()) return;
    setBusy(true);
    setNotice(undefined);
    setActionError(undefined);
    try {
      const result = await request()<{ ok: true; undo_id: string }>(ideSpaceRoute(props.spaceId, "git/hunk"), {
        method: "POST", body: { path: file.path, hunk_id: hunk.hunk_id, action },
      });
      setUndo({ id: result.undo_id, label: props.t(appliedLabelKeys[action]) });
      props.onMutated?.(props.spaceId);
    } catch (error) {
      setActionError(errorText(error, props.t("ide.changes.hunk.apply_failed")));
    } finally {
      setRefresh(value => value + 1);
      setBusy(false);
    }
  }

  async function undoHunk(undo: PendingUndo) {
    if (!connected() || busy() || reviewing() || !undos().includes(undo)) return;
    setBusy(true);
    setNotice(undefined);
    setActionError(undefined);
    try {
      await request()<{ ok: true }>(ideSpaceRoute(props.spaceId, "git/undo"), {
        method: "POST", body: { undo_id: undo.id },
      });
      dismissUndo(undo.id);
      setNotice(props.t("ide.changes.hunk.undone"));
      props.onMutated?.(props.spaceId);
    } catch (error) {
      setActionError(errorText(error, props.t("ide.changes.hunk.undo_failed")));
    } finally {
      setRefresh(value => value + 1);
      setBusy(false);
    }
  }

  function addNote(path: string, target: LineTarget, text: string) {
    setNotes(items => [...items, { ...target, id: ++noteId, path, scope: scope(), text }]);
  }

  function removeNote(id: number) {
    setNotes(items => items.filter(note => note.id !== id));
  }

  async function sendFeedback() {
    const sending = validNotes();
    if (!sending.length || !canChange() || !canComment()) return;
    setReviewing(true);
    setNotice(undefined);
    setActionError(undefined);
    const anchorByHunk = new Map<string, DiffAnchor>();
    const lines = sending.map(note => {
      const anchor: DiffAnchor = { kind: "diff_hunk", path: note.path, hunk_id: note.hunkId };
      anchorByHunk.set(JSON.stringify([note.path, note.hunkId]), anchor);
      const side = note.side === "deletions" ? "old" : "new";
      return `${note.path}:${note.line} (${side}, ${note.hunkId})\n${note.text}`;
    });
    const anchors = [...anchorByHunk.values()];
    const text = `Please address these diff review comments.\n\n${lines.join("\n\n")}`;
    try {
      if (props.onFeedback) await props.onFeedback(text, anchors);
      else await daemon.rpc("steer", { session_id: props.sessionId, text, anchors });
      const sent = new Set(sending.map(note => note.id));
      setNotes(items => items.filter(note => !sent.has(note.id)));
      setNotice(props.t("ide.changes.comments_sent"));
    } catch (error) {
      setActionError(errorText(error, props.t("ide.changes.comments_failed")));
    } finally {
      setReviewing(false);
    }
  }

  function openCommit() {
    setSelected(new Set(commitFiles().map(([path]) => path)));
    setShield([]);
    setCommitError(undefined);
    setCommitOpen(true);
  }

  function toggleCommitPath(path: string, checked: boolean) {
    setSelected(current => {
      const next = new Set(current);
      if (checked) next.add(path);
      else next.delete(path);
      return next;
    });
    setShield([]);
  }

  async function commit() {
    const files = [...selected()];
    const text = message();
    if (!canChange() || !files.length || !text.trim()) return;
    const available = new Set(commitFiles().map(([path]) => path));
    const changed = files.filter(path => available.has(path));
    if (changed.length !== files.length) {
      setSelected(new Set(changed));
      setShield([]);
      setCommitError(props.t("ide.changes.commit_mismatch"));
      return;
    }
    setBusy(true);
    setCommitting(true);
    setShield([]);
    setCommitError(undefined);
    setNotice(undefined);
    try {
      const result = await request()<{ ok: true; sha: string }>(ideSpaceRoute(props.spaceId, "git/commit"), {
        method: "POST", body: { message: text, files, run_secret_shield: true },
      });
      undos().forEach(undo => dismissUndo(undo.id));
      setMessage("");
      setCommitOpen(false);
      setNotice(props.t("ide.changes.commit_done", [result.sha.slice(0, 12)]));
      setRefresh(value => value + 1);
      props.onMutated?.(props.spaceId);
    } catch (error) {
      if (error instanceof DaemonError && error.status === 422 && error.code === "E_SECRET_DETECTED") {
        const locations = Array.isArray(error.details.locations) ? error.details.locations.filter(isLocation) : [];
        setShield(locations);
        setCommitError(props.t("ide.changes.commit_secret_blocked"));
      } else {
        setCommitError(errorText(error, props.t("ide.changes.commit_failed")));
        setRefresh(value => value + 1);
      }
    } finally {
      setCommitting(false);
      setBusy(false);
    }
  }

  return <section class="live-diff" aria-label={props.t("ide.changes.title")} aria-busy={loading()}>
    <style>{panelStyles}</style>
    <div class="live-panel-controls">
      <Show when={status()?.branch}>{branch => <code>{branch()}</code>}</Show>
      <label class="wb-select">{props.t("ide.changes.scope")}
        <select value={scope()} disabled={busy()} onChange={event => setScope(event.currentTarget.value as Scope)}>
          <option value="worktree">{props.t("ide.changes.scope_worktree")}</option>
          <option value="staged">{props.t("ide.changes.scope_staged")}</option>
        </select>
      </label>
      <label class="wb-select">{props.t("ide.changes.group_label")}
        <select value={grouping()} onChange={event => setGrouping(event.currentTarget.value as Grouping)}>
          <option value="logical">{props.t("ide.changes.group_logical")}</option>
          <option value="changelist">{props.t("ide.changes.group_changelist")}</option>
          <option value="work">{props.t("ide.changes.group_work")}</option>
        </select>
      </label>
      <label class="wb-select">{props.t("ide.changes.view")}
        <select value={layout()} onChange={event => setLayout(event.currentTarget.value as "split" | "unified")}>
          <option value="unified">{props.t("ide.changes.view_unified")}</option>
          <option value="split">{props.t("ide.changes.view_split")}</option>
        </select>
      </label>
      <Button size="sm" variant="ghost" disabled={!connected() || loading() || busy()} onClick={() => setRefresh(value => value + 1)}>{props.t("ide.changes.refresh")}</Button>
      <Button size="sm" disabled={!canChange() || !commitFiles().length} onClick={openCommit}>{props.t("ide.changes.commit_open")}</Button>
      <Show when={validNotes().length}>
        <Button size="sm" disabled={!canChange()} onClick={() => void sendFeedback()}>
          {props.t(validNotes().length === 1 ? "ide.changes.send_comment_one" : "ide.changes.send_comment_many", [validNotes().length])}
        </Button>
      </Show>
    </div>
    <Show when={!connected()}><p class="wb-empty" role="status">{props.t("ide.changes.disconnected")}</p></Show>
    <Show when={loading() && !currentDiff()}><p class="wb-empty" role="status">{props.t("ide.changes.loading")}</p></Show>
    <Show when={readError()}>{error => <p class="wb-empty" role="alert">{error()}</p>}</Show>
    <Show when={actionError()}>{error => <p class="wb-empty" role="alert">{error()}</p>}</Show>
    <Show when={notice()}>{message => <p class="wb-empty" role="status">{message()}</p>}</Show>
    <Show when={currentDiff() && !files().length}><p class="wb-empty">{props.t("ide.changes.empty")}</p></Show>
    <Show when={staleNotes().length && !loading() && currentDiff()}>
      <section class="live-diff-note" aria-label={props.t("ide.changes.stale_notes_title")}>
        <p role="status">{props.t("ide.changes.stale_notes_hint")}</p>
        <For each={staleNotes()}>{note => <div>
          <code>{note.path}:{note.line}</code> {note.text}
          <Button size="sm" variant="ghost" onClick={() => removeNote(note.id)}>{props.t("ide.changes.remove")}</Button>
        </div>}</For>
      </section>
    </Show>
    <For each={[...groupsById().keys()]}>{id => {
      const group = () => groupsById().get(id);
      const groupFiles = () => group()?.files ?? [];
      const filesByPath = createMemo(() => new Map(groupFiles().map(file => [file.path, file])));
      return <section class="live-diff-group">
        <header>
          <h3>{group()?.title}</h3>
          <span>{props.t(groupFiles().length === 1 ? "ide.changes.group_stats_one" : "ide.changes.group_stats_many", [
            groupFiles().length,
            groupFiles().reduce((sum, file) => sum + file.additions, 0),
            groupFiles().reduce((sum, file) => sum + file.deletions, 0),
          ])}</span>
        </header>
        <For each={[...filesByPath().keys()]}>{path => {
          const file = () => filesByPath().get(path);
          return <Show when={file()}>{current => <ChangesFile file={current()} scope={scope()}
            spaceId={props.spaceId} request={request()} connected={connected()} revision={refresh() + (props.revision ?? 0)}
            actionsEnabled={canChange()} canComment={canComment()} verified={current().verified || props.verifiedPaths?.has(path) === true}
            mode={props.mode ?? "dark"} layout={layout()} notes={validNotes().filter(note => note.path === path)} t={props.t}
            onHunk={(hunk, action) => void applyHunk(current(), hunk, action)} onOpenFile={props.onOpenFile}
            onAddNote={(target, text) => addNote(path, target, text)} onRemoveNote={removeNote} />}</Show>;
        }}</For>
      </section>;
    }}</For>
    <Show when={undos().length}>
      <div data-kit="toast-region" aria-label={props.t("ide.changes.undo_notifications")}>
        <ul data-kit="toast-list">
          <For each={undos()}>{undo => <li data-kit="toast" data-variant="success">
            <span role="status">{undo.label}.</span>
            <Button size="sm" variant="ghost" disabled={!connected() || busy() || reviewing()} onClick={() => void undoHunk(undo)}>{props.t("ide.changes.undo")}</Button>
          </li>}</For>
        </ul>
      </div>
    </Show>
    <Dialog open={commitOpen()} onOpenChange={open => { if (!committing()) setCommitOpen(open); }}
      title={props.t("ide.changes.commit_title")} closeLabel={props.t("ide.close")} class="live-commit-drawer" preventBackdropDismiss={committing()}>
      <form onSubmit={event => { event.preventDefault(); void commit(); }}>
        <fieldset disabled={committing() || !connected()}>
          <label>{props.t("ide.changes.commit_message")}
            <textarea rows={5} required value={message()} aria-invalid={shield().some(location => location.path === "<commit-message>")}
              onInput={event => { setMessage(event.currentTarget.value); setShield([]); }} />
          </label>
          <fieldset>
            <legend>{props.t("ide.changes.commit_files")}</legend>
            <For each={commitFiles()}>{([path, source]) => <label class="live-commit-path">
              <input type="checkbox" checked={selected().has(path)}
                onChange={event => toggleCommitPath(path, event.currentTarget.checked)} />
              <code>{path}</code> <small>{source}</small>
            </label>}</For>
          </fieldset>
        </fieldset>
        <Show when={commitError()}>{error => <p role="alert">{error()}</p>}</Show>
        <Show when={shield().length}>
          <ul aria-label={props.t("ide.changes.secret_locations")}><For each={shield()}>{location => <li>
            <mark><code>{location.path === "<commit-message>" ? props.t("ide.changes.commit_message") : location.path}:{location.line}</code></mark>
            <Show when={props.onOpenFile && commitFiles().some(([path]) => path === location.path)}>
              <Button size="sm" variant="ghost" onClick={() => {
                setCommitOpen(false);
                props.onOpenFile?.(location.path, location.line);
              }}>{props.t("ide.changes.open_file")}</Button>
            </Show>
          </li>}</For></ul>
        </Show>
        <Button type="submit" size="sm" disabled={!canChange() || !selected().size || !message().trim()}>{props.t("ide.changes.commit_submit")}</Button>
      </form>
    </Dialog>
  </section>;
}

interface ChangesFileProps {
  file: GitDiffFile;
  scope: Scope;
  spaceId: string;
  request: IdeTransport;
  connected: boolean;
  revision: number;
  actionsEnabled: boolean;
  canComment: boolean;
  verified: boolean;
  mode: "dark" | "light";
  layout: "split" | "unified";
  notes: readonly Note[];
  t: Translator;
  onHunk: (hunk: GitDiffHunk, action: HunkAction) => void;
  onOpenFile?: ChangesDiffPanelProps["onOpenFile"];
  onAddNote: (target: LineTarget, text: string) => void;
  onRemoveNote: (id: number) => void;
}

interface AnnotationContent {
  target: LineTarget;
  notes: Note[];
  editing: boolean;
}

function ChangesFile(props: ChangesFileProps) {
  let host!: HTMLDivElement;
  const [view, setView] = createSignal<{ diff: FileDiffMetadata; renderer: FileDiff<AnnotationContent> }>();
  const [preview, setPreview] = createSignal<"loading" | "ready" | "unavailable">("loading");
  const [draft, setDraft] = createSignal<LineTarget>();
  const [draftText, setDraftText] = createSignal("");
  const [manual, setManual] = createSignal<GitDiffHunk>();
  const [manualSide, setManualSide] = createSignal<AnnotationSide>("additions");
  const [blameOpen, setBlameOpen] = createSignal(false);
  const [blame, setBlame] = createSignal<BlameRange[]>();
  const [blameError, setBlameError] = createSignal<string>();
  const [blameLoading, setBlameLoading] = createSignal(false);
  const annotations = createMemo(() => {
    const lines = new Map<string, AnnotationContent>();
    for (const note of props.notes) {
      const key = JSON.stringify([note.hunkId, note.side, note.line]);
      const content = lines.get(key) ?? { target: note, notes: [], editing: false };
      content.notes.push(note);
      lines.set(key, content);
    }
    const editing = draft();
    if (editing) {
      const key = JSON.stringify([editing.hunkId, editing.side, editing.line]);
      const content = lines.get(key) ?? { target: editing, notes: [], editing: false };
      content.editing = true;
      lines.set(key, content);
    }
    return [...lines.values()].map(metadata => ({ side: metadata.target.side, lineNumber: metadata.target.line, metadata }));
  });

  createEffect(() => {
    const hunkIds = new Set(props.file.hunks.map(hunk => hunk.hunk_id));
    const inlineDraft = draft();
    const lineForm = manual();
    if (inlineDraft && !hunkIds.has(inlineDraft.hunkId)) setDraft(undefined);
    if (lineForm && !hunkIds.has(lineForm.hunk_id)) setManual(undefined);
  });

  createEffect(() => {
    const { mode, layout } = props;
    const patch = props.file.patch;
    setView(undefined);
    if (!patch) {
      setPreview("unavailable");
      return;
    }
    let active = true;
    let renderer: FileDiff<AnnotationContent> | undefined;
    setPreview("loading");
    onCleanup(() => {
      active = false;
      renderer?.cleanUp();
      host.replaceChildren();
    });
    void import("@pierre/diffs").then(({ FileDiff, parsePatchFiles }) => {
      if (!active) return;
      const diff = parsePatchFiles(patch)[0]?.files[0];
      if (!diff) {
        setPreview("unavailable");
        return;
      }
      renderer = new FileDiff<AnnotationContent>({
        diffStyle: layout,
        themeType: mode,
        disableFileHeader: true,
        disableErrorHandling: true,
        lineHoverHighlight: "number",
        onLineNumberClick: ({ lineNumber, annotationSide }) => {
          const hunk = props.file.hunks.find(hunk => containsLine(hunk, annotationSide, lineNumber));
          if (!props.canComment || !hunk) return;
          const current = draft();
          if (current?.hunkId === hunk.hunk_id && current.side === annotationSide && current.line === lineNumber) return;
          setDraftText("");
          setDraft({ hunkId: hunk.hunk_id, side: annotationSide, line: lineNumber });
        },
        renderAnnotation,
      });
      setView({ diff, renderer });
    }).catch(() => { if (active) setPreview("unavailable"); });
  });

  createEffect(() => {
    const loaded = view();
    if (!loaded) return;
    const lineAnnotations = annotations();
    try {
      loaded.renderer.render({ fileDiff: loaded.diff, containerWrapper: host, lineAnnotations });
      setPreview("ready");
    } catch {
      loaded.renderer.cleanUp();
      host.replaceChildren();
      setView(undefined);
      setDraft(undefined);
      setPreview("unavailable");
    }
  });

  createEffect(() => {
    const { request, spaceId } = props;
    const path = props.file.path;
    props.revision;
    if (!blameOpen() || !props.connected) {
      setBlameLoading(false);
      return;
    }
    const controller = new AbortController();
    onCleanup(() => controller.abort());
    setBlameLoading(true);
    setBlameError(undefined);
    void request<BlameRange[]>(ideSpaceRoute(spaceId, "git/blame", { path }), { signal: controller.signal })
      .then(ranges => { if (!controller.signal.aborted) setBlame(ranges); },
        error => { if (!controller.signal.aborted) setBlameError(errorText(error, props.t("ide.changes.blame_failed"))); })
      .finally(() => { if (!controller.signal.aborted) setBlameLoading(false); });
  });

  function renderAnnotation(annotation: DiffLineAnnotation<AnnotationContent>) {
    const { target, notes, editing } = annotation.metadata;
    const card = document.createElement("div");
    card.className = "live-inline-review";
    for (const note of notes) {
      const row = document.createElement("div");
      const text = document.createElement("span");
      text.textContent = note.text;
      const remove = document.createElement("button");
      remove.type = "button";
      remove.dataset.kit = "button";
      remove.dataset.variant = "ghost";
      remove.dataset.size = "sm";
      remove.textContent = props.t("ide.changes.remove");
      remove.addEventListener("click", () => props.onRemoveNote(note.id));
      row.append(text, remove);
      card.append(row);
    }
    if (editing) {
      const form = document.createElement("form");
      const label = document.createElement("label");
      label.textContent = props.t("ide.changes.comment_on_line", [target.line]);
      const field = document.createElement("textarea");
      field.rows = 2;
      field.required = true;
      field.value = untrack(draftText);
      field.addEventListener("input", () => setDraftText(field.value));
      label.append(field);
      const save = document.createElement("button");
      save.type = "submit";
      save.dataset.kit = "button";
      save.dataset.variant = "secondary";
      save.dataset.size = "sm";
      save.textContent = props.t("ide.changes.add_comment");
      form.addEventListener("submit", event => {
        event.preventDefault();
        const text = field.value.trim();
        if (text) {
          props.onAddNote(target, text);
          setDraft(undefined);
        }
      });
      field.addEventListener("keydown", event => {
        if (event.key === "Escape") {
          event.stopPropagation();
          setDraft(undefined);
        }
      });
      form.append(label, save);
      card.append(form);
      queueMicrotask(() => { if (field.isConnected) field.focus(); });
    }
    return card;
  }

  return <article class="live-diff-file">
    <div class="live-panel-controls">
      <code>{props.file.path}</code>
      <span class="live-diff-counts">+{props.file.additions} / −{props.file.deletions}</span>
      <Badge variant={props.verified ? "success" : "neutral"}>
        {props.t(props.verified ? "ide.changes.file_verified" : "ide.changes.file_unverified")}
      </Badge>
      <Show when={props.onOpenFile}><Button size="sm" variant="ghost" onClick={() => props.onOpenFile?.(props.file.path)}>{props.t("ide.changes.open_file")}</Button></Show>
      <Button size="sm" variant="ghost" aria-expanded={blameOpen()} disabled={props.file.status === "deleted" || !props.connected}
        onClick={() => setBlameOpen(value => !value)}>{props.t("ide.changes.blame")}</Button>
    </div>
    <Show when={blameOpen()}>
      <section class="live-diff-note" aria-label={props.t("ide.changes.blame_for", [props.file.path])} aria-busy={blameLoading()}>
        <Show when={blameLoading()}><p role="status">{props.t("ide.changes.blame_loading")}</p></Show>
        <Show when={blameError()}>{error => <p role="alert">{error()}</p>}</Show>
        <Show when={blame()?.length === 0}><p>{props.t("ide.changes.blame_empty")}</p></Show>
        <Show when={blame()?.length}>
          <table class="live-blame-table">
            <thead><tr><th>{props.t("ide.changes.blame_lines")}</th><th>{props.t("ide.changes.blame_commit")}</th><th>{props.t("ide.changes.blame_author")}</th><th>{props.t("ide.changes.blame_summary")}</th></tr></thead>
            <tbody><For each={blame()}>{entry => <tr>
              <td><Show when={props.onOpenFile} fallback={lineRange(entry)}>
                <Button variant="ghost" size="sm" onClick={() => props.onOpenFile?.(props.file.path, entry.start_line)}>{lineRange(entry)}</Button>
              </Show></td>
              <td><code title={entry.sha}>{entry.sha.slice(0, 12)}</code></td>
              <td>{entry.author} <time datetime={entry.timestamp}>{entry.timestamp.slice(0, 10)}</time></td>
              <td>{entry.summary}</td>
            </tr>}</For></tbody>
          </table>
        </Show>
      </section>
    </Show>
    <For each={props.file.hunks}>{hunk => <div class="live-panel-controls">
      <code>{hunk.patch.split("\n", 1)[0]}</code>
      <For each={props.scope === "staged" ? stagedActions : worktreeActions}>{action =>
        <Button size="sm" variant={action === "revert" ? "danger" : "ghost"} disabled={!props.actionsEnabled}
          title={action === "stage" ? props.t("ide.changes.hunk.stage_title") : undefined}
          onClick={() => props.onHunk(hunk, action)}>{props.t(hunkLabelKeys[action])}</Button>}
      </For>
      <Show when={props.canComment}>
        <Button size="sm" variant="ghost" onClick={() => {
          setManualSide(hunk.new_lines > 0 ? "additions" : "deletions");
          setManual(hunk);
        }}>{props.t("ide.changes.comment_line_action")}</Button>
      </Show>
    </div>}</For>
    <Show when={manual()} keyed>{hunk => {
      const bounds = () => lineBounds(hunk, manualSide());
      return <form class="live-diff-note" onSubmit={event => {
        event.preventDefault();
        const values = new FormData(event.currentTarget);
        const line = Number(values.get("line"));
        const text = String(values.get("note") ?? "").trim();
        if (text && containsLine(hunk, manualSide(), line)) {
          props.onAddNote({ hunkId: hunk.hunk_id, line, side: manualSide() }, text);
          setManual(undefined);
        }
      }}>
        <div class="live-panel-controls">
          <label class="wb-select">{props.t("ide.changes.side")}
            <select value={manualSide()} onChange={event => setManualSide(event.currentTarget.value as AnnotationSide)}>
              <option value="additions" disabled={!hunk.new_lines}>{props.t("ide.changes.side_new")}</option>
              <option value="deletions" disabled={!hunk.old_lines}>{props.t("ide.changes.side_old")}</option>
            </select>
          </label>
          <label>{props.t("ide.changes.line")} <input name="line" type="number" min={bounds()[0]} max={bounds()[0] + bounds()[1] - 1} value={bounds()[0]} required /></label>
        </div>
        <label>{props.t("ide.changes.comment")}<textarea name="note" rows={2} required /></label>
        <Button type="submit" size="sm">{props.t("ide.changes.add_comment")}</Button>
        <Button type="button" size="sm" variant="ghost" onClick={() => setManual(undefined)}>{props.t("cockpit.cancel")}</Button>
      </form>;
    }}</Show>
    <Show when={preview() === "unavailable"}>
      <Show when={props.file.patch} fallback={<p class="wb-empty">{props.t("ide.changes.no_text_diff")}</p>}>
        <pre class="live-diff-patch">{props.file.patch}</pre>
      </Show>
      <For each={props.notes}>{note => <p class="live-diff-note">
        <code>{props.t(note.side === "deletions" ? "ide.changes.old_line" : "ide.changes.new_line", [note.line])}</code> {note.text}
        <Button size="sm" variant="ghost" onClick={() => props.onRemoveNote(note.id)}>{props.t("ide.changes.remove")}</Button>
      </p>}</For>
    </Show>
    <Show when={preview() === "loading"}><p class="wb-empty" role="status">{props.t("ide.changes.loading_diff")}</p></Show>
    <div class="session-diff-preview" ref={host} />
  </article>;
}

function lineRange(entry: BlameRange): string {
  return entry.start_line === entry.end_line ? String(entry.start_line) : `${entry.start_line}–${entry.end_line}`;
}

function lineBounds(hunk: GitDiffHunk, side: AnnotationSide): [start: number, length: number] {
  return side === "deletions" ? [hunk.old_start, hunk.old_lines] : [hunk.new_start, hunk.new_lines];
}

function containsLine(hunk: GitDiffHunk, side: AnnotationSide, line: number): boolean {
  const [start, length] = lineBounds(hunk, side);
  return Number.isInteger(line) && line >= start && line < start + length;
}

function errorText(error: unknown, fallback: string): string {
  return error instanceof DaemonError && typeof error.details.message === "string" ? error.details.message : fallback;
}

function isLocation(value: unknown): value is SecretLocation {
  if (!value || typeof value !== "object" || !("path" in value) || !("line" in value)) return false;
  return typeof value.path === "string" && typeof value.line === "number" && Number.isInteger(value.line) && value.line > 0;
}

const panelStyles = `
[data-kit="dialog"].live-commit-drawer {
  inset: 0 0 0 auto;
  inline-size: min(32rem, 100%);
  max-block-size: 100%;
  transform: none;
}
.live-commit-drawer fieldset { border: 0; margin: 0 0 .65rem; padding: 0; }
.live-commit-drawer textarea, .live-inline-review textarea {
  display: block;
  inline-size: 100%;
  margin: .25rem 0 .65rem;
  padding: .4rem;
  border: 1px solid var(--kiana-island-border);
  border-radius: .25rem;
  color: var(--kiana-text-strong);
  background: var(--kiana-island);
}
.live-commit-path { display: flex; align-items: baseline; gap: .4rem; overflow-wrap: anywhere; }
.live-commit-drawer mark { padding: .1rem .25rem; background: var(--kiana-warning); color: var(--kiana-island); }
.live-inline-review { white-space: pre-wrap; padding: .45rem .6rem; background: var(--kiana-island-elevated); }
.live-blame-table th, .live-blame-table td { text-align: start; padding: .2rem .7rem .2rem 0; }
.live-blame-table time { white-space: nowrap; }
.live-diff-patch { overflow-x: auto; white-space: pre; margin: .5rem; }
`;
