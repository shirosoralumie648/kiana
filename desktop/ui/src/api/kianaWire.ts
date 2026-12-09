/** Desktop daemon wire contracts and boundary parsers for events, replies, and snapshots. */

import type { ApprovalBinding, ForegroundSnapshot } from "./schema.ts";

/** Daemon address and authentication material supplied by the host. */
export interface DaemonEndpoint {
  readonly base_url: string;
  readonly ws_url?: string;
  readonly token: string;
}

/** A sequenced event emitted by the daemon. */
export interface DaemonEvent extends Readonly<Record<string, unknown>> {
  readonly type: string;
  readonly seq: number;
  readonly data?: Readonly<Record<string, unknown>>;
}

/** Extracts normalized file changes from a workspace change event. */
export function workspaceFileChanges(event: DaemonEvent) {
  const data = { ...event, ...event.data };
  if (typeof data.space_id !== "string") return;
  let paths: unknown[];
  if (event.type === "workspace.files.changed") {
    paths = Array.isArray(data.paths) ? data.paths : [];
  } else if (event.type === "workspace.fs_changed") {
    paths = [data.path, data.from_path, data.to_path];
  } else {
    return;
  }
  return {
    spaceId: data.space_id,
    paths: paths.filter((path): path is string => typeof path === "string" && path.length > 0),
    rescan: data.rescan === true,
  };
}

/** Tests whether reported workspace changes affect a path. */
export function isChangedPath(changes: ReturnType<typeof workspaceFileChanges>, path: string): boolean {
  return Boolean(changes && (changes.rescan || changes.paths.some(changed => path === changed || path.startsWith(`${changed}/`))));
}

/** A session-stream event with a Work identifier, watermark, and payload. */
export interface DaemonSessionEvent extends DaemonEvent {
  readonly kind: "event";
  readonly watermark: number;
  readonly payload: unknown;
  readonly work_uid: string;
}

/** A pending approval and the data needed to display it. */
export interface DaemonApproval {
  readonly binding: ApprovalBinding;
  readonly status: string;
  readonly decision_seq: number;
  readonly deadline_at_ms: number | null;
}

/** Foreground snapshot enriched with daemon approval information. */
export interface DaemonSnapshot extends ForegroundSnapshot {
  readonly approvals?: readonly DaemonApproval[];
}

/** Identity, path, and trust state for an open workspace. */
export interface SpaceInfo {
  readonly space_id: string;
  readonly root_path: string;
  readonly name: string;
  readonly git_branch: string | null;
  readonly is_worktree: boolean;
  readonly trusted: boolean;
  readonly active_work_uid: string | null;
  readonly lsp_statuses: Readonly<Record<string, string>>;
}

/** Directory path and options for listing a workspace tree. */
export interface FileTreeQuery {
  readonly path?: string;
  readonly depth?: number;
  readonly include_ignored?: boolean;
}

/** A workspace file, directory, or symlink returned by the tree endpoint. */
export interface FileTreeNode {
  readonly path: string;
  readonly kind: "file" | "directory" | "symlink";
  readonly size: number | null;
  readonly git_status: string | null;
  readonly agent_touch: "read" | "modified" | "conflict" | "verified" | null;
  readonly children?: readonly FileTreeNode[];
}

/** An agent-authored change range associated with a workspace file. */
export interface AgentFileHunk {
  readonly start_line: number;
  readonly end_line: number;
  readonly kind: "add" | "modify" | "delete";
  readonly worker?: string;
  readonly step_label?: string;
  readonly decision_id?: string;
  readonly summary?: string;
}

/** File revision, content, and metadata for editor reads. */
export interface FileReadResponse {
  readonly path: string;
  readonly content: string;
  readonly encoding: string;
  readonly eol: "lf" | "crlf";
  readonly etag: string;
  readonly language_id: string | null;
  readonly size_bytes: number;
  readonly truncated: boolean;
  readonly agent_hunks: readonly AgentFileHunk[];
}

/** Replacement file contents and the expected disk revision. */
export interface FileWriteRequest {
  readonly path: string;
  readonly content: string;
  readonly expected_etag: string;
}

/** Revision returned after a successful file write. */
export interface FileWriteResponse {
  readonly etag: string;
}

/** A filesystem operation and its space-relative paths. */
export type FileOpRequest =
  | { readonly op: "mkdir" | "create" | "delete"; readonly path: string }
  | { readonly op: "rename"; readonly path: string; readonly to_path: string };

/** Git status for a path in the workspace. */
export interface GitStatusFile {
  readonly path: string;
  readonly old_path?: string;
  readonly status: string;
  readonly staged?: boolean;
}

/** Repository state and changed paths for a space. */
export interface GitStatusResponse {
  readonly branch: string | null;
  readonly ahead: number;
  readonly behind: number;
  readonly changelists: readonly {
    readonly id: string;
    readonly label: string;
    readonly work_uid?: string;
    readonly files: readonly GitStatusFile[];
  }[];
}

/** Options for selecting a workspace Git diff. */
export interface GitDiffQuery {
  readonly scope?: "worktree" | "staged" | `work:${string}`;
  readonly group?: "logical" | "tree";
}

