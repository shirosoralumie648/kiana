/** Calls daemon workspace search and replace endpoints and adapts their results. */

import type { FileReadResponse } from "../../api/kianaWire.ts";
import { DaemonError, record } from "../../api/kianaWire.ts";
import { ideSpaceRoute } from "./ideTransport.ts";
import type { IdeTransport } from "./ideTransport.ts";

/** Text matching options for workspace search. */
export interface WorkspaceQuery {
  q: string;
  regex: boolean;
  case: boolean;
  glob?: string;
}

/** One matched range and its source line. */
export interface WorkspaceMatch {
  line: number;
  col: number;
  preview: string;
  submatches: readonly { start: number; end: number }[];
}

/** Workspace search matches grouped by file. */
export interface WorkspaceFileMatches {
  path: string;
  matches: readonly WorkspaceMatch[];
}

/** Requested replacement and its target matches. */
export interface ReplaceTarget {
  q: string;
  replacement: string;
  glob?: string;
}

interface ReplaceRequest {
  q: string;
  replacement: string;
  files?: readonly string[];
  expected_etags: Readonly<Record<string, string>>;
  dry_run: boolean;
}

interface ReplaceResult {
  dry_run: boolean;
  replacements: number;
  files: readonly { path: string; replacements: number; patch: string; etag?: string }[];
  undo_token?: string;
}

/** Preview of edits and token for applying them. */
export interface WorkspaceReplacePreview {
  spaceId: string;
  target: ReplaceTarget;
  files: ReplaceResult["files"];
  revisions: Readonly<Record<string, string>>;
  replacements: number;
}

/** Workspace symbol with a navigation path and location. */
export interface WorkspaceSymbolHit {
  name: string;
  path: string;
  line?: number;
  column?: number;
}

/** Maximum number of workspace text search results requested. */
export const WORKSPACE_SEARCH_LIMIT = 500;
const REPLACE_SEARCH_LIMIT = 2_000;
const REPLACE_FILE_LIMIT = 256;
const MAX_PARALLEL_READS = 8;

/** Requests grouped text matches for a workspace query. */
export function searchWorkspace(transport: IdeTransport, spaceId: string, query: WorkspaceQuery,
  signal?: AbortSignal, limit = WORKSPACE_SEARCH_LIMIT) {
  const route = ideSpaceRoute(spaceId, "search", { ...query, limit });
  return transport<readonly WorkspaceFileMatches[]>(route, { signal });
}

function replace(transport: IdeTransport, spaceId: string, target: ReplaceRequest, signal?: AbortSignal) {
  return transport<ReplaceResult>(ideSpaceRoute(spaceId, "replace"), { method: "POST", body: target, signal });
}

/** Requests a preview for the selected replacement targets. */
export async function previewWorkspaceReplace(transport: IdeTransport, spaceId: string, target: ReplaceTarget,
  signal?: AbortSignal): Promise<WorkspaceReplacePreview> {
  const { q, replacement } = target;
  let files: readonly string[] | undefined;
  if (target.glob) {
    const matches = await searchWorkspace(transport, spaceId, { q, regex: false, case: true, glob: target.glob }, signal,
      REPLACE_SEARCH_LIMIT);
    if (matches.length > REPLACE_FILE_LIMIT || matches.reduce((sum, file) => sum + file.matches.length, 0) >= REPLACE_SEARCH_LIMIT) {
      throw new DaemonError("E_REPLACE_LIMIT", 413);
    }
    files = matches.map(file => file.path);
  }

  const discovered = await replace(transport, spaceId, { q, replacement, files, dry_run: true, expected_etags: {} }, signal);
  const paths = discovered.files.map(file => file.path);
  if (!paths.length) return { spaceId, target, files: [], revisions: {}, replacements: 0 };

  const revisions: [string, string][] = [];
  for (let start = 0; start < paths.length; start += MAX_PARALLEL_READS) {
    const batch = await Promise.all(paths.slice(start, start + MAX_PARALLEL_READS).map(async path => {
      const file = await transport<FileReadResponse>(ideSpaceRoute(spaceId, "file", { path }), { signal });
      if (!file.etag) throw new DaemonError("E_INVALID_DAEMON_REPLY", 0);
      return [path, file.etag] as [string, string];
    }));
    revisions.push(...batch);
  }

  // Dry runs omit resulting ETags. Re-preview using the observed source ETags so the
  // displayed patch and confirmation refer to the same revisions.
  const expected_etags = Object.fromEntries(revisions);
  const preview = await replace(transport, spaceId, { q, replacement, files: paths, dry_run: true, expected_etags }, signal);
  return { spaceId, target, files: preview.files, revisions: expected_etags, replacements: preview.replacements };
}

