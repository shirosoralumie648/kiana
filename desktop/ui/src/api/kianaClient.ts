/** Desktop client for the local Kiana daemon, including event replay and workspace commands. */

import {
  DaemonError, needsSnapshot, readEvent, readReply, readSessionEvent, readSnapshot, record, rpcFrame, wireError,
} from "./kianaWire.ts";
import type {
  DaemonEndpoint, DaemonEvent, DaemonSessionEvent, DaemonSnapshot, FileOpRequest, FileReadResponse,
  FileTreeNode, FileTreeQuery, FileWriteRequest, FileWriteResponse, GitDiffQuery, GitDiffResponse,
  GitHunkRequest, GitStatusResponse, SpaceInfo, TerminalCreateRequest, TerminalCreateResponse,
} from "./kianaWire.ts";
import type {
  ActiveModelState, DetectLocalModelsResult, DiscoveryResult, ModelsCatalog, PreflightRequest,
  PreflightResult, ProviderPatch, SetActiveModelRequest,
} from "./models.ts";
import type {
  CharterDocument, FleetAction, FleetPatchAction, FleetPatchResponse, FleetTree, RoleCharter, WorkflowAction,
  WorkflowDefinition, WorkflowDocument,
} from "./fleet.ts";
import { invokeNative, isNativeDesktop } from "./native.ts";
import type { CommandAccepted, SessionCompact, SessionCompacted, SessionHandoff, SessionHandoffResult, WorkCommandRequest } from "./schema.ts";

export type * from "./kianaWire.ts";
export { DaemonError } from "./kianaWire.ts";

/** Connection state presented by the desktop workbench. */
export type DaemonStatus = "connecting" | "online" | "reconnecting" | "unconfigured";

/** Callbacks for connection state, live events, and foreground snapshots. */
export interface DaemonObserver {
  onStatus(status: DaemonStatus): void;
  onEvent(event: DaemonEvent): void;
  onSnapshot(snapshot: DaemonSnapshot, spaceId?: string, daemonSessionId?: string, resnapshot?: boolean): void;
  onSessionUnavailable?(spaceId: string): void;
  onSequence?(seq: number): void;
  onSessionEvent?(event: DaemonSessionEvent): void;
}

/** Summary of a Work item shown in the workbench. */
export interface LiveWorkHeader {
  readonly workId: number;
  readonly workUid: string;
  readonly objective: string;
  readonly revision: number;
  readonly ownerEpoch?: number;
  readonly state?: string;
  readonly control?: { readonly paused?: boolean };
}

/** File list and redaction counts for a safe-to-share diagnostic bundle. */
export interface DiagnosticBundlePreview {
  readonly format: "zip";
  readonly entries: readonly string[];
  readonly redaction: { readonly total: number; readonly log?: { readonly omitted: boolean } };
}

/** Available Works and current focus reported by the daemon. */
export interface LiveWorkList {
  readonly works: readonly LiveWorkHeader[];
  readonly active_work_id: number | null;
}

interface LiveWorkFocus {
  readonly active_work_id: LiveWorkList["active_work_id"];
}

/** User response to a pending extension prompt. */
export type ExtensionUiReply = { readonly confirmed: boolean } | { readonly value: string } | { readonly cancelled: true };

interface ClientOptions {
  readonly endpoint?: DaemonEndpoint | (() => Promise<DaemonEndpoint | undefined>);
}

interface Endpoint {
  readonly http: string;
  readonly ws: string;
  readonly token: string;
}

interface EventPage {
  readonly events: readonly unknown[];
  readonly since: number;
}

interface Cursors {
  ide: number | undefined;
  daemonSessionId: string | undefined;
  session: number | undefined;
  sessionId: string | undefined;
}

const SPACES = "/api/v1/spaces";
const MODELS = "/api/v1/models";
const PROVIDERS = "/api/v1/providers";
const REQUEST_TIMEOUT = 10_000;
const MODEL_PROBE_TIMEOUT = 45_000;
const SESSION_OPERATION_TIMEOUT = 120_000;
const STREAM_TIMEOUT = 45_000;
const MIN_RECONNECT = 250;
const MAX_RECONNECT = 8_000;
const STABLE_CONNECTION = 15_000;