/** Action and target hunk in a workspace Git diff. */
export interface GitHunkRequest {
  readonly path: string;
  readonly hunk_id: string;
  readonly action: "accept" | "revert" | "stage" | "unstage";
}

/** A changed range and its patch text. */
export interface GitDiffHunk {
  readonly hunk_id: string;
  readonly old_start: number;
  readonly old_lines: number;
  readonly new_start: number;
  readonly new_lines: number;
  readonly patch: string;
}

/** A file's change metadata and available hunks. */
export interface GitDiffFile extends Omit<GitStatusFile, "staged"> {
  readonly additions: number;
  readonly deletions: number;
  readonly patch: string;
  readonly hunks: readonly GitDiffHunk[];
  readonly verified: boolean;
}

/** Changes returned for the requested diff scope. */
export interface GitDiffResponse {
  readonly groups: readonly {
    readonly title: string;
    readonly summary: string;
    readonly files: readonly GitDiffFile[];
  }[];
}

/** Settings passed when opening a terminal in a workspace. */
export interface TerminalCreateRequest {
  readonly kind: "shell" | "bg_task";
  readonly cols: number;
  readonly rows: number;
  readonly cwd?: string;
  readonly task_id?: string;
}

/** Identifier returned for a newly created terminal. */
export interface TerminalCreateResponse {
  readonly terminal_id: string;
}

/** Structured reference attached to a steering message. */
export type SteerAnchor =
  | { readonly kind: "decision"; readonly decision_id: string }
  | { readonly kind: "plan_step"; readonly step_id: string }
  | { readonly kind: "diff_hunk"; readonly path: string; readonly hunk_id: string }
  | { readonly kind: "file_range"; readonly path: string; readonly start_line: number; readonly end_line: number };

/** Narrows a plain object payload to a record view. */
export function record(value: unknown): Readonly<Record<string, unknown>> | undefined {
  return value && typeof value === "object" && !Array.isArray(value)
    ? value as Readonly<Record<string, unknown>>
    : undefined;
}

function validSequence(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

/** Validates the envelope of a foreground event. */
export function readEvent(frame: unknown): DaemonEvent {
  const value = record(frame);
  if (!value || typeof value.type !== "string" || !validSequence(value.seq)) {
    throw new DaemonError("E_INVALID_DAEMON_EVENT", 0);
  }
  return value as DaemonEvent;
}

/** Validates the version, watermark, and required fields of a session event. */
export function readSessionEvent(value: unknown): DaemonSessionEvent {
  const event = readEvent(value);
  if (event.kind !== "event" || event.v !== 1 || !validSequence(event.watermark)
    || typeof event.work_uid !== "string" || !("payload" in event)) {
    throw new DaemonError("E_INVALID_DAEMON_EVENT", 0);
  }
  return event as DaemonSessionEvent;
}

/** Checks the schema version and required fields of a foreground snapshot. */
export function readSnapshot(value: unknown): DaemonSnapshot {
  const snapshot = record(value);
  if (!snapshot || snapshot.schema_version !== 3 || typeof snapshot.session_id !== "string"
    || !validSequence(snapshot.watermark_seq) || !record(snapshot.focus) || !Array.isArray(snapshot.work_views)) {
    throw new DaemonError("E_INVALID_DAEMON_SNAPSHOT", 0);
  }
  return snapshot as unknown as DaemonSnapshot;
}

/** Daemon failure with a machine-readable code, status, and details. */
export class DaemonError extends Error {
  readonly code: string;
  readonly status: number;
  readonly details: Readonly<Record<string, unknown>>;

  /** Captures the daemon error identity, HTTP status, and optional details and message. */
  constructor(code: string, status: number, details: Readonly<Record<string, unknown>> = {}, message?: string) {
    const resolved = message && message.trim()
      ? message.trim()
      : typeof details.message === "string" && details.message.trim()
        ? details.message.trim()
        : code;
    super(resolved);
    this.name = "DaemonError";
    this.code = code;
    this.status = status;
    this.details = details;
  }
}

/** Converts an HTTP error payload into a daemon error. */
export function wireError(value: unknown, status: number): DaemonError {
  const body = record(value);
  const error = record(body?.error) ?? body;
  const code = typeof error?.code === "string" ? error.code : `E_DAEMON_HTTP_${status}`;
  const message = typeof error?.message === "string" && error.message.trim() ? error.message.trim() : undefined;
  return new DaemonError(code, status, record(error?.data) ?? error, message);
}

/** Correlates an RPC response with its request and unwraps the result. */
export function readReply<T>(value: unknown, id: string, status: number): T {
  const reply = record(value);
  if (!reply || reply.error || status >= 400) throw wireError(value, status);
  if (reply.v !== 1 || reply.id !== id || !("result" in reply)) {
    throw new DaemonError("E_INVALID_DAEMON_REPLY", status);
  }
  return reply.result as T;
}

/** Builds the wire envelope for an RPC request. */
export function rpcFrame(id: string, method: string, params: Readonly<Record<string, unknown>>) {
  return { v: 1, schema_version: 3, id, method, params };
}

/** Tests whether an event requires reloading the foreground snapshot. */
export function needsSnapshot(event: DaemonEvent, payload: unknown): boolean {
  return event.type === "overflow" && record(payload)?.resnapshot_required === true;
}
