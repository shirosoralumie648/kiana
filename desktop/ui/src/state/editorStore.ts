/** Reactive editor file state with revision-checked saves and conflict resolution. */

import { createSignal } from "solid-js";
import { DaemonError, isChangedPath, record, workspaceFileChanges } from "../api/kianaWire.ts";
import type { AgentFileHunk, DaemonEvent, FileReadResponse, FileWriteRequest, FileWriteResponse } from "../api/kianaWire.ts";

type DiskRevision = Pick<FileReadResponse, "etag" | "content"> & { file?: FileReadResponse };
type Buffer = { base: FileReadResponse; text: string };
/** Local text and its base revision, with an optional competing disk revision. */
export type EditorBuffer = Buffer & (
  | { kind: "clean" | "dirty" }
  | { kind: "conflict"; disk: DiskRevision }
);

/** Returns the reason a file must be displayed as a read-only preview. */
export function previewReason(file: FileReadResponse): "large" | "binary" | undefined {
  if (file.truncated) return "large";
  return file.encoding !== "utf-8" || file.content.includes("\0") ? "binary" : undefined;
}

function rebase(base: FileReadResponse, text = base.content): EditorBuffer {
  return { base, text, kind: text === base.content ? "clean" : "dirty" };
}

/** Applies a local edit and updates the dirty or conflict state. */
export function editBuffer(buffer: EditorBuffer, text: string): EditorBuffer {
  if (previewReason(buffer.base) || text === buffer.text) return buffer;
  if (buffer.kind !== "conflict") return rebase(buffer.base, text);
  return buffer.disk.file && text === buffer.disk.file.content && !previewReason(buffer.disk.file)
    ? rebase(buffer.disk.file) : { ...buffer, text };
}

/** Reconciles a fresh disk revision with any unsaved local edits. */
export function refreshBuffer(buffer: EditorBuffer | undefined, file: FileReadResponse): EditorBuffer {
  if (!buffer || buffer.kind === "clean") return rebase(file);
  if (file.etag === buffer.base.etag) return rebase(file, buffer.text);
  if (file.content === buffer.text && !previewReason(file)) return rebase(file);
  return { ...buffer, kind: "conflict", disk: { etag: file.etag, content: file.content, file } };
}

/** Turns an ETag conflict reply with a disk preview into editor state. */
export function writeConflict(buffer: EditorBuffer, error: unknown): EditorBuffer | undefined {
  if (!(error instanceof DaemonError) || error.status !== 409 || error.code !== "E_ETAG_CONFLICT") return;
  const details = record(error.details);
  if (typeof details?.disk_etag !== "string" || typeof details.disk_content !== "string") return;
  // A 409 contains a preview and ETag. Read the disk metadata before allowing a rebase.
  return { ...buffer, kind: "conflict", disk: { etag: details.disk_etag, content: details.disk_content } };
}

/** Rebases a conflict using the loaded disk revision and the chosen content. */
export function resolveBuffer(buffer: EditorBuffer, choice: "disk" | "local" | { text: string }): EditorBuffer {
  if (buffer.kind !== "conflict" || !buffer.disk.file) return buffer;
  const file = buffer.disk.file;
  if (choice === "disk") return rebase(file);
  if (previewReason(file)) return buffer;
  return rebase(file, choice === "local" ? buffer.text : choice.text);
}

/** Advances the base to a confirmed saved revision while preserving newer local edits. */
export function savedBuffer(buffer: EditorBuffer, saved: FileWriteRequest, etag: string): EditorBuffer {
  const content = saved.content;
  const file = { ...buffer.base, content, etag, size_bytes: new TextEncoder().encode(content).byteLength,
    eol: content.includes("\r\n") ? "crlf" as const : "lf" as const };
  return rebase(file, buffer.text);
}

/** Tracked editor buffer, agent change decorations, and request state for a path. */
export type EditorFile = {
  buffer?: EditorBuffer;
  hunks?: readonly AgentFileHunk[];
  stale?: boolean;
  loading?: boolean;
  saving?: boolean;
  readError?: boolean;
  writeError?: boolean;
};

