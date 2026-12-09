/** Space-scoped language server bridge with document synchronization and diagnostics. */

import { DaemonError, record, wireError } from "./kianaWire.ts";
import type { DaemonEndpoint } from "./kianaWire.ts";

/** Zero-based line and character offset in a document. */
export interface LspPosition { line: number; character: number }
/** Start and end positions in an LSP document. */
export interface LspRange { start: LspPosition; end: LspPosition }
/** A file URI and range returned by the language server. */
export interface LspLocation { uri: string; range: LspRange }
/** Hover contents and optional highlighted range. */
export interface LspHover {
  contents: (string | { language: string; value: string })[];
  range?: LspRange;
}
/** A symbol and its nested structure within a document. */
export interface LspDocumentSymbol {
  name: string;
  kind: number;
  detail?: string;
  tags?: number[];
  deprecated?: boolean;
  range: LspRange;
  selectionRange?: LspRange;
  children?: LspDocumentSymbol[];
}
/** A symbol returned by a workspace-wide search. */
export interface LspWorkspaceSymbol {
  name: string;
  kind: number;
  containerName?: string;
  tags?: number[];
  deprecated?: boolean;
  location: { uri: string; range?: LspRange };
}
/** A language server finding anchored to a document range. */
export interface LspDiagnostic {
  range: LspRange;
  message: string;
  severity?: number;
  code?: string | number;
  source?: string;
}
/** A full replacement or incremental change to document text. */
export interface LspContentChange { range?: LspRange; rangeLength?: number; text: string }
/** Replacement text for an LSP range. */
export interface LspTextEdit { range: LspRange; newText: string }
/** Language server completion candidate and application metadata. */
export interface LspCompletionItem {
  label: string;
  labelDetails?: { detail?: string; description?: string };
  kind?: number;
  tags?: number[];
  detail?: string;
  documentation?: string | { kind: "markdown" | "plaintext"; value: string };
  deprecated?: boolean;
  preselect?: boolean;
  sortText?: string;
  filterText?: string;
  insertText?: string;
  insertTextFormat?: number;
  insertTextMode?: number;
  textEdit?: LspTextEdit | { insert: LspRange; replace: LspRange; newText: string };
  additionalTextEdits?: LspTextEdit[];
  commitCharacters?: string[];
  data?: unknown;
}
/** Document edits returned by rename or a code action. */
export interface LspWorkspaceEdit {
  changes?: Record<string, LspTextEdit[]>;
  documentChanges?: ({ textDocument: { uri: string; version: number | null }; edits: LspTextEdit[] }
    | { kind: "create" | "rename" | "delete" })[];
}
/** Language server action, optionally carrying edits or command data. */
export interface LspCodeAction {
  title: string;
  kind?: string;
  diagnostics?: LspDiagnostic[];
  isPreferred?: boolean;
  disabled?: { reason: string };
  edit?: LspWorkspaceEdit;
  data?: unknown;
}
type LspPrepareRename = LspRange | { range: LspRange; placeholder: string } | { defaultBehavior: boolean };

/** Language features exposed by the live editor bridge. */
export const liveLspCapabilities = Object.freeze({
  hover: true, definition: true, implementation: true, references: true,
  documentSymbols: true, workspaceSymbols: true,
  completion: true, typeDefinition: true, rename: true, codeAction: true,
  diagnostics: true, documentSync: true,
});

interface Options {
  spaceId: string;
  rootPath: string;
  endpoint?: DaemonEndpoint | (() => Promise<DaemonEndpoint | undefined>);
  transport?: "websocket" | "http";
}

interface DocumentState {
  languageId: string;
  text: string;
  version: number;
  changes: LspContentChange[];
  notified: boolean;
  views: number;
  pendingSave?: boolean;
  timer?: ReturnType<typeof setTimeout>;
}

interface RequestFrame {
  jsonrpc: "2.0";
  id: string;
  method: string;
  params: Readonly<Record<string, unknown>>;
}