/** Reports whether the native host exposes a directory picker. */
export function hasDaemonFolderPicker(): boolean {
  return isNativeDesktop();
}

/** Opens the native directory picker and returns the chosen path or null. */
export async function pickDaemonFolder(): Promise<string | null> {
  if (!isNativeDesktop()) return null;
  const path = await invokeNative("pick_folder");
  return typeof path === "string" && path.length ? path : null;
}

async function discover(): Promise<DaemonEndpoint | undefined> {
  if (isNativeDesktop()) return await invokeNative("get_daemon_endpoint") as DaemonEndpoint;
  const base_url = import.meta.env?.VITE_KIANA_DAEMON_URL;
  const token = import.meta.env?.VITE_KIANA_HOST_TOKEN;
  if (base_url && token) return { base_url, token };
}

function localUrl(value: string, protocols: readonly string[]): URL {
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    throw new DaemonError("E_INVALID_DAEMON_ENDPOINT", 0);
  }
  if (!protocols.includes(url.protocol) || url.username || url.password || url.search || url.hash
    || url.pathname !== "/" || !/^(localhost|127(?:\.\d{1,3}){3}|\[::1\])$/i.test(url.hostname)) {
    throw new DaemonError("E_INVALID_DAEMON_ENDPOINT", 0);
  }
  return url;
}

function validate(endpoint: DaemonEndpoint): Endpoint {
  const http = localUrl(endpoint.base_url, ["http:", "https:"]);
  const wsProtocol = http.protocol === "https:" ? "wss:" : "ws:";
  const ws = localUrl(endpoint.ws_url ?? http.origin.replace(/^https?:/, wsProtocol), [wsProtocol]);
  if (http.host !== ws.host || typeof endpoint.token !== "string" || !/^[!-~]+$/.test(endpoint.token)) {
    throw new DaemonError("E_INVALID_DAEMON_ENDPOINT", 0);
  }
  return { http: http.origin, ws: ws.origin, token: endpoint.token };
}

function spaceRoute(spaceId: string, path: string): string {
  return `${SPACES}/${encodeURIComponent(spaceId)}/${path}`;
}

function providerRoute(providerId: string): string {
  return `${PROVIDERS}/${encodeURIComponent(providerId)}`;
}

function query(path: string, values: object): string {
  const params = new URLSearchParams();
  for (const [key, value] of Object.entries(values)) {
    if (value !== undefined) params.set(key, String(value));
  }
  const encoded = params.toString();
  return encoded ? `${path}?${encoded}` : path;
}

function sleep(ms: number, signal: AbortSignal): Promise<void> {
  if (signal.aborted) return Promise.resolve();
  return new Promise(resolve => {
    const done = () => {
      clearTimeout(timer);
      signal.removeEventListener("abort", done);
      resolve();
    };
    const timer = setTimeout(done, ms);
    signal.addEventListener("abort", done, { once: true });
  });
}

async function responseBody(response: Response): Promise<unknown> {
  const content = await response.text();
  if (!response.headers.get("content-type")?.includes("application/json")) return content;
  try {
    return JSON.parse(content) as unknown;
  } catch {
    throw new DaemonError("E_INVALID_DAEMON_REPLY", response.status);
  }
}

/** Manages authenticated daemon requests and subscribes to desktop event streams. */
export class KianaDaemonClient {
  readonly #resolve: () => Promise<DaemonEndpoint | undefined>;
  #endpoint?: Endpoint;
  #hello?: Promise<void>;
  #stream?: AbortController;
  #sessionSpace?: string;
  #switchSession?: () => void;
  #lastSeq = 0;
  #requestId = 0;

  /** Creates a client with optional endpoint discovery overrides. */
  constructor(options: ClientOptions = {}) {
    const endpoint = options.endpoint;
    this.#resolve = !endpoint ? discover : typeof endpoint === "function" ? endpoint : async () => endpoint;
  }

  /** Most recent foreground event sequence consumed by the client. */
  get lastSeq(): number {
    return this.#lastSeq;
  }