interface EditorStoreOptions {
  spaceId: string;
  client: {
    readFile: (space: string, path: string) => Promise<FileReadResponse>;
    writeFile: (space: string, file: FileWriteRequest) => Promise<FileWriteResponse>;
  };
  connected: () => boolean;
  onSaved?: (path: string, text: string) => void;
}

/** Creates space-scoped reactive buffers that can refresh from daemon file events. */
export function createEditorStore(options: EditorStoreOptions) {
  const [files, setFiles] = createSignal<ReadonlyMap<string, EditorFile>>(new Map());
  const versions = new Map<string, symbol>();

  function update(path: string, next: (file: EditorFile) => EditorFile) {
    setFiles(current => {
      const file = current.get(path);
      if (!file) return current;
      const value = next(file);
      return value === file ? current : new Map(current).set(path, value);
    });
  }

  async function refresh(path: string) {
    const existing = files().get(path);
    if (!existing || existing.saving || !options.connected()) return;
    const version = Symbol();
    versions.set(path, version);
    update(path, file => ({ ...file, loading: !file.buffer, readError: false }));
    try {
      const disk = await options.client.readFile(options.spaceId, path);
      if (versions.get(path) !== version) return;
      update(path, file => ({ ...file, loading: false, buffer: refreshBuffer(file.buffer, disk), hunks: disk.agent_hunks }));
    } catch {
      if (versions.get(path) === version) update(path, file => ({ ...file, loading: false, readError: true }));
    }
  }

  function open(path: string) {
    if (!files().has(path)) {
      setFiles(current => new Map(current).set(path, {}));
      void refresh(path);
    }
  }

  function forget(path: string) {
    versions.delete(path);
    setFiles(current => {
      const remaining = new Map(current);
      remaining.delete(path);
      return remaining;
    });
  }

  function edit(path: string, text: string) {
    update(path, file => {
      if (!file.buffer) return file;
      const buffer = editBuffer(file.buffer, text);
      return buffer === file.buffer ? file : { ...file, buffer };
    });
  }

  async function save(path: string) {
    const file = files().get(path);
    const buffer = file?.buffer;
    if (file?.saving || buffer?.kind !== "dirty" || previewReason(buffer.base) || !options.connected()) return;
    const version = Symbol();
    versions.set(path, version);
    const request = { path: buffer.base.path, content: buffer.text, expected_etag: buffer.base.etag };
    update(path, current => ({ ...current, saving: true, writeError: false }));
    let etag: string | undefined;
    try {
      const result = await options.client.writeFile(options.spaceId, request);
      etag = result.etag;
      if (versions.get(path) !== version) return;
      update(path, current => current.buffer ? { ...current, buffer: savedBuffer(current.buffer, request, result.etag) } : current);
    } catch (error) {
      if (versions.get(path) !== version) return;
      update(path, current => {
        const conflict = current.buffer && writeConflict(current.buffer, error);
        return conflict ? { ...current, buffer: conflict } : { ...current, writeError: true };
      });
    } finally {
      if (versions.get(path) === version) {
        update(path, current => ({ ...current, saving: false }));
        void refresh(path);
      }
    }
    if (etag !== undefined && files().has(path)) options.onSaved?.(path, request.content);
  }

  function resolve(path: string, expectedDisk: string, choice: Parameters<typeof resolveBuffer>[1]) {
    update(path, file => file.buffer?.kind === "conflict" && file.buffer.disk.etag === expectedDisk
      ? { ...file, buffer: resolveBuffer(file.buffer, choice) } : file);
  }

  function onEvent(event: DaemonEvent) {
    const data = { ...event, ...event.data };
    if (data.space_id !== options.spaceId) return;
    if (event.type === "cockpit.file_touch" && typeof data.path === "string") {
      const path = data.path;
      const hunks = Array.isArray(data.hunks) ? data.hunks : undefined;
      update(path, file => ({ ...file, hunks: hunks ?? file.hunks, stale: data.touch === "conflict" }));
      void refresh(path);
    }
    const changes = workspaceFileChanges(event);
    if (changes) for (const path of files().keys()) {
      if (isChangedPath(changes, path)) void refresh(path);
    }
  }

  return { files, open, forget, edit, save, resolve, refresh, onEvent, dispose: () => versions.clear() };
}