type DiagnosticListener = (uri: string, diagnostics: readonly LspDiagnostic[]) => void;
type Pending = (message?: unknown, error?: unknown) => void;

const CHANGE_DELAY = 120;
const REQUEST_TIMEOUT = 10_000;
const CONNECT_TIMEOUT = 3000;
const RETRY_DELAY = 3000;
const MAX_SOCKET_MESSAGE_BYTES = 64 * 1024;
const utf8 = new TextEncoder();

class SocketUnavailable extends Error {}

async function discover(): Promise<DaemonEndpoint | undefined> {
  const runtime = (globalThis as {
    __TAURI_INTERNALS__?: { invoke(method: string, args: object): Promise<DaemonEndpoint | undefined> };
  }).__TAURI_INTERNALS__;
  if (typeof runtime?.invoke === "function") return runtime.invoke("get_daemon_endpoint", {});
  const base_url = import.meta.env?.VITE_KIANA_DAEMON_URL;
  const token = import.meta.env?.VITE_KIANA_HOST_TOKEN;
  if (base_url && token) return { base_url, token };
}

function parseUrl(input: string): URL | undefined {
  try { return new URL(input); } catch { return undefined; }
}

function localOrigin(input: string, protocols: readonly string[]): URL {
  const url = parseUrl(input);
  if (!url || !protocols.includes(url.protocol) || url.username || url.password || url.search || url.hash
    || url.pathname !== "/" || !/^(localhost|127(?:\.\d{1,3}){3}|\[::1\])$/i.test(url.hostname)) {
    throw new DaemonError("E_INVALID_DAEMON_ENDPOINT", 0);
  }
  return url;
}

function validateEndpoint(endpoint: DaemonEndpoint) {
  const http = localOrigin(endpoint.base_url, ["http:", "https:"]);
  const scheme = http.protocol === "https:" ? "wss:" : "ws:";
  const ws = localOrigin(endpoint.ws_url ?? http.origin.replace(/^https?:/, scheme), [scheme]);
  if (ws.host !== http.host || typeof endpoint.token !== "string" || !/^[!-~]+$/.test(endpoint.token)) {
    throw new DaemonError("E_INVALID_DAEMON_ENDPOINT", 0);
  }
  return { http: http.origin, ws: ws.origin, token: endpoint.token };
}