  /** Starts observation and returns a function that stops this subscription. */
  start(observer: DaemonObserver): () => void {
    this.#stream?.abort();
    const stream = new AbortController();
    this.#stream = stream;
    observer.onStatus("connecting");
    void this.#maintain(observer, stream.signal);
    return () => {
      stream.abort();
      if (this.#stream === stream) this.#stream = undefined;
    };
  }

  /** Checks whether the daemon returns its healthy status marker. */
  async health(): Promise<boolean> {
    return (await this.#request("GET", "/healthz", undefined, undefined, false)) === "ok";
  }

  /** Negotiates the protocol and sends an RPC request, retrying after a daemon restart when required. */
  rpc<T = unknown>(method: string, params: Readonly<Record<string, unknown>> = {}): Promise<T> {
    const send = () => this.#sendRpc<T>(method, params);
    return method === "hello" ? send() : this.#withNegotiation(send);
  }

  /** Reads and validates the foreground snapshot for the selected space. */
  async snapshot(spaceId?: string): Promise<DaemonSnapshot> {
    return readSnapshot(await this.rpc("foreground.snapshot", spaceId ? { space_id: spaceId } : {}));
  }

  /** Compacts the selected conversation with its current focus binding. */
  compactSession(spaceId: string | undefined, request: SessionCompact): Promise<SessionCompacted> {
    const params = { ...request, space_id: spaceId };
    return this.#withNegotiation(() => this.#sendRpc("session.compact", params, SESSION_OPERATION_TIMEOUT));
  }

  /** Builds a handoff for the selected session and Work. */
  handoffSession(spaceId: string | undefined, request: SessionHandoff): Promise<SessionHandoffResult> {
    return this.rpc("session.handoff", { ...request, space_id: spaceId });
  }

  /** Changes the space whose session events the active observer receives. */
  selectSessionSpace(spaceId?: string): void {
    if (spaceId === this.#sessionSpace) return;
    this.#sessionSpace = spaceId;
    this.#switchSession?.();
  }

  /** Lists Work items, optionally scoped to a space. */
  listWork(spaceId?: string): Promise<LiveWorkList> {
    return this.#request("GET", query("/work", { space_id: spaceId }));
  }

  /** Creates Work with an objective and acceptance criteria in the specified space. */
  createWork(spaceId: string, objective: string, acceptanceCriteria: readonly string[]): Promise<LiveWorkFocus & { readonly work: LiveWorkHeader }> {
    return this.#request("POST", "/work", { space_id: spaceId, objective, acceptance_criteria: acceptanceCriteria });
  }

  /** Focuses a Work and returns the resulting focus state. */
  focusWork(spaceId: string, workId: number): Promise<LiveWorkFocus> {
    return this.#request("POST", "/work/focus", { space_id: spaceId, work_id: workId });
  }

  /** Clears Work focus in the space. */
  unfocusWork(spaceId: string): Promise<LiveWorkFocus> {
    return this.#request("POST", "/work/unfocus", { space_id: spaceId });
  }

  /** Executes a Work mutation against the revision displayed in the selected space. */
  workCommand(spaceId: string, request: WorkCommandRequest & { expected_revision: number }): Promise<CommandAccepted> {
    const body = { ...request, space_id: spaceId };
    const timeout = request.command === "acceptance.prove" ? SESSION_OPERATION_TIMEOUT : REQUEST_TIMEOUT;
    return this.#withNegotiation(() => this.#request("POST", "/work/command", body, undefined, true, undefined, timeout));
  }

  /** Previews the files and redaction count in the daemon's diagnostic bundle. */
  previewDiagnosticBundle(): Promise<DiagnosticBundlePreview> {
    return this.#request("GET", "/api/v1/diagnostics/bundle/preview");
  }

  /** Downloads the daemon's redacted diagnostic archive. */
  async exportDiagnosticBundle(): Promise<Blob> {
    const response = await this.#fetch("POST", "/api/v1/diagnostics/bundle/export", undefined, AbortSignal.timeout(REQUEST_TIMEOUT));
    if (!response.ok) throw wireError(await responseBody(response), response.status);
    if (response.headers.get("content-type")?.split(";", 1)[0] !== "application/zip") {
      throw new DaemonError("E_INVALID_DIAGNOSTIC_BUNDLE", response.status);
    }
    return response.blob();
  }

  /** Sends the user's decision for a pending extension prompt. */
  respondToExtension(requestId: string, reply: ExtensionUiReply): Promise<{ readonly ok: true }> {
    return this.#request("POST", "/extension/ui/respond", { request_id: requestId, ...reply });
  }

  /** Lists workspace spaces registered with the daemon. */
  listSpaces(): Promise<readonly SpaceInfo[]> {
    return this.#request("GET", SPACES);
  }

  /** Opens the directory as a daemon-managed space. */
  openSpace(path: string): Promise<SpaceInfo> {
    return this.#request("POST", `${SPACES}/open`, { path });
  }

  /** Updates the space's trust setting. */
  trustSpace(spaceId: string, trusted = true): Promise<SpaceInfo> {
    return this.#request("POST", spaceRoute(spaceId, "trust"), { trusted });
  }

  /** Loads file tree entries within a space. */
  tree(spaceId: string, options: FileTreeQuery = {}): Promise<readonly FileTreeNode[]> {
    return this.#request("GET", query(spaceRoute(spaceId, "tree"), options));
  }

  /** Reads a workspace file with the daemon's metadata and ETag. */
  readFile(spaceId: string, path: string): Promise<FileReadResponse> {
    return this.#request("GET", query(spaceRoute(spaceId, "file"), { path }));
  }

  /** Writes a workspace file against its expected ETag. */
  writeFile(spaceId: string, file: FileWriteRequest): Promise<FileWriteResponse> {
    return this.#request("PUT", spaceRoute(spaceId, "file"), file);
  }

  /** Creates, deletes, or renames a file or directory in the space. */
  fileOp(spaceId: string, operation: FileOpRequest): Promise<{ readonly ok: boolean }> {
    return this.#request("POST", spaceRoute(spaceId, "file-ops"), operation);
  }

  /** Reads Git status for the space. */
  gitStatus(spaceId: string): Promise<GitStatusResponse> {
    return this.#request("GET", spaceRoute(spaceId, "git/status"));
  }

  /** Reads a workspace Git diff for the requested scope. */
  gitDiff(spaceId: string, options: GitDiffQuery = {}): Promise<GitDiffResponse> {
    return this.#request("GET", query(spaceRoute(spaceId, "git/diff"), options));
  }

  /** Applies a Git hunk action and returns its undo identifier. */
  gitHunk(spaceId: string, request: GitHunkRequest): Promise<{ readonly ok: true; readonly undo_id: string }> {
    return this.#request("POST", spaceRoute(spaceId, "git/hunk"), request);
  }

  /** Creates a daemon-managed terminal in the space. */
  createTerminal(spaceId: string, terminal: TerminalCreateRequest): Promise<TerminalCreateResponse> {
    return this.#request("POST", spaceRoute(spaceId, "terminals"), terminal);
  }

  /** Opens a ticket-authenticated socket for a terminal. */
  terminalSocket(spaceId: string, terminalId: string): Promise<WebSocket> {
    return this.#ticketSocket(spaceRoute(spaceId, `terminals/${encodeURIComponent(terminalId)}`));
  }

  /** Loads the model and provider catalog. */
  listModels(): Promise<ModelsCatalog> {
    return this.#request("GET", MODELS);
  }

  /** Reads the active model and thinking settings. */
  getActiveModel(): Promise<ActiveModelState> {
    return this.#request("GET", `${MODELS}/active`);
  }

  /** Changes the active model and thinking settings. */
  setActiveModel(request: SetActiveModelRequest): Promise<ActiveModelState> {
    return this.#request("PUT", `${MODELS}/active`, request);
  }

  /** Probes supported local model endpoints. */
  detectLocalModels(): Promise<DetectLocalModelsResult> {
    return this.#request("POST", `${MODELS}/detect-local`, undefined, undefined, true, undefined, MODEL_PROBE_TIMEOUT);
  }

  /** Creates or updates a provider and returns the resulting catalog. */
  saveProvider(providerId: string, patch: ProviderPatch, create = false): Promise<ModelsCatalog> {
    return this.#request(create ? "POST" : "PUT", providerRoute(providerId), patch);
  }

  /** Removes a provider and returns the resulting catalog. */
  deleteProvider(providerId: string): Promise<ModelsCatalog> {
    return this.#request("DELETE", providerRoute(providerId));
  }

  /** Queries a provider for its available models. */
  discoverModels(providerId: string): Promise<DiscoveryResult> {
    return this.#request("POST", `${providerRoute(providerId)}/discover`, undefined, undefined, true, undefined, MODEL_PROBE_TIMEOUT);
  }

  /** Runs the daemon's connectivity and capability checks for a model. */
  preflightModel(request: PreflightRequest): Promise<PreflightResult> {
    return this.#request("POST", `${MODELS}/preflight`, request, undefined, true, undefined, MODEL_PROBE_TIMEOUT);
  }

  /** Loads the current agent fleet hierarchy. */
  fleetTree(spaceId: string): Promise<FleetTree> {
    return this.#request("GET", query("/api/v1/fleet/tree", { space_id: spaceId }));
  }

  /** Sends a fleet action with its target and parameters. */
  controlFleet(spaceId: string, request: FleetPatchAction): Promise<FleetPatchResponse>;
  controlFleet(spaceId: string, request: FleetAction): Promise<unknown>;
  controlFleet(spaceId: string, { action, ...request }: FleetAction): Promise<unknown> {
    return this.#request("POST", query(`/api/v1/fleet/${action}`, { space_id: spaceId }), request);
  }

  /** Lists saved role charter identifiers. */
  listCharters(spaceId: string): Promise<{ ids: readonly string[] }> {
    return this.#request("GET", query("/api/v1/charters", { space_id: spaceId }));
  }

  /** Loads the saved role charter with the given identifier. */
  charter(spaceId: string, id: string): Promise<CharterDocument> {
    return this.#request("GET", query(`/api/v1/charters/${encodeURIComponent(id)}`, { space_id: spaceId }));
  }

  /** Persists a role charter under its identifier. */
  saveCharter(spaceId: string, charter: RoleCharter): Promise<CharterDocument> {
    return this.#request("PUT", query(`/api/v1/charters/${encodeURIComponent(charter.charter_id)}`, { space_id: spaceId }), charter);
  }

  /** Lists saved workflow identifiers. */
  listWorkflows(spaceId: string): Promise<{ ids: readonly string[] }> {
    return this.#request("GET", query("/api/v1/workflows", { space_id: spaceId }));
  }

  /** Loads the workflow document with the given identifier. */
  workflow(spaceId: string, id: string): Promise<WorkflowDocument> {
    return this.#request("GET", query(`/api/v1/workflows/${encodeURIComponent(id)}`, { space_id: spaceId }));
  }

  /** Persists a workflow from YAML or a structured definition. */
  saveWorkflow(spaceId: string, id: string, document: { yaml: string } | { definition: WorkflowDefinition }): Promise<WorkflowDocument> {
    return this.#request("PUT", query(`/api/v1/workflows/${encodeURIComponent(id)}`, { space_id: spaceId }), document);
  }

  /** Runs a workflow command, applies a live edit, or replays a node. */
  controlWorkflow(spaceId: string, id: string, request: WorkflowAction): Promise<unknown> {
    const path = query(`/api/v1/workflows/${encodeURIComponent(id)}/${request.action}`, { space_id: spaceId });
    switch (request.action) {
      case "run": return this.#request("POST", path, { action: request.command, inputs: request.inputs });
      case "patch_live": return this.#request("POST", path, { edits: [request.edit] });
      case "replay_node": return this.#request("POST", path, { node_id: request.node_id });
    }
  }

  async #current(refresh = false): Promise<Endpoint | undefined> {
    if (!refresh && this.#endpoint) return this.#endpoint;
    const raw = await this.#resolve();
    const current = raw && validate(raw);
    if (this.#endpoint?.http !== current?.http || this.#endpoint?.token !== current?.token) {
      this.#hello = undefined;
    }
    this.#endpoint = current;
    return current;
  }

  async #fetch(
    method: string, path: string, body: unknown, signal: AbortSignal, auth = true, endpoint?: Endpoint,
  ): Promise<Response> {
    const target = endpoint ?? await this.#current();
    if (!target) throw new DaemonError("E_DAEMON_UNCONFIGURED", 0);
    const headers = new Headers();
    if (auth) headers.set("Authorization", `Bearer ${target.token}`);
    if (body !== undefined) headers.set("Content-Type", "application/json");
    return fetch(target.http + path, {
      method, headers, signal, redirect: "error", credentials: "omit", cache: "no-store",
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  }

  async #request<T>(
    method: string, path: string, body?: unknown, signal?: AbortSignal, auth = true, endpoint?: Endpoint,
    timeoutMs = REQUEST_TIMEOUT,
  ): Promise<T> {
    const timeout = AbortSignal.timeout(timeoutMs);
    const active = signal ? AbortSignal.any([signal, timeout]) : timeout;
    const response = await this.#fetch(method, path, body, active, auth, endpoint);
    const result = await responseBody(response);
    if (!response.ok) throw wireError(result, response.status);
    return result as T;
  }

  async #sendRpc<T>(method: string, params: Readonly<Record<string, unknown>>, timeout = REQUEST_TIMEOUT): Promise<T> {
    const id = `ui-${++this.#requestId}`;
    const response = await this.#fetch("POST", "/rpc", rpcFrame(id, method, params), AbortSignal.timeout(timeout));
    return readReply<T>(await responseBody(response), id, response.status);
  }

  async #withNegotiation<T>(send: () => Promise<T>): Promise<T> {
    await this.#negotiate();
    const hello = this.#hello;
    try {
      return await send();
    } catch (error) {
      if (!(error instanceof DaemonError) || error.code !== "E_NOT_INITIALIZED") throw error;
      // A fixed browser URL and token can be reused after an independent daemon restart.
      if (this.#hello === hello) this.#hello = undefined;
      await this.#negotiate();
      return send();
    }
  }

  async #negotiate(): Promise<void> {
    await this.#current();
    if (!this.#hello) {
      const hello = this.#sendRpc("hello", {
        protocol: { min: 1, max: 1 }, protocol_schema: { min: 3, max: 3 },
        client: { purpose: "daemon-rpc" },
      }).then(value => {
        const result = record(value);
        if (result?.protocol !== 1) throw new DaemonError("E_INVALID_DAEMON_HELLO", 0);
      });
      this.#hello = hello;
      void hello.catch(() => { if (this.#hello === hello) this.#hello = undefined; });
    }
    return this.#hello;
  }

  async #ticketSocket(path: string, params = {}, signal?: AbortSignal): Promise<WebSocket> {
    const endpoint = await this.#current();
    const reply = await this.#request<{ ticket: string }>("POST", "/events/ticket", undefined, signal, true, endpoint);
    if (!endpoint || typeof reply.ticket !== "string" || !reply.ticket) {
      throw new DaemonError("E_INVALID_DAEMON_TICKET", 0);
    }
    signal?.throwIfAborted();
    const socket = new WebSocket(endpoint.ws + query(path, { ticket: reply.ticket, ...params }));
    socket.binaryType = "arraybuffer";
    return socket;
  }

  async #maintain(observer: DaemonObserver, signal: AbortSignal): Promise<void> {
    const cursors: Cursors = { ide: undefined, daemonSessionId: undefined, session: undefined, sessionId: undefined };
    let attempt = 0;
    let resnapshot = false;
    while (!signal.aborted) {
      const connection = new AbortController();
      const active = AbortSignal.any([signal, connection.signal]);
      let onlineSince: number | undefined;
      try {
        if (!await this.#current(true)) {
          if (!active.aborted) observer.onStatus("unconfigured");
          return;
        }
        active.throwIfAborted();
        if (!await this.health()) throw new DaemonError("E_DAEMON_HEALTH", 0);
        const snapshot = await this.snapshot();
        active.throwIfAborted();
        if (cursors.daemonSessionId !== snapshot.session_id) {
          cursors.ide = undefined;
          cursors.session = undefined;
        }
        cursors.daemonSessionId = snapshot.session_id;
        let snapshotReady = () => {};
        const waitForSnapshot = new Promise<void>(resolve => { snapshotReady = resolve; });
        const publishSnapshot = async (next: DaemonSnapshot, space?: string) => {
          // Let the observer discard stale state before any recovered IDE events arrive.
          observer.onSnapshot(next, space, snapshot.session_id, resnapshot);
          if (cursors.ide === undefined) await this.#recoverIde(observer, cursors, active);
          resnapshot = false;
          snapshotReady();
        };
        if (!observer.onSessionEvent) await publishSnapshot(snapshot);
        let ideReady = false;
        let sessionReady = !observer.onSessionEvent;
        const publishOnline = () => {
          if (!ideReady || !sessionReady || active.aborted || onlineSince !== undefined) return;
          onlineSince = performance.now();
          observer.onStatus("online");
        };
        await Promise.race([
          waitForSnapshot.then(() => this.#ideEvents(observer, cursors, active, () => {
            ideReady = true;
            publishOnline();
          })),
          ...(observer.onSessionEvent ? [this.#followSessionSpace(observer, cursors, active, snapshot, () => {
            sessionReady = true;
            publishOnline();
          }, publishSnapshot)] : []),
        ]);
      } catch (error) {
        if (signal.aborted) return;
        if (error instanceof DaemonError && error.code === "E_DAEMON_IDE_RESNAPSHOT") {
          cursors.ide = undefined;
          resnapshot = true;
        }
        if (error instanceof DaemonError && ["E_SEQ_GAP", "E_DAEMON_SESSION_RESNAPSHOT"].includes(error.code)) {
          cursors.session = undefined;
        }
      } finally {
        connection.abort();
      }
      if (signal.aborted) return;
      if (onlineSince !== undefined && performance.now() - onlineSince >= STABLE_CONNECTION) attempt = 0;
      observer.onStatus("reconnecting");
      await sleep(Math.min(MAX_RECONNECT, MIN_RECONNECT * 2 ** attempt), signal);
      attempt = Math.min(attempt + 1, 6);
    }
  }

  async #followSessionSpace(
    observer: DaemonObserver, cursors: Cursors, signal: AbortSignal, initial: DaemonSnapshot, ready: () => void,
    publishSnapshot: (snapshot: DaemonSnapshot, space?: string) => Promise<void>,
  ): Promise<void> {
    let first = true;
    while (!signal.aborted) {
      const space = this.#sessionSpace;
      const switching = new AbortController();
      const switchSession = () => switching.abort();
      this.#switchSession = switchSession;
      const selected = AbortSignal.any([signal, switching.signal]);
      try {
        const snapshot = space ? await this.snapshot(space)
          : first ? initial : await this.snapshot();
        first = false;
        selected.throwIfAborted();
        if (cursors.sessionId !== snapshot.session_id) cursors.session = undefined;
        cursors.sessionId = snapshot.session_id;
        cursors.session ??= snapshot.watermark_seq;
        await publishSnapshot(snapshot, space);
        selected.throwIfAborted();
        await this.#sessionEvents(observer, cursors, selected, ready, space);
      } catch (error) {
        if (signal.aborted) throw error;
        if (switching.signal.aborted) continue;
        if (!space || !(error instanceof DaemonError) ||
          !["E_NOT_FOUND", "E_CAPABILITY_DENIED", "E_FEATURE_DEFERRED", "E_INVALID"].includes(error.code)) throw error;
        this.#sessionSpace = undefined;
        observer.onSessionUnavailable?.(space);
      } finally {
        if (this.#switchSession === switchSession) this.#switchSession = undefined;
      }
    }
  }

  #sequence(observer: DaemonObserver, seq: number): void {
    if (this.#lastSeq === seq) return;
    this.#lastSeq = seq;
    observer.onSequence?.(seq);
  }

  async #recoverIde(observer: DaemonObserver, cursors: Cursors, signal: AbortSignal): Promise<void> {
    // /events/latest is the IDE stream's snapshot reference. The foreground
    // snapshot has an independent WP21 watermark and must not set this cursor.
    const page = await this.#request<EventPage>("GET", "/events/latest", undefined, signal);
    signal.throwIfAborted();
    if (!Array.isArray(page.events) || !Number.isSafeInteger(page.since) || page.since < 0) {
      throw new DaemonError("E_INVALID_DAEMON_EVENT_PAGE", 0);
    }
    for (const frame of page.events) observer.onEvent(readEvent(frame));
    cursors.ide = page.since;
    this.#sequence(observer, page.since);
  }

  async #ideEvents(
    observer: DaemonObserver, cursors: Cursors, signal: AbortSignal, ready: () => void,
  ): Promise<never> {
    const socket = await this.#ticketSocket("/events", { from_seq: cursors.ide }, signal);
    return new Promise((_resolve, reject) => {
      let connected = false;
      let watermark = cursors.ide ?? 0;
      let timer = setTimeout(close, REQUEST_TIMEOUT);
      function close(error: unknown = new DaemonError("E_DAEMON_STREAM_CLOSED", 0)) {
        clearTimeout(timer);
        socket.onclose = socket.onerror = socket.onmessage = null;
        signal.removeEventListener("abort", close);
        socket.close();
        reject(error);
      }
      socket.onclose = () => close();
      socket.onerror = () => close();
      socket.onmessage = (message: MessageEvent<unknown>) => {
        try {
          if (typeof message.data !== "string") return;
          const event = readEvent(JSON.parse(message.data));
          clearTimeout(timer);
          timer = setTimeout(close, STREAM_TIMEOUT);
          if (event.type === "server.connected") {
            if (event.seq < (cursors.ide ?? 0)) {
              close(new DaemonError("E_DAEMON_IDE_RESNAPSHOT", 0));
              return;
            }
            connected = true;
            // This notice arrives before durable replay. Display its watermark
            // while retaining the previous cursor until replay has been read.
            watermark = event.seq;
            this.#sequence(observer, watermark);
            ready();
          } else if (needsSnapshot(event, event.data)) {
            close(new DaemonError("E_DAEMON_IDE_RESNAPSHOT", 0));
          } else if (connected && event.seq > (cursors.ide ?? -1)) {
            observer.onEvent(event);
            if (event.channel !== "volatile") cursors.ide = event.seq;
            watermark = Math.max(watermark, event.seq);
            this.#sequence(observer, watermark);
          }
        } catch (error) {
          close(error);
        }
      };
      signal.addEventListener("abort", close, { once: true });
      if (signal.aborted) close();
    });
  }

  async #sessionEvents(
    observer: DaemonObserver, cursors: Cursors, signal: AbortSignal, ready: () => void, spaceId?: string,
  ): Promise<never> {
    const id = `ui-${++this.#requestId}`;
    const params = { session_id: cursors.sessionId, since: cursors.session, ...(spaceId ? { space_id: spaceId } : {}) };
    const idle = new AbortController();
    const active = AbortSignal.any([signal, idle.signal]);
    let timer = setTimeout(() => idle.abort(), REQUEST_TIMEOUT);
    try {
      const response = await this.#fetch("POST", "/rpc?stream=1", rpcFrame(id, "sessions.subscribe", params), active);
      if (!response.ok || !response.body || !response.headers.get("content-type")?.startsWith("text/event-stream")) {
        readReply(await responseBody(response), id, response.status);
        throw new DaemonError("E_INVALID_DAEMON_STREAM", response.status);
      }
      let accepted = false;
      for await (const frame of sseFrames(response.body)) {
        clearTimeout(timer);
        timer = setTimeout(() => idle.abort(), STREAM_TIMEOUT);
        if (!accepted) {
          const reply = readReply<{ accepted?: boolean }>(frame, id, response.status);
          if (reply?.accepted !== true) throw new DaemonError("E_INVALID_DAEMON_STREAM", response.status);
          accepted = true;
          ready();
          continue;
        }
        const event = readSessionEvent(frame);
        if (needsSnapshot(event, event.payload)) throw new DaemonError("E_DAEMON_SESSION_RESNAPSHOT", 0);
        if (event.type === "server.heartbeat" || event.type === "foreground.snapshot"
          || event.seq <= (cursors.session ?? -1)) continue;
        cursors.session = event.seq;
        observer.onSessionEvent?.(event);
      }
      throw new DaemonError("E_DAEMON_STREAM_CLOSED", 0);
    } finally {
      clearTimeout(timer);
      idle.abort();
    }
  }
}

async function* sseFrames(body: ReadableStream<Uint8Array>): AsyncGenerator<unknown> {
  const reader = body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  try {
    for (;;) {
      const { value, done } = await reader.read();
      if (done) return;
      buffer += decoder.decode(value, { stream: true });
      // The daemon frames each JSON record on one data line with LF separators.
      let newline = buffer.indexOf("\n");
      while (newline !== -1) {
        const line = buffer.slice(0, newline);
        buffer = buffer.slice(newline + 1);
        if (line.startsWith("data: ")) yield JSON.parse(line.slice(6));
        newline = buffer.indexOf("\n");
      }
    }
  } finally {
    reader.releaseLock();
  }
}