/** Applies a previously generated replacement preview. */
export function applyWorkspaceReplace(transport: IdeTransport, preview: WorkspaceReplacePreview) {
  const { q, replacement } = preview.target;
  const files = preview.files.map(file => file.path);
  const expected_etags = Object.fromEntries(files.map(path => [path, preview.revisions[path]]));
  return replace(transport, preview.spaceId, { q, replacement, files, dry_run: false, expected_etags });
}

/** Undoes a replacement using its daemon-issued token. */
export function undoWorkspaceReplace(transport: IdeTransport, spaceId: string, token: string) {
  return transport<{ ok: boolean; files: readonly { path: string; etag: string }[] }>(ideSpaceRoute(spaceId, "replace/undo"),
    { method: "POST", body: { undo_token: token } });
}

const slashPath = (path: string) => path.replaceAll("\\", "/");
const hasDrive = (path: string) => /^[A-Za-z]:\//.test(path);

function documentUri(root: string, path: string): string {
  const absolute = `${slashPath(root).replace(/\/$/, "")}/${path}`;
  const encoded = absolute.split("/").map((segment, index) => index === 0 && hasDrive(absolute) ? segment : encodeURIComponent(segment));
  if (absolute.startsWith("//")) return `file:${encoded.join("/")}`;
  return `file://${hasDrive(absolute) ? "/" : ""}${encoded.join("/")}`;
}

function relativeSymbolPath(root: string, uri: unknown): string | undefined {
  if (typeof uri !== "string") return;
  try {
    const url = new URL(uri);
    if (url.protocol !== "file:" || url.search || url.hash || url.username || url.password) return;
    const rootWithSlashes = slashPath(root);
    const base = rootWithSlashes.replace(/\/$/, "");
    const windows = hasDrive(rootWithSlashes) || base.startsWith("//");
    const decoded = decodeURIComponent(url.pathname);
    if (url.hostname && !base.startsWith("//")) return;
    const pathname = url.hostname ? `//${url.hostname}${decoded}` : windows && hasDrive(decoded.slice(1)) ? decoded.slice(1) : decoded;
    const prefix = `${base}/`;
    if (!(windows ? pathname.toLowerCase().startsWith(prefix.toLowerCase()) : pathname.startsWith(prefix))) return;
    const relative = pathname.slice(prefix.length);
    if (relative.includes("\\") || relative.includes("\0") || relative.split("/").some(segment => !segment || segment === "." || segment === "..")) return;
    return relative;
  } catch {
    return undefined;
  }
}

const editorCoordinate = (value: unknown) => (typeof value === "number" && Number.isSafeInteger(value) && value >= 0) ? value + 1 : undefined;

/** Searches workspace symbols and maps valid locations to workspace paths. */
export async function searchWorkspaceSymbols(transport: IdeTransport, spaceId: string, root: string, documentPath: string,
  query: string, signal?: AbortSignal): Promise<WorkspaceSymbolHit[]> {
  const id = "workspace-search";
  const result = await transport<{ id?: string; jsonrpc?: string; result?: unknown }>(ideSpaceRoute(spaceId, "lsp/request"),
    { method: "POST", signal, body: { uri: documentUri(root, documentPath), request: { jsonrpc: "2.0", id,
      method: "workspace/symbol", params: { query } } } });
  if (result.id !== id || result.jsonrpc !== "2.0" || !Array.isArray(result.result)) throw new DaemonError("E_INVALID_DAEMON_REPLY", 0);
  return result.result.flatMap(raw => {
    const symbol = record(raw);
    const location = record(symbol?.location);
    const path = relativeSymbolPath(root, location?.uri);
    if (typeof symbol?.name !== "string" || !path) return [];
    const start = record(record(location?.range)?.start);
    return [{ name: symbol.name, path, line: editorCoordinate(start?.line), column: editorCoordinate(start?.character) }];
  });
}

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder("utf-8", { ignoreBOM: true });

/** Splits a source line around the matched text for highlighting. */
export function workspaceMatchParts(match: WorkspaceMatch) {
  const bytes = textEncoder.encode(match.preview);
  const parts: { text: string; matched: boolean }[] = [];
  let previous = 0;
  for (const { start, end } of match.submatches) {
    if (start < previous || end <= start || end > bytes.length) continue;
    if (start > previous) parts.push({ text: textDecoder.decode(bytes.subarray(previous, start)), matched: false });
    parts.push({ text: textDecoder.decode(bytes.subarray(start, end)), matched: true });
    previous = end;
  }
  if (previous < bytes.length) parts.push({ text: textDecoder.decode(bytes.subarray(previous)), matched: false });
  return { parts, column: textDecoder.decode(bytes.subarray(0, Math.max(0, match.col - 1))).length + 1 };
}