function fileRoot(path: string): URL {
  const normalized = path.startsWith("/") ? path : path.replaceAll("\\", "/")
    .replace(/^\/\/\?\/UNC\//i, "//").replace(/^\/\/\?\//, "");
  const root = normalized.replace(/\/+$/, "");
  if (root === "" && path.startsWith("/")) return new URL("file:///");
  if (root.startsWith("//")) {
    const [host, ...segments] = root.slice(2).split("/");
    return new URL(`file://${host}/${segments.map(encodeURIComponent).join("/")}/`);
  }
  const drive = /^[A-Za-z]:/.test(root);
  if (!root.startsWith("/") && !drive) throw new DaemonError("E_INVALID_PARAMS", 0);
  const encoded = root.split("/").map((part, i) => drive && i === 0 ? part : encodeURIComponent(part));
  return new URL(`file://${drive ? "/" : ""}${encoded.join("/")}/`);
}

function relativePath(path: string): boolean {
  return !!path && !/[\\:\0]/.test(path) && path.split("/").every(part =>
    part !== "" && part !== "." && part !== ".." && part.toLowerCase() !== ".git");
}

function readLspReply<T>(message: unknown, id: string, status = 0): T {
  const frame = record(message);
  if (!frame || frame.jsonrpc !== "2.0" || frame.id !== id) {
    if (status >= 400 && frame?.jsonrpc !== "2.0") throw wireError(message, status);
    throw new DaemonError("E_INVALID_LSP_REPLY", status);
  }
  const error = record(frame.error);
  if (error) {
    const details = record(error.data);
    const code = typeof details?.code === "string" ? details.code
      : error.code === -32601 ? "E_LSP_METHOD_UNSUPPORTED" : "E_LSP_REQUEST_FAILED";
    throw new DaemonError(code, typeof details?.status === "number" ? details.status : status, details);
  }
  if (status >= 400 || !("result" in frame)) throw new DaemonError("E_INVALID_LSP_REPLY", status);
  return frame.result as T;
}

function waitFor<T>(task: Promise<T>, signal: AbortSignal): Promise<T> {
  if (signal.aborted) return Promise.reject(signal.reason);
  return new Promise((resolve, reject) => {
    const abort = () => reject(signal.reason);
    signal.addEventListener("abort", abort, { once: true });
    void task.then(resolve, reject).finally(() => signal.removeEventListener("abort", abort));
  });
}

function applyChanges(text: string, changes: readonly LspContentChange[]): string {
  for (const { range, text: inserted } of changes) {
    if (!range) {
      text = inserted;
      continue;
    }
    const lineStarts = [0, ...[...text.matchAll(/\r\n|\n|\r/g)].map(match => match.index + match[0].length)];
    const offset = ({ line, character }: LspPosition) => (lineStarts[line] ?? text.length) + character;
    text = text.slice(0, offset(range.start)) + inserted + text.slice(offset(range.end));
  }
  return text;
}

function validDiagnostic(value: unknown): value is LspDiagnostic {
  const item = record(value);
  const range = record(item?.range);
  const validPosition = (position: unknown) => {
    const point = record(position);
    return [point?.line, point?.character].every(value => typeof value === "number"
      && Number.isSafeInteger(value) && value >= 0);
  };
  return typeof item?.message === "string" && validPosition(range?.start) && validPosition(range?.end);
}

/** Synchronizes editor documents and forwards language requests through the local daemon. */
export class LspBridge {
  /** Language features advertised by this bridge. */
  readonly capabilities = liveLspCapabilities;
  readonly #route: string;
  readonly #root: URL;
  readonly #resolve: () => Promise<DaemonEndpoint | undefined>;
  readonly #preferSocket: boolean;
  readonly #lifetime = new AbortController();
  readonly #documents = new Map<string, DocumentState>();
  readonly #pending = new Map<string, Pending>();
  readonly #diagnostics = new Set<DiagnosticListener>();
  readonly #diagnosticsByUri = new Map<string, readonly LspDiagnostic[]>();
  #socket?: WebSocket;
  #socketUri?: string;
  #connecting?: Promise<WebSocket>;
  #retryAfter = 0;
  #retryTimer?: ReturnType<typeof setTimeout>;
  #requestId = 0;

  /** Creates a bridge scoped to one space and workspace root. */
  constructor({ spaceId, rootPath, endpoint, transport }: Options) {
    this.#route = `/api/v1/spaces/${encodeURIComponent(spaceId)}/lsp`;
    this.#root = fileRoot(rootPath);
    this.#resolve = typeof endpoint === "function" ? endpoint : endpoint ? async () => endpoint : discover;
    this.#preferSocket = transport !== "http";
  }

  /** Encodes a workspace-relative path as a file URI. */
  uriForPath(path: string): string {
    if (!relativePath(path)) throw new DaemonError("E_PATH_OUTSIDE_WORKSPACE", 403);
    return this.#root.href + path.split("/").map(encodeURIComponent).join("/");
  }

  /** Decodes a workspace file URI to a relative path, when possible. */
  pathForUri(uri: string): string | undefined {
    if (!uri.startsWith("file://") || /%2f|[\\\0\n\r\t?#]/i.test(uri)) return;
    const url = parseUrl(uri);
    if (!url || url.protocol !== "file:" || url.host !== this.#root.host || url.search || url.hash) return;
    try {
      const root = decodeURIComponent(this.#root.pathname);
      const path = decodeURIComponent(url.pathname);
      if (!path.startsWith(root)) return;
      const relative = path.slice(root.length);
      if (relativePath(relative)) return relative;
    } catch { /* A language server may return a malformed URI. */ }
  }

  /** Registers a document and opens it with the connected language server. */
  openDocument(path: string, languageId: string, text: string): void {
    if (this.#lifetime.signal.aborted) return;
    const uri = this.uriForPath(path);
    if (this.#documents.has(uri)) return;
    const document: DocumentState = { languageId, text, version: 1, changes: [], notified: false, views: 0 };
    this.#documents.set(uri, document);
    if (this.#socket) this.#notifyOpen(uri, document);
    else if (this.#preferSocket) void this.#connect(uri).catch(() => {});
  }

  /** Registers a view and returns a release function that closes the last view. */
  trackDocument(path: string, languageId: string, text: string): () => void {
    this.openDocument(path, languageId, text);
    const uri = this.uriForPath(path);
    const document = this.#documents.get(uri);
    if (!document) return () => {};
    document.views++;
    return () => {
      if (this.#documents.get(uri) !== document) return;
      if (--document.views === 0) this.#closeDocument(uri);
    };
  }

  /** Updates document text and queues incremental changes for delivery. */
  changeDocument(path: string, changes: readonly LspContentChange[], currentText?: string): void {
    const uri = this.uriForPath(path);
    const document = this.#documents.get(uri);
    if (!document || !changes.length) return;
    const text = currentText ?? applyChanges(document.text, changes);
    if (document.text === text) return;
    document.text = text;
    document.version++;
    document.changes.push(...changes);
    clearTimeout(document.timer);
    document.timer = setTimeout(() => this.#flush(uri, document), CHANGE_DELAY);
  }

  /** Flushes document changes before notifying the language server of a save. */
  saveDocument(path: string, text?: string): void {
    const uri = this.uriForPath(path);
    const document = this.#documents.get(uri);
    if (!document) return;
    this.#flush(uri, document);
    document.pendingSave = !document.notified || !this.#notifySave(uri, text);
  }

  /** Closes a tracked document by workspace-relative path. */
  closeDocument(path: string): void {
    this.#closeDocument(this.uriForPath(path));
  }

  /** Subscribes to diagnostic updates and returns an unsubscribe function. */
  onDiagnostics(listener: DiagnosticListener): () => void {
    this.#diagnostics.add(listener);
    return () => { this.#diagnostics.delete(listener); };
  }

  /** Returns the latest diagnostics for a workspace document. */
  diagnosticsForPath(path: string): readonly LspDiagnostic[] {
    return this.#diagnosticsByUri.get(this.uriForPath(path)) ?? [];
  }

  /** Closes tracked documents and releases transport and diagnostic subscriptions. */
  dispose(): void {
    for (const uri of this.#documents.keys()) this.#closeDocument(uri);
    this.#lifetime.abort();
    clearTimeout(this.#retryTimer);
    this.#diagnostics.clear();
    this.#diagnosticsByUri.clear();
  }

  /** Requests hover information at the given position. */
  hover(path: string, position: LspPosition, signal?: AbortSignal) {
    return this.#request<LspHover | null>(path, "textDocument/hover", { position }, signal);
  }

  /** Requests definition locations for the symbol at the given position. */
  definition(path: string, position: LspPosition, signal?: AbortSignal) {
    return this.#request<LspLocation[]>(path, "textDocument/definition", { position }, signal);
  }

  /** Requests type definition locations for the symbol at the given position. */
  typeDefinition(path: string, position: LspPosition, signal?: AbortSignal) {
    return this.#request<LspLocation[]>(path, "textDocument/typeDefinition", { position }, signal);
  }

  /** Requests implementation locations for the symbol at the given position. */
  implementation(path: string, position: LspPosition, signal?: AbortSignal) {
    return this.#request<LspLocation[]>(path, "textDocument/implementation", { position }, signal);
  }

  /** Requests reference locations, optionally including declarations. */
  references(path: string, position: LspPosition, includeDeclaration: boolean, signal?: AbortSignal) {
    return this.#request<LspLocation[]>(path, "textDocument/references", {
      position, context: { includeDeclaration },
    }, signal);
  }

  /** Requests the symbol tree for a document. */
  documentSymbols(path: string, signal?: AbortSignal) {
    return this.#request<LspDocumentSymbol[]>(path, "textDocument/documentSymbol", {}, signal);
  }

  /** Searches workspace symbols through the server associated with the given document. */
  workspaceSymbols(path: string, query: string, signal?: AbortSignal) {
    return this.#request<LspWorkspaceSymbol[]>(path, "workspace/symbol", { query }, signal);
  }

  /** Requests completions using the editor trigger context. */
  completion(path: string, position: LspPosition, context: { triggerKind: number; triggerCharacter?: string }, signal?: AbortSignal) {
    return this.#request<LspCompletionItem[] | { items: LspCompletionItem[]; isIncomplete: boolean } | null>(
      path, "textDocument/completion", { position, context }, signal);
  }

  /** Fetches additional details and edits for a completion item. */
  resolveCompletion(path: string, item: LspCompletionItem, signal?: AbortSignal) {
    return this.#request<LspCompletionItem>(path, "completionItem/resolve", { ...item }, signal);
  }

  /** Checks whether a symbol can be renamed and requests its rename range. */
  prepareRename(path: string, position: LspPosition, signal?: AbortSignal) {
    return this.#request<LspPrepareRename | null>(path, "textDocument/prepareRename", { position }, signal);
  }

  /** Requests a workspace edit for the new symbol name. */
  rename(path: string, position: LspPosition, newName: string, signal?: AbortSignal) {
    return this.#request<LspWorkspaceEdit | null>(path, "textDocument/rename", { position, newName }, signal);
  }

  /** Requests available actions for a document range and diagnostic context. */
  codeActions(path: string, range: LspRange, context: {
    diagnostics: readonly LspDiagnostic[]; only?: string[]; triggerKind: number;
  }, signal?: AbortSignal) {
    return this.#request<LspCodeAction[] | null>(path, "textDocument/codeAction", { range, context }, signal);
  }

  /** Fetches missing details for a candidate code action. */
  resolveCodeAction(path: string, action: LspCodeAction, signal?: AbortSignal) {
    return this.#request<LspCodeAction>(path, "codeAction/resolve", { ...action }, signal);
  }

  async #endpoint() {
    const endpoint = await this.#resolve();
    if (!endpoint) throw new DaemonError("E_DAEMON_UNCONFIGURED", 0);
    return validateEndpoint(endpoint);
  }

  async #post(path: string, signal: AbortSignal, body?: unknown, endpoint?: ReturnType<typeof validateEndpoint>) {
    signal.throwIfAborted();
    const target = endpoint ?? await waitFor(this.#endpoint(), signal);
    const headers = new Headers({ Authorization: `Bearer ${target.token}` });
    if (body !== undefined) headers.set("Content-Type", "application/json");
    return fetch(target.http + path, {
      method: "POST", signal, headers, cache: "no-store", credentials: "omit", redirect: "error",
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  }

  async #request<T>(path: string, method: string, params: RequestFrame["params"], signal?: AbortSignal): Promise<T> {
    const uri = this.uriForPath(path);
    const scoped = method.startsWith("textDocument/");
    const frame: RequestFrame = {
      jsonrpc: "2.0", id: `lsp-${++this.#requestId}`, method,
      params: scoped ? { ...params, textDocument: { uri } } : params,
    };
    const active = AbortSignal.any([this.#lifetime.signal, AbortSignal.timeout(REQUEST_TIMEOUT), ...(signal ? [signal] : [])]);
    active.throwIfAborted();
    if (this.#preferSocket) {
      const socket = await waitFor(this.#connect(uri), active).catch(() => undefined);
      active.throwIfAborted();
      // A workspace query uses the handshake URI to pick its language server.
      // HTTP carries an explicit anchor if the requested document has changed.
      if (socket && (scoped || this.#socketUri === uri)) {
        const document = this.#documents.get(uri);
        if (document) this.#flush(uri, document);
        try {
          return await this.#socketRequest<T>(socket, frame, active);
        } catch (error) {
          if (!(error instanceof SocketUnavailable)) throw error;
        }
      }
    }
    const response = await this.#post(`${this.#route}/request`, active, scoped ? frame : { uri, request: frame });
    const body: unknown = await response.json().catch(() => undefined);
    active.throwIfAborted();
    return readLspReply<T>(body, frame.id, response.status);
  }

  #connect(uri: string): Promise<WebSocket> {
    if (this.#socket?.readyState === 1) return Promise.resolve(this.#socket);
    if (this.#connecting) return this.#connecting;
    if (this.#lifetime.signal.aborted || typeof WebSocket === "undefined" || Date.now() < this.#retryAfter) {
      return Promise.reject(new SocketUnavailable());
    }
    const connecting = this.#openSocket(uri).catch(error => {
      this.#retryAfter = Date.now() + RETRY_DELAY;
      this.#scheduleReconnect();
      throw error;
    }).finally(() => { this.#connecting = undefined; });
    this.#connecting = connecting;
    return connecting;
  }

  async #openSocket(uri: string): Promise<WebSocket> {
    const life = this.#lifetime.signal;
    const connecting = AbortSignal.any([life, AbortSignal.timeout(CONNECT_TIMEOUT)]);
    const endpoint = await waitFor(this.#endpoint(), connecting);
    connecting.throwIfAborted();
    const response = await this.#post("/events/ticket", connecting, undefined, endpoint);
    const body: unknown = await response.json().catch(() => undefined);
    if (!response.ok) throw wireError(body, response.status);
    const ticket = record(body)?.ticket;
    if (typeof ticket !== "string" || !ticket) throw new DaemonError("E_INVALID_DAEMON_TICKET", 0);
    connecting.throwIfAborted();
    const url = new URL(endpoint.ws + this.#route);
    url.searchParams.set("ticket", ticket);
    const socket = new WebSocket(url.href);
    return new Promise((resolve, reject) => {
      const close = () => {
        connecting.removeEventListener("abort", close);
        life.removeEventListener("abort", close);
        socket.onopen = socket.onclose = socket.onerror = socket.onmessage = null;
        if (this.#socket === socket) {
          this.#socket = undefined;
          this.#socketUri = undefined;
          this.#retryAfter = Date.now() + RETRY_DELAY;
          for (const document of this.#documents.values()) document.notified = false;
          for (const complete of this.#pending.values()) complete(undefined, new SocketUnavailable());
          this.#scheduleReconnect();
        }
        socket.close();
        reject(new SocketUnavailable());
      };
      socket.onclose = socket.onerror = close;
      socket.onmessage = message => this.#receive(message.data);
      socket.onopen = () => {
        try {
          socket.send(JSON.stringify({ uri, language_id: this.#documents.get(uri)?.languageId || undefined }));
          connecting.removeEventListener("abort", close);
          life.addEventListener("abort", close, { once: true });
          this.#socket = socket;
          this.#socketUri = uri;
          for (const [uri, document] of this.#documents) this.#notifyOpen(uri, document);
          resolve(socket);
        } catch { close(); }
      };
      connecting.addEventListener("abort", close, { once: true });
    });
  }

  #socketRequest<T>(socket: WebSocket, frame: RequestFrame, signal: AbortSignal): Promise<T> {
    return new Promise((resolve, reject) => {
      const { id } = frame;
      const finish: Pending = (message, error) => {
        this.#pending.delete(id);
        signal.removeEventListener("abort", abort);
        try {
          if (error !== undefined) throw error;
          resolve(readLspReply<T>(message, id));
        } catch (error) { reject(error); }
      };
      const abort = () => finish(undefined, signal.reason);
      this.#pending.set(id, finish);
      signal.addEventListener("abort", abort, { once: true });
      try {
        if (socket.readyState !== 1) throw new SocketUnavailable();
        const wire = JSON.stringify(frame);
        if (wire.length > MAX_SOCKET_MESSAGE_BYTES || utf8.encode(wire).byteLength > MAX_SOCKET_MESSAGE_BYTES) {
          throw new SocketUnavailable();
        }
        socket.send(wire);
      } catch { finish(undefined, new SocketUnavailable()); }
    });
  }

  #receive(raw: unknown): void {
    if (typeof raw !== "string") return;
    let message: Readonly<Record<string, unknown>> | undefined;
    try { message = record(JSON.parse(raw)); } catch { return; }
    if (message?.jsonrpc !== "2.0") return;
    if (typeof message.id === "string") this.#pending.get(message.id)?.(message);
    if (message.method !== "textDocument/publishDiagnostics") return;
    const params = record(message.params);
    if (typeof params?.uri !== "string" || !Array.isArray(params.diagnostics)) return;
    const path = this.pathForUri(params.uri);
    if (!path) return;
    const uri = this.uriForPath(path);
    const document = this.#documents.get(uri);
    if (!document || (typeof params.version === "number" && document.version !== params.version)) return;
    this.#publishDiagnostics(uri, params.diagnostics.filter(validDiagnostic));
  }

  #publishDiagnostics(uri: string, diagnostics: readonly LspDiagnostic[]): void {
    if (diagnostics.length) this.#diagnosticsByUri.set(uri, diagnostics);
    else this.#diagnosticsByUri.delete(uri);
    for (const listener of this.#diagnostics) listener(uri, diagnostics);
  }

  #scheduleReconnect(): void {
    if (this.#lifetime.signal.aborted || !this.#documents.size || this.#retryTimer !== undefined) return;
    this.#retryTimer = setTimeout(() => {
      this.#retryTimer = undefined;
      const uri = this.#documents.keys().next().value;
      if (uri) void this.#connect(uri).catch(() => {});
    }, Math.max(0, this.#retryAfter - Date.now()));
  }

  #notify(method: string, params: RequestFrame["params"]): boolean {
    const socket = this.#socket;
    if (socket?.readyState !== 1) return false;
    const wire = JSON.stringify({ jsonrpc: "2.0", method, params });
    // Oversized notifications would disconnect the entire shared query socket.
    if (wire.length > MAX_SOCKET_MESSAGE_BYTES || utf8.encode(wire).byteLength > MAX_SOCKET_MESSAGE_BYTES) return false;
    try {
      socket.send(wire);
      return true;
    } catch {
      socket.close();
      return false;
    }
  }

  #notifyOpen(uri: string, document: DocumentState): void {
    clearTimeout(document.timer);
    const { languageId, version, text } = document;
    const textDocument = { uri, languageId, version };
    document.notified = this.#notify("textDocument/didOpen", { textDocument: { ...textDocument, text } })
      || this.#notify("textDocument/didOpen", { textDocument });
    if (!document.notified) return;
    document.changes = [];
    if (document.pendingSave) document.pendingSave = !this.#notifySave(uri);
  }

  #notifySave(uri: string, text?: string): boolean {
    const textDocument = { uri };
    return this.#notify("textDocument/didSave", { textDocument, text })
      || (text !== undefined && this.#notify("textDocument/didSave", { textDocument }));
  }

  #flush(uri: string, document: DocumentState): void {
    clearTimeout(document.timer);
    if (!document.changes.length) return;
    const contentChanges = document.changes;
    document.changes = [];
    if (!document.notified) {
      this.#notifyOpen(uri, document);
      return;
    }
    const textDocument = { uri, version: document.version };
    if (this.#notify("textDocument/didChange", { textDocument, contentChanges })) return;
    if (this.#notify("textDocument/didChange", { textDocument, contentChanges: [{ text: document.text }] })) return;
    this.#notify("textDocument/didClose", { textDocument: { uri } });
    document.notified = false;
  }

  #closeDocument(uri: string): void {
    const document = this.#documents.get(uri);
    if (!document) return;
    this.#flush(uri, document);
    this.#documents.delete(uri);
    if (this.#diagnosticsByUri.has(uri)) this.#publishDiagnostics(uri, []);
    if (document.notified) this.#notify("textDocument/didClose", { textDocument: { uri } });
  }
}
