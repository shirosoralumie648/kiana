/** Launches Kiana CLI subprocesses and manages their stream-json sessions and turns. */

import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";

import {
  assertResultOk,
  CiExitCode,
  classifyErrorInfo,
  classifyExitError,
  KianaBinaryNotFoundError,
  KianaCancelledError,
  KianaConfigError,
  KianaProtocolError,
  KianaSdkError,
  KianaTimeoutError,
} from "./errors.js";
import {
  extractBashOutputDelta,
  extractTextDelta,
  extractThinkingDelta,
  type ErrorInfo,
  type InitializeRequest,
  type InitializeResponse,
  type InputBlock,
  type JsonObject,
  type JsonValue,
  type PermissionEventRecord,
  type PermissionPromptOutcome,
  type PermissionPromptRequest,
  type ProtocolEvent,
  type QueryInput,
  type ResultObject,
  type ToolCallOutput,
  type ToolCallRecord,
  type ToolCallRequest,
  type TurnSummary,
} from "./protocol.js";

/** CLI policy for allowing, denying, or prompting for tool calls. */
export type PermissionMode = "read-only" | "workspace" | "default" | "accept-edits" | "bypass";
/** CLI sandbox mode used to constrain filesystem and process access. */
export type SandboxMode = "auto" | "read-only" | "workspace-write" | "danger-full-access";
/** Requested model reasoning effort, subject to the selected model's support. */
export type ThinkingLevel = "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max";

/** Selects session persistence or the existing session to continue, resume, or fork. */
export type SessionMode =
  | { type: "continue" }
  | { type: "resume"; session: string }
  | { type: "fork"; session: string }
  | { type: "no-session" }
  | { type: "ephemeral" };

/** Convenience settings for deriving permission mode, sandbox mode, and web fetch rules. */
export interface CapabilitiesConfig {
  /** Workspace read access is required. Setting false fails configuration validation. */
  readWorkspace?: boolean;
  /** Selects edit permissions and a writable workspace when no explicit modes are provided. */
  writeWorkspace?: boolean;
  /** Requires writeWorkspace. Selects workspace permissions and a writable sandbox by default. */
  execute?: boolean;
  /** Skips default web_fetch and web_search deny rules. Does not isolate subprocess networking. */
  network?: boolean;
}

/**
 * Decides a tool permission prompt. Return an outcome directly or resolve it asynchronously.
 * @param request - The tool and input that require a decision.
 * @param signal - Signals that Kiana has cancelled the pending request.
 */
export type PermissionHandler = (
  request: PermissionPromptRequest,
  signal: AbortSignal,
) => PermissionPromptOutcome | Promise<PermissionPromptOutcome>;

/**
 * Runs a host-provided tool. Return its output directly or resolve it asynchronously.
 * @param request - The tool name and input sent by Kiana.
 * @param signal - Signals that Kiana has cancelled the pending request.
 */
export type ToolHandler = (
  request: ToolCallRequest,
  signal: AbortSignal,
) => ToolCallOutput | Promise<ToolCallOutput>;

/** Configures the subprocess, CLI flags, callbacks, and optional protocol handshake. */
export interface KianaOptions {
  /** Executable path or name. Defaults to `KIANA_BIN` when set, then to `kiana` on PATH. */
  executable?: string;
  /** Working directory of the child process. */
  cwd?: string;
  /** Environment overrides merged into the parent process environment. */
  env?: Record<string, string>;
  /** Provider selected by the CLI. */
  provider?: string;
  /** Model selected by the CLI. */
  model?: string;
  /** Default JSON Schema for structured turn output. */
  jsonSchema?: JsonObject;
  /** Additional CLI arguments appended after SDK-generated flags. */
  extraArgs?: string[];
  /** Derives permission and sandbox settings when their explicit options are omitted. */
  capabilities?: CapabilitiesConfig;
  /** Defaults to `read-only` unless derived from capabilities. Pass `null` to inherit CLI config. */
  permissionMode?: PermissionMode | null;
  /** Explicit sandbox mode, overriding the capability-derived mode. */
  sandbox?: SandboxMode;
  /** CLI permission rules that allow matching tool calls. */
  permissionAllow?: string[];
  /** CLI permission rules that deny matching tool calls. */
  permissionDeny?: string[];
  /** CLI permission rules that prompt for matching tool calls. */
  permissionAsk?: string[];
  /** Automatically approves CLI requests that would otherwise prompt. */
  autoApproveAsk?: boolean;
  /** Grants or denies project trust explicitly. Omit to use the CLI setting. */
  trustProject?: boolean;
  /** Additional directories granted to the CLI workspace. */
  addDirs?: string[];
  /** Tool names to expose to the session. */
  tools?: string[];
  /** Tool names to remove from the session. */
  excludeTools?: string[];
  /** Disables tool use and cannot be combined with either tool-name list. */
  noTools?: boolean;
  /** Disables MCP servers for the session. */
  noMcp?: boolean;
  /** Disables CLI extensions for the session. */
  noExtensions?: boolean;
  /** Replaces the default system prompt. */
  systemPrompt?: string;
  /** Text segments appended to the system prompt. */
  appendSystemPrompt?: string[];
  /** Requested model reasoning effort. */
  thinking?: ThinkingLevel;
  /** Passes the CLI's offline flag. */
  offline?: boolean;
  /** Selects how the CLI opens or persists the session. */
  session?: SessionMode;
  /** Explicit ID for a new, forked, or ephemeral session. */
  sessionId?: string;
  /** Directory used by the CLI to store session data. */
  sessionDir?: string;
  /** Positive integer cap on turns. */
  maxTurns?: number;
  /** Positive integer cap on token use. */
  maxTokens?: number;
  /** Finite positive cost cap in US dollars. */
  maxCostUsd?: number;
  /** Positive integer wall-clock budget in milliseconds. */
  maxWallClockMs?: number;
  /** Handles CLI permission prompts forwarded over stdio. */
  onPermission?: PermissionHandler;
  /** Host tool implementations keyed by the names registered in the handshake. */
  toolHandlers?: Record<string, ToolHandler>;
  /** Receives each line of subprocess stderr as it arrives. */
  onStderrLine?: (line: string) => void;
  /** Enables explicit protocol negotiation and optional host-tool registration. */
  initialize?: InitializeRequest;
  /** Startup deadline in milliseconds. Defaults to 5,000. */
  startupTimeoutMs?: number;
  /** Grace period in milliseconds before terminating an unresponsive child. Defaults to 5,000. */
  gracefulShutdownTimeoutMs?: number;
  /** Wait in milliseconds after termination before force-killing the child. Defaults to 2,000. */
  terminationTimeoutMs?: number;
}

/** Overrides and cancellation settings for a single turn. */
export interface QueryOptions {
  /** Caller-supplied correlation ID forwarded with the turn. */
  queryId?: string;
  /** JSON Schema for this turn's structured output. */
  jsonSchema?: JsonObject;
  /** Aborting the signal interrupts the turn and fails its event stream. */
  signal?: AbortSignal;
}

/** Diagnostics collected from a Kiana subprocess. */
export interface SessionDiagnostics {
  /** Bounded tail of subprocess stderr, with a marker if earlier output was discarded. */
  stderr: string;
}

/** Text, protocol result, and diagnostic snapshot from a completed prompt. */
export interface PromptResult {
  /** Final result text, falling back to accumulated text deltas when empty. */
  text: string;
  /** Terminal protocol result, which can report a failed turn. */
  result: ResultObject;
  /** Subprocess diagnostics at the time the prompt returns. */
  diagnostics: SessionDiagnostics;
}

/**
 * Structured data and accompanying text from a successful prompt.
 * @typeParam T - Expected shape of the returned JSON data.
 */
export interface StructuredPromptResult<T> {
  /** Structured output from Kiana, exposed with the caller-supplied type. */
  data: T;
  /** Final result text, falling back to accumulated text deltas when empty. */
  text: string;
  /** Successful terminal protocol result. */
  result: ResultObject;
  /** Subprocess diagnostics at the time the prompt returns. */
  diagnostics: SessionDiagnostics;
}

const STDERR_LIMIT_BYTES = 64 * 1024;
const DEFAULT_STARTUP_TIMEOUT_MS = 5_000;
const DEFAULT_GRACEFUL_SHUTDOWN_MS = 5_000;
const DEFAULT_TERMINATION_MS = 2_000;
const DEFAULT_MAX_LINE_BYTES = 8 * 1024 * 1024;
const EXIT_STDIO_DRAIN_MS = 50;
const KILL_TIMEOUT_MS = 1_000;
const NO_HEADER_PROBE_MS = 50;

interface ResolvedConfig {
  executable: string;
  permissionMode: PermissionMode | null;
  sandbox: SandboxMode | undefined;
  permissionDeny: string[];
}

function resolveCapabilities(options: KianaOptions): ResolvedConfig {
  const executable =
    options.executable ??
    (process.env.KIANA_BIN && process.env.KIANA_BIN.length > 0 ? process.env.KIANA_BIN : "kiana");
  let permissionMode: PermissionMode | null =
    options.permissionMode === undefined ? "read-only" : options.permissionMode;
  let sandbox = options.sandbox;
  const permissionDeny = [...(options.permissionDeny ?? [])];
  const mode = options.session;
  if (mode !== undefined) {
    if (!mode || !["continue", "resume", "fork", "no-session", "ephemeral"].includes(mode.type)) {
      throw new KianaConfigError("session", "unsupported session mode");
    }
    if (mode.type === "resume" || mode.type === "fork") {
      if (typeof mode.session !== "string" || !mode.session.trim()) {
        throw new KianaConfigError("session", "resume and fork require a non-empty session target");
      }
    } else if ("session" in mode) {
      throw new KianaConfigError("session", "a target is only valid for resume or fork");
    }
  }

  if (options.capabilities) {
    const caps = options.capabilities;
    if (caps.readWorkspace === false || (caps.execute && !caps.writeWorkspace)) {
      throw new KianaConfigError(
        "capabilities", "workspace read access is required and execution requires workspace write access",
      );
    }
    if (options.permissionMode === undefined) {
      if (caps.execute) {
        permissionMode = "workspace";
      } else if (caps.writeWorkspace) {
        permissionMode = "accept-edits";
      } else {
        permissionMode = "read-only";
      }
    }
    if (sandbox === undefined) {
      sandbox = caps.writeWorkspace || caps.execute ? "workspace-write" : "read-only";
    }
    if (!caps.network) {
      for (const rule of ["tool:web_fetch", "tool:web_search"]) {
        if (!permissionDeny.includes(rule)) permissionDeny.push(rule);
      }
    }
  }
  return { executable, permissionMode, sandbox, permissionDeny };
}

/**
 * Checks launch settings for invalid values or conflicting combinations.
 * @param options - Candidate subprocess and session settings.
 * @throws {KianaConfigError} A setting is invalid or conflicts with another setting.
 */
export function validateOptions(options: KianaOptions): void {
  const resolved = resolveCapabilities(options);
  if (!resolved.executable.trim()) {
    throw new KianaConfigError("executable", "executable path cannot be empty");
  }
  if (options.maxTurns !== undefined && (!Number.isInteger(options.maxTurns) || options.maxTurns <= 0)) {
    throw new KianaConfigError("maxTurns", "maxTurns must be a positive integer");
  }
  if (options.maxTokens !== undefined && (!Number.isInteger(options.maxTokens) || options.maxTokens <= 0)) {
    throw new KianaConfigError("maxTokens", "maxTokens must be a positive integer");
  }
  if (
    options.maxWallClockMs !== undefined &&
    (!Number.isInteger(options.maxWallClockMs) || options.maxWallClockMs <= 0)
  ) {
    throw new KianaConfigError("maxWallClockMs", "maxWallClockMs must be a positive integer");
  }
  if (
    options.maxCostUsd !== undefined &&
    (!Number.isFinite(options.maxCostUsd) || options.maxCostUsd <= 0)
  ) {
    throw new KianaConfigError("maxCostUsd", "maxCostUsd must be a finite positive number");
  }
  if (options.noTools && (options.tools !== undefined || options.excludeTools !== undefined)) {
    throw new KianaConfigError(
      "noTools",
      "cannot combine `noTools: true` with `tools` or `excludeTools`",
      "Remove `tools`/`excludeTools` or set `noTools: false`.",
    );
  }
  if (options.tools && options.excludeTools) {
    const excluded = new Set(options.excludeTools);
    const overlap = options.tools.find((tool) => excluded.has(tool));
    if (overlap) {
      throw new KianaConfigError(
        "tools",
        `tool '${overlap}' appears in both \`tools\` and \`excludeTools\``,
      );
    }
  }
  if (options.sessionId !== undefined) {
    if (!options.sessionId.trim()) {
      throw new KianaConfigError("sessionId", "sessionId cannot be empty or whitespace");
    }
    const mode = options.session?.type;
    if (mode === "continue" || mode === "resume" || mode === "no-session") {
      throw new KianaConfigError(
        "sessionId",
        `sessionId conflicts with session mode '${mode}'`,
        "Use sessionId only for new, fork, or ephemeral sessions.",
      );
    }
  }
  if (resolved.permissionMode === "read-only" && resolved.sandbox === "danger-full-access") {
    throw new KianaConfigError(
      "sandbox",
      "`permissionMode: 'read-only'` conflicts with `sandbox: 'danger-full-access'`",
      "Explicitly grant write/execute permissions via `capabilities` or `permissionMode`.",
    );
  }
  if (resolved.permissionMode === "read-only" && options.autoApproveAsk) {
    throw new KianaConfigError(
      "autoApproveAsk",
      "`autoApproveAsk: true` (`--yes`) conflicts with the default `read-only` mode",
      "Pass `permissionMode: 'workspace'` or `capabilities: { writeWorkspace: true, execute: true }`.",
    );
  }
  if (resolved.permissionMode === "bypass" && options.onPermission) {
    throw new KianaConfigError(
      "permissionMode",
      "`permissionMode: 'bypass'` conflicts with `onPermission` callback",
      "Use `permissionMode: 'default'` or `'workspace'` so `onPermission` is consulted.",
    );
  }
  const declaredTools = new Set(options.initialize?.host_tools?.map((tool) => tool.name));
  for (const name of Object.keys(options.toolHandlers ?? {})) {
    if (!declaredTools.has(name)) {
      throw new KianaConfigError("toolHandlers", `Host tool '${name}' must be declared in initialize.host_tools`);
    }
  }
}

/**
 * Builds the executable and ordered argument list for the stream-json CLI.
 * @param options - Launch settings to translate into CLI flags.
 * @returns The executable resolved from settings or environment and the CLI argument array.
 */
export function buildCliArgs(options: KianaOptions): { executable: string; args: string[] } {
  const resolved = resolveCapabilities(options);
  const args = [
    "--print",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
  ];
  if (options.provider) {
    args.push("--provider", options.provider);
  }
  if (options.model) {
    args.push("--model", options.model);
  }
  if (options.jsonSchema) {
    args.push("--json-schema", JSON.stringify(options.jsonSchema));
  }
  if (options.onPermission) {
    args.push("--permission-prompt-tool", "stdio");
  }
  if (options.session) {
    switch (options.session.type) {
      case "continue":
        args.push("--continue");
        break;
      case "resume":
        args.push("--session", options.session.session);
        break;
      case "fork":
        args.push("--fork", options.session.session);
        break;
      case "no-session":
        args.push("--no-session");
        break;
      case "ephemeral":
        args.push("--ephemeral");
        break;
    }
  }
  if (options.sessionId) {
    args.push("--session-id", options.sessionId);
  }
  if (options.sessionDir) {
    args.push("--session-dir", options.sessionDir);
  }
  if (options.maxTurns !== undefined) {
    args.push("--max-turns", String(options.maxTurns));
  }
  if (options.maxTokens !== undefined) {
    args.push("--max-tokens", String(options.maxTokens));
  }
  if (options.maxCostUsd !== undefined) {
    args.push("--max-cost-usd", String(options.maxCostUsd));
  }
  if (options.maxWallClockMs !== undefined) {
    args.push("--max-wall-clock-ms", String(options.maxWallClockMs));
  }
  if (options.tools) {
    args.push("--tools", options.tools.join(","));
  }
  if (options.excludeTools) {
    args.push("--exclude-tools", options.excludeTools.join(","));
  }
  if (resolved.sandbox) {
    args.push("--sandbox", resolved.sandbox);
  }
  if (resolved.permissionMode) {
    args.push("--permission-mode", resolved.permissionMode);
  }
  if (options.systemPrompt) {
    args.push("--system-prompt", options.systemPrompt);
  }
  if (options.thinking) {
    args.push("--thinking", options.thinking);
  }
  for (const rule of options.permissionAllow ?? []) {
    args.push(`--allow=${rule}`);
  }
  for (const rule of resolved.permissionDeny) {
    args.push(`--deny=${rule}`);
  }
  for (const rule of options.permissionAsk ?? []) {
    args.push(`--ask=${rule}`);
  }
  for (const dir of options.addDirs ?? []) {
    args.push("--add-dir", dir);
  }
  for (const prompt of options.appendSystemPrompt ?? []) {
    args.push("--append-system-prompt", prompt);
  }
  if (options.noTools) {
    args.push("--no-tools");
  }
  if (options.noMcp) {
    args.push("--no-mcp");
  }
  if (options.noExtensions) {
    args.push("--no-extensions");
  }
  if (options.autoApproveAsk) {
    args.push("--yes");
  }
  if (options.trustProject === true) {
    args.push("--approve");
  } else if (options.trustProject === false) {
    args.push("--no-approve");
  }
  if (options.offline) {
    args.push("--offline");
  }
  if (options.extraArgs) {
    args.push(...options.extraArgs);
  }
  return { executable: resolved.executable, args };
}

class StderrTailBuffer {
  private chunks: Buffer[] = [];
  private totalBytes = 0;
  private truncated = false;

  append(chunk: Buffer): void {
    this.chunks.push(chunk);
    this.totalBytes += chunk.length;
    if (this.totalBytes > STDERR_LIMIT_BYTES) {
      this.truncated = true;
      const merged = Buffer.concat(this.chunks);
      this.chunks = [merged.subarray(merged.length - STDERR_LIMIT_BYTES)];
      this.totalBytes = this.chunks[0].length;
    }
  }

  snapshot(): string {
    const text = Buffer.concat(this.chunks).toString("utf8");
    return this.truncated ? `[stderr truncated]\n${text}` : text;
  }
}

interface Deferred<T> {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (reason?: unknown) => void;
}

function createDeferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

class EventQueue {
  private readonly buffered: Array<{ ok: true; event: ProtocolEvent } | { ok: false; error: KianaSdkError }> = [];
  private readonly waiters: Array<
    Deferred<{ done: true; value: undefined } | { done: false; value: ProtocolEvent }>
  > = [];
  private closed = false;

  push(event: ProtocolEvent): void {
    if (this.closed) {
      return;
    }
    const waiter = this.waiters.shift();
    if (waiter) {
      waiter.resolve({ done: false, value: event });
    } else {
      this.buffered.push({ ok: true, event });
    }
  }

  fail(error: KianaSdkError, discardBuffered = false): void {
    if (this.closed) {
      return;
    }
    this.closed = true;
    if (discardBuffered) {
      this.buffered.length = 0;
    }
    const waiter = this.waiters.shift();
    if (waiter) {
      waiter.reject(error);
      for (const rest of this.waiters.splice(0)) {
        rest.resolve({ done: true, value: undefined });
      }
    } else {
      this.buffered.push({ ok: false, error });
    }
  }

  close(): void {
    if (this.closed) {
      return;
    }
    this.closed = true;
    for (const waiter of this.waiters.splice(0)) {
      waiter.resolve({ done: true, value: undefined });
    }
  }

  async next(): Promise<{ done: true; value: undefined } | { done: false; value: ProtocolEvent }> {
    const item = this.buffered.shift();
    if (item) {
      if (!item.ok) {
        throw item.error;
      }
      return { done: false, value: item.event };
    }
    if (this.closed) {
      return { done: true, value: undefined };
    }
    const waiter = createDeferred<{ done: true; value: undefined } | { done: false; value: ProtocolEvent }>();
    this.waiters.push(waiter);
    return waiter.promise;
  }
}

/**
 * A single turn's event stream, obtained from {@link KianaSession.query}.
 * Iteration and the collection helpers consume the same events and share the cached result.
 * Concurrent readers reject with KianaSdkError before consuming an event. Close a
 * retained iterator when stopping early to release its reader.
 */
export class KianaQuery implements AsyncIterable<ProtocolEvent> {
  private readonly queue: EventQueue;
  private readonly onCancel: () => void;
  private readonly signal: AbortSignal | undefined;
  private finalResult: ResultObject | undefined;
  private finished = false;
  private reading = false;
  private readonly abortListener: (() => void) | undefined;

  /**
   * Wraps the session's internal event queue and cancellation hook.
   * @param queue - Queue receiving protocol events for the active turn.
   * @param onCancel - Requests interruption when the query is aborted or times out.
   * @param signal - Optional signal for external cancellation.
   */
  constructor(queue: EventQueue, onCancel: () => void, signal?: AbortSignal) {
    this.queue = queue;
    this.onCancel = onCancel;
    this.signal = signal;
    if (signal) {
      this.abortListener = () => this.abandon(new KianaCancelledError());
      if (signal.aborted) {
        this.abortListener();
      } else {
        signal.addEventListener("abort", this.abortListener, { once: true });
      }
    }
  }

  /** Reads the next event, or returns `undefined` when the stream closes. */
  async nextEvent(): Promise<ProtocolEvent | undefined> {
    this.acquireReader();
    try {
      return await this.readEvent();
    } finally {
      this.reading = false;
    }
  }

  private acquireReader(): void {
    if (this.reading) {
      throw new KianaSdkError("This query already has an active event reader");
    }
    this.reading = true;
  }

  private async readEvent(): Promise<ProtocolEvent | undefined> {
    let step;
    try {
      step = await this.queue.next();
    } catch (error) {
      this.cleanup();
      throw error;
    }
    if (step.done) {
      this.cleanup();
      return undefined;
    }
    if (step.value.type === "result") {
      this.finalResult = step.value as unknown as ResultObject;
      this.cleanup();
    }
    return step.value;
  }

  /** Yields remaining protocol events in delivery order. */
  async *[Symbol.asyncIterator](): AsyncIterator<ProtocolEvent> {
    this.acquireReader();
    try {
      while (true) {
        const event = await this.readEvent();
        if (!event) {
          return;
        }
        yield event;
      }
    } finally {
      this.reading = false;
    }
  }

  /** Yields assistant text fragments from the remaining events. */
  async *textDeltas(): AsyncIterable<string> {
    for await (const event of this) {
      const delta = extractTextDelta(event);
      if (delta !== undefined) {
        yield delta;
      }
    }
  }

  /**
   * Consumes events through the terminal result and optionally forwards text fragments.
   * @param onDelta - Called with each assistant text fragment as it arrives.
   * @returns The terminal result, which can report a failed turn.
   */
  async collectText(onDelta?: (delta: string) => void): Promise<ResultObject> {
    for await (const event of this) {
      if (event.type === "result") {
        return event as unknown as ResultObject;
      }
      const delta = extractTextDelta(event);
      if (delta !== undefined && onDelta) {
        onDelta(delta);
      }
    }
    return this.result();
  }

  /**
   * Aggregates text, thinking, shell output, tool calls, and permission events.
   * @param onEvent - Optional callback for each event consumed, including the result event.
   * @returns The collected events and terminal result.
   */
  async collectTurn(onEvent?: (event: ProtocolEvent) => void): Promise<TurnSummary> {
    let streamedText = "";
    let thinking = "";
    let bashOutput = "";
    const toolCalls: ToolCallRecord[] = [];
    const toolIndices = new Map<string, number>();
    const permissionEvents: PermissionEventRecord[] = [];

    const ensureTool = (id: string, name: string, args: JsonValue, parentId?: string): ToolCallRecord => {
      const existing = toolIndices.get(id);
      if (existing !== undefined) {
        return toolCalls[existing];
      }
      const record: ToolCallRecord = {
        toolCallId: id,
        toolName: name,
        args,
        parentToolCallId: parentId,
        partialResults: [],
        isError: false,
        completed: false,
      };
      toolIndices.set(id, toolCalls.length);
      toolCalls.push(record);
      return record;
    };

    for await (const event of this) {
      if (onEvent) {
        onEvent(event);
      }
      if (event.type === "result") {
        break;
      }
      const text = extractTextDelta(event);
      if (text !== undefined) {
        streamedText += text;
      }
      const think = extractThinkingDelta(event);
      if (think !== undefined) {
        thinking += think;
      }
      const bash = extractBashOutputDelta(event);
      if (bash !== undefined) {
        bashOutput += bash;
      }
      if (event.type === "tool_execution_start" && typeof event.toolCallId === "string" && typeof event.toolName === "string") {
        const rec = ensureTool(
          event.toolCallId,
          event.toolName,
          (event.args as JsonValue) ?? null,
          typeof event.parentToolCallId === "string" ? event.parentToolCallId : undefined,
        );
        rec.args = (event.args as JsonValue) ?? rec.args;
      } else if (event.type === "tool_execution_update" && typeof event.toolCallId === "string" && typeof event.toolName === "string") {
        const rec = ensureTool(
          event.toolCallId,
          event.toolName,
          (event.args as JsonValue) ?? null,
          typeof event.parentToolCallId === "string" ? event.parentToolCallId : undefined,
        );
        rec.partialResults.push((event.partialResult as JsonValue) ?? null);
      } else if (event.type === "tool_execution_end" && typeof event.toolCallId === "string" && typeof event.toolName === "string") {
        const rec = ensureTool(
          event.toolCallId,
          event.toolName,
          null,
          typeof event.parentToolCallId === "string" ? event.parentToolCallId : undefined,
        );
        rec.result = (event.result as JsonValue) ?? null;
        rec.isError = Boolean(event.isError);
        rec.durationMs = typeof event.durationMs === "number" ? event.durationMs : undefined;
        rec.completed = true;
      } else if (event.type === "permission_requested" && typeof event.toolName === "string") {
        permissionEvents.push({
          kind: "requested",
          toolName: event.toolName,
          target: String(event.target ?? ""),
          action: typeof event.action === "string" ? event.action : undefined,
          summary: typeof event.summary === "string" ? event.summary : undefined,
          reason: typeof event.reason === "string" ? event.reason : undefined,
          approvalId: typeof event.approvalId === "string" ? event.approvalId : undefined,
        });
      } else if (event.type === "permission_decided" && typeof event.toolName === "string") {
        permissionEvents.push({
          kind: "decided",
          toolName: event.toolName,
          target: String(event.target ?? ""),
          decision: typeof event.decision === "string" ? event.decision : undefined,
          scope: typeof event.scope === "string" ? event.scope : undefined,
          reason: typeof event.reason === "string" ? event.reason : undefined,
          approvalId: typeof event.approvalId === "string" ? event.approvalId : undefined,
        });
      } else if (event.type === "permission_denied" && typeof event.toolName === "string") {
        permissionEvents.push({
          kind: "denied",
          toolName: event.toolName,
          target: String(event.target ?? ""),
          reason: typeof event.reason === "string" ? event.reason : undefined,
        });
      }
    }
    const result = await this.result();
    return {
      text: result.result.length > 0 ? result.result : streamedText,
      thinking,
      bashOutput,
      result,
      toolCalls,
      permissionEvents,
    };
  }

  /**
   * Returns the cached terminal result or consumes events until it arrives.
   * @param timeoutMs - Optional deadline in milliseconds. Expiry interrupts the active turn.
   * @throws {KianaTimeoutError} The deadline elapsed.
   * @throws {KianaProtocolError} The stream closed without a terminal result.
   */
  async result(timeoutMs?: number): Promise<ResultObject> {
    if (this.finalResult) {
      return this.finalResult;
    }
    const waitResult = async (): Promise<ResultObject> => {
      for await (const event of this) {
        if (event.type === "result") {
          return event as unknown as ResultObject;
        }
      }
      if (this.finalResult) {
        return this.finalResult;
      }
      throw new KianaProtocolError("Kiana session closed before delivering a result");
    };
    if (timeoutMs === undefined) {
      return waitResult();
    }
    return withTimeout(waitResult(), timeoutMs, () => this.abandon(new KianaTimeoutError()));
  }

  private abandon(error: KianaSdkError): void {
    if (!this.finished) {
      this.cleanup();
      this.onCancel();
      this.queue.fail(error, true);
    }
  }

  private cleanup(): void {
    this.finished = true;
    if (this.signal && this.abortListener) {
      this.signal.removeEventListener("abort", this.abortListener);
    }
  }
}

interface PendingControlEntry {
  deferred: Deferred<JsonValue | undefined>;
  isEndSession: boolean;
  isInitialize: boolean;
}

interface AbandonedQuery {
  completed: Deferred<void>;
  timer: ReturnType<typeof setTimeout>;
}

/**
 * A running Kiana subprocess that accepts sequential turns and retains conversation state.
 * Open a session with {@link KianaClient.connect} and close it when finished.
 */
export class KianaSession {
  private readonly child: ChildProcessWithoutNullStreams;
  private readonly options: KianaOptions;
  private readonly stderrTail = new StderrTailBuffer();
  private readonly startupEvents: ProtocolEvent[] = [];
  private startupDelivered = false;
  private activeQueue: EventQueue | undefined;
  private abandonedQuery: AbandonedQuery | undefined;
  private readonly pendingControls = new Map<string, PendingControlEntry>();
  private readonly pendingInboundAbort = new Map<string, AbortController>();
  private nextControlId = 0;
  private terminalError: KianaSdkError | undefined;
  private closing = false;
  private endSessionAcked = false;
  private lastResultFailed = false;
  private _sessionId: string | undefined;
  private _initializeResponse: InitializeResponse | undefined;
  private readonly startupReady = createDeferred<void>();
  private startupSettled = false;
  private readonly exited = createDeferred<{ code: number | null; signal: NodeJS.Signals | null }>();
  private childExited = false;
  private maxLineBytes = DEFAULT_MAX_LINE_BYTES;
  private stdoutLine = Buffer.alloc(0);
  private stdoutLineBytes = 0;
  private stderrLineRemainder = Buffer.alloc(0);

  private constructor(child: ChildProcessWithoutNullStreams, options: KianaOptions) {
    this.child = child;
    this.options = options;
    this.attachListeners();
  }

  /**
   * Launches the subprocess and checks startup or negotiates the configured handshake.
   * @param options - Launch and protocol settings.
   * @returns A session ready to send a turn.
   * @internal
   */
  static async spawn(options: KianaOptions): Promise<KianaSession> {
    validateOptions(options);
    const { executable, args } = buildCliArgs(options);
    const child = spawn(executable, args, {
      cwd: options.cwd,
      env: options.env ? { ...process.env, ...options.env } : process.env,
      stdio: ["pipe", "pipe", "pipe"],
    });

    await new Promise<void>((resolve, reject) => {
      const onSpawn = () => {
        child.off("error", onError);
        resolve();
      };
      const onError = (err: NodeJS.ErrnoException) => {
        child.off("spawn", onSpawn);
        if (err.code === "ENOENT") {
          reject(new KianaBinaryNotFoundError(executable, err));
        } else {
          reject(
            new KianaSdkError(`Failed to spawn Kiana binary at '${executable}': ${err.message}`, {
              ciExitCode: CiExitCode.UsageOrConfigError,
              cause: err,
            }),
          );
        }
      };
      child.once("spawn", onSpawn);
      child.once("error", onError);
    });

    const session = new KianaSession(child, options);
    try {
      await session.verifyStartup();
    } catch (err) {
      session.forceKill();
      await raceExit(session.exited.promise, KILL_TIMEOUT_MS);
      throw err;
    }
    return session;
  }

  /** Session ID reported by Kiana, once available. */
  get sessionId(): string | undefined {
    return this._sessionId;
  }

  /** Negotiated protocol settings when an explicit initialization response was received. */
  get initializeResponse(): InitializeResponse | undefined {
    return this._initializeResponse;
  }

  /** Takes a snapshot of the current subprocess diagnostics. */
  diagnostics(): SessionDiagnostics {
    return { stderr: this.stderrTail.snapshot() };
  }

  /**
   * Sends a turn and returns its streaming handle. A session allows one active query at a time.
   * @param input - Plain text or a non-empty array of input blocks.
   * @param queryOptions - Per-turn correlation, schema, and cancellation settings.
   * @throws {KianaConfigError} The input array is empty.
   * @throws {KianaProtocolError} A query is already active.
   */
  async query(input: QueryInput, queryOptions: QueryOptions = {}): Promise<KianaQuery> {
    const signal = queryOptions.signal;
    if (signal?.aborted) {
      throw new KianaCancelledError();
    }

    const blocks: InputBlock[] =
      typeof input === "string" ? [{ type: "text", text: input }] : input;
    if (blocks.length === 0) {
      throw new KianaConfigError("input", "query input must contain at least one content block");
    }
    const envelope: Record<string, unknown> = {
      type: "user",
      message: { role: "user", content: blocks },
    };
    if (queryOptions.queryId) {
      envelope.query_id = queryOptions.queryId;
    }
    if (queryOptions.jsonSchema) {
      envelope.json_schema = queryOptions.jsonSchema;
    }
    const line = JSON.stringify(envelope);
    while (this.abandonedQuery && !this.closing && !signal?.aborted) {
      await waitForDrain(this.abandonedQuery.completed.promise, signal);
    }
    if (signal?.aborted) {
      throw new KianaCancelledError();
    }
    if (this.terminalError) {
      throw this.terminalError;
    }
    if (this.closing) {
      throw new KianaSdkError("Kiana session is closed");
    }
    if (this.activeQueue) {
      throw new KianaProtocolError("A query is already in progress");
    }

    const queue = new EventQueue();
    if (!this.startupDelivered) {
      this.startupDelivered = true;
      for (const evt of this.startupEvents.splice(0)) {
        queue.push(evt);
      }
    }
    this.activeQueue = queue;
    this.writeLine(line);

    return new KianaQuery(
      queue,
      () => this.abandonQuery(queue),
      signal,
    );
  }

  private abandonQuery(queue: EventQueue): void {
    if (this.activeQueue !== queue || this.closing || this.terminalError) {
      return;
    }
    this.activeQueue = undefined;
    const completed = createDeferred<void>();
    const graceMs = this.options.gracefulShutdownTimeoutMs ?? DEFAULT_GRACEFUL_SHUTDOWN_MS;
    const timer = setTimeout(() => {
      this.forceKill();
      this.failSession(new KianaTimeoutError("Kiana did not finish the interrupted query"));
    }, graceMs);
    this.abandonedQuery = { completed, timer };
    void this.sendControl("interrupt", undefined, false);
  }

  private releaseAbandonedQuery(): void {
    if (this.abandonedQuery) {
      clearTimeout(this.abandonedQuery.timer);
      this.abandonedQuery.completed.resolve();
      this.abandonedQuery = undefined;
    }
  }

  /**
   * Runs a turn and collects its text and terminal result.
   * @param input - Plain text or input blocks for the turn.
   * @param queryOptions - Per-turn correlation, schema, and cancellation settings.
   * @returns Text, diagnostics, and the terminal result, which can report a failed turn.
   */
  async prompt(input: QueryInput, queryOptions?: QueryOptions): Promise<PromptResult> {
    let streamed = "";
    const q = await this.query(input, queryOptions);
    const result = await q.collectText((delta) => {
      streamed += delta;
    });
    return {
      text: result.result.length > 0 ? result.result : streamed,
      result,
      diagnostics: this.diagnostics(),
    };
  }

  /**
   * Runs a turn and returns the non-null structured output from a successful result.
   * @typeParam T - Expected shape of the output.
   * @param input - Plain text or input blocks for the turn.
   * @param schema - JSON Schema for the turn's structured output.
   * @param queryOptions - Per-turn correlation and cancellation settings.
   * @throws {KianaSdkError} The turn failed or the result lacked structured output.
   */
  async promptStructured<T>(
    input: QueryInput,
    schema?: JsonObject,
    queryOptions: Omit<QueryOptions, "jsonSchema"> = {},
  ): Promise<StructuredPromptResult<T>> {
    const answer = await this.prompt(input, { ...queryOptions, jsonSchema: schema });
    const ok = assertResultOk(answer.result);
    if (ok.structured_output === null || ok.structured_output === undefined) {
      throw new KianaProtocolError("Result does not contain structured_output");
    }
    return {
      data: ok.structured_output as T,
      text: answer.text,
      result: ok,
      diagnostics: answer.diagnostics,
    };
  }

  /**
   * Runs a turn and collects its streamed activity and terminal result.
   * @param input - Plain text or input blocks for the turn.
   * @param queryOptions - Per-turn correlation, schema, and cancellation settings.
   */
  async runTurn(input: QueryInput, queryOptions?: QueryOptions): Promise<TurnSummary> {
    const q = await this.query(input, queryOptions);
    return q.collectTurn();
  }

  /** Requests an interruption and waits for the CLI to acknowledge it. */
  async interrupt(): Promise<void> {
    await this.sendControl("interrupt", undefined, true);
  }

  /**
   * Ends the session, escalates if the subprocess stalls, and returns final diagnostics.
   * @throws {KianaSdkError} Shutdown required escalation or Kiana exited unexpectedly.
   */
  async close(): Promise<SessionDiagnostics> {
    if (this.closing && this.terminalError) {
      throw this.terminalError;
    }
    const gracefulMs = this.options.gracefulShutdownTimeoutMs ?? DEFAULT_GRACEFUL_SHUTDOWN_MS;
    const termMs = this.options.terminationTimeoutMs ?? DEFAULT_TERMINATION_MS;

    let ackPromise: Promise<JsonValue | undefined> | undefined;
    if (!this.closing && !this.terminalError) {
      this.closing = true;
      ackPromise = this.sendControl("end_session", undefined, true);
      // Avoid unhandled rejection if the process exits abnormally before ack.
      ackPromise.catch(() => {});
    }

    const exitOutcome = await this.waitForExitWithEscalation(gracefulMs, termMs);

    if (this.terminalError) {
      throw this.terminalError;
    }
    if (exitOutcome.escalated) {
      throw classifyExitError(exitOutcome.code, exitOutcome.signal, this.stderrTail.snapshot());
    }
    const expectedFailedTurn =
      exitOutcome.code === 1 && this.endSessionAcked && this.lastResultFailed;
    if (exitOutcome.code !== 0 && !expectedFailedTurn) {
      throw classifyExitError(exitOutcome.code, exitOutcome.signal, this.stderrTail.snapshot());
    }
    if (ackPromise) {
      await ackPromise;
    }
    return this.diagnostics();
  }

  /** Closes the session on disposal and force-kills the child if closing throws. */
  async [Symbol.asyncDispose](): Promise<void> {
    try {
      await this.close();
    } catch {
      this.forceKill();
    }
  }

  private async verifyStartup(): Promise<void> {
    const startupTimeoutMs = this.options.startupTimeoutMs ?? DEFAULT_STARTUP_TIMEOUT_MS;
    if (this.options.initialize) {
      // The handshake waits for a control response. Handle startup failure even without a header.
      void this.startupReady.promise.catch(() => {});
      const payload: Record<string, unknown> = {
        protocol_version: this.options.initialize.protocol_version ?? { min: "1.0", max: "1.0" },
      };
      if (this.options.initialize.client_info) {
        payload.client_info = this.options.initialize.client_info;
      }
      if (this.options.initialize.opt_out_events?.length) {
        payload.opt_out_events = this.options.initialize.opt_out_events;
      }
      if (this.options.initialize.max_line_bytes !== undefined) {
        payload.max_line_bytes = this.options.initialize.max_line_bytes;
      }
      if (this.options.initialize.event_profile) {
        payload.event_profile = this.options.initialize.event_profile;
      }
      if (this.options.initialize.host_tools?.length) {
        payload.host_tools = this.options.initialize.host_tools.map((tool) => ({
          name: tool.name,
          description: tool.description,
          input_schema: tool.inputSchema,
        }));
      }
      await withTimeout(
        this.sendControl("initialize", payload, true),
        startupTimeoutMs,
        () => this.forceKill(),
      );
      if (this.terminalError) {
        throw this.terminalError;
      }
      return;
    }

    const expectHeader = this.options.session?.type !== "no-session";
    if (expectHeader) {
      await withTimeout(this.startupReady.promise, startupTimeoutMs, () => this.forceKill());
    } else {
      const probeMs = Math.min(startupTimeoutMs, NO_HEADER_PROBE_MS);
      await Promise.race([
        this.startupReady.promise,
        new Promise<void>((resolve) => setTimeout(resolve, probeMs)),
      ]);
      if (this.terminalError) {
        throw this.terminalError;
      }
    }
  }

  private attachListeners(): void {
    this.child.stderr.on("data", (chunk: Buffer) => {
      this.stderrTail.append(chunk);
      if (this.options.onStderrLine) {
        this.readStderrLines(chunk);
      }
    });

    this.child.stderr.on("end", () => {
      if (this.stderrLineRemainder.length > 0) {
        this.emitStderrLine();
      }
    });

    this.child.stdout.on("data", (chunk: Buffer) => this.readStdoutLines(chunk));
    this.child.stdout.on("end", () => {
      if (this.stdoutLineBytes > 0 && !this.terminalError) {
        this.emitStdoutLine();
      }
    });

    let drainTimer: ReturnType<typeof setTimeout> | undefined;
    let finished = false;
    const finish = (code: number | null, signal: NodeJS.Signals | null) => {
      if (finished) {
        return;
      }
      finished = true;
      clearTimeout(drainTimer);
      this.destroyPipes();
      this.exited.resolve({ code, signal });
      this.closing = true;
      this.releaseAbandonedQuery();
      const expectedFailedTurn = code === 1 && this.endSessionAcked && this.lastResultFailed;
      if (code === 0 || expectedFailedTurn) {
        this.settleStartupOk();
        if (this.activeQueue) {
          this.activeQueue.close();
          this.activeQueue = undefined;
        }
        for (const [, entry] of this.pendingControls) {
          entry.deferred.reject(
            new KianaProtocolError(
              `Kiana exited before acknowledging control request. Stderr: ${this.stderrTail.snapshot()}`,
            ),
          );
        }
        this.pendingControls.clear();
      } else {
        this.failSession(classifyExitError(code, signal, this.stderrTail.snapshot()));
      }
    };
    this.child.once("close", finish);
    this.child.once("exit", (code, signal) => {
      this.childExited = true;
      // Drain replies already written by the child, even if a descendant keeps the pipes open.
      drainTimer = setTimeout(() => finish(code, signal), EXIT_STDIO_DRAIN_MS);
    });
    this.child.on("error", (err) => {
      this.failSession(new KianaProtocolError(`Kiana subprocess error: ${err.message}`));
    });

    this.child.stdin.on("error", () => {
      // BrokenPipe errors are reported via child close with exit code & stderr.
    });
  }

  private readStdoutLines(chunk: Buffer): void {
    let start = 0;
    while (start < chunk.length && !this.terminalError) {
      const newline = chunk.indexOf(0x0a, start);
      const end = newline === -1 ? chunk.length : newline;
      const lineBytes = this.stdoutLineBytes + end - start;
      const lastByte = end > start ? chunk[end - 1] : this.stdoutLine[this.stdoutLineBytes - 1];
      if (lineBytes - Number(lastByte === 0x0d) > this.maxLineBytes) {
        this.failSession(new KianaProtocolError(`JSONL line exceeds the ${this.maxLineBytes}-byte limit`));
        this.forceKill();
        return;
      }
      if (lineBytes > this.stdoutLine.length) {
        const capacity = Math.min(this.maxLineBytes + 1, Math.max(1024, this.stdoutLine.length * 2, lineBytes));
        const buffer = Buffer.allocUnsafe(capacity);
        this.stdoutLine.copy(buffer, 0, 0, this.stdoutLineBytes);
        this.stdoutLine = buffer;
      }
      chunk.copy(this.stdoutLine, this.stdoutLineBytes, start, end);
      this.stdoutLineBytes = lineBytes;
      if (newline !== -1) {
        this.emitStdoutLine();
      }
      start = end + 1;
    }
  }

  private emitStdoutLine(): void {
    const end = this.stdoutLineBytes - Number(this.stdoutLine[this.stdoutLineBytes - 1] === 0x0d);
    const line = this.stdoutLine.toString("utf8", 0, end);
    this.stdoutLineBytes = 0;
    if (!line.trim()) {
      return;
    }
    try {
      const parsed = JSON.parse(line) as ProtocolEvent;
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
        throw new Error("Protocol frame must be a JSON object");
      }
      this.handleInboundFrame(parsed);
    } catch (err) {
      this.failSession(new KianaProtocolError(`Invalid JSONL message: ${(err as Error).message}`));
      this.forceKill();
    }
  }

  private readStderrLines(chunk: Buffer): void {
    let start = 0;
    while (start < chunk.length) {
      const newline = chunk.indexOf(10, start);
      const end = newline === -1 ? chunk.length : newline;
      const remaining = STDERR_LIMIT_BYTES - this.stderrLineRemainder.length;
      if (remaining > 0 && end > start) {
        this.stderrLineRemainder = Buffer.concat([
          this.stderrLineRemainder,
          chunk.subarray(start, Math.min(end, start + remaining)),
        ]);
      }
      if (newline !== -1) {
        this.emitStderrLine();
      }
      start = end + 1;
    }
  }

  private emitStderrLine(): void {
    const line = this.stderrLineRemainder.toString("utf8").replace(/\r+$/, "");
    this.stderrLineRemainder = Buffer.alloc(0);
    try {
      this.options.onStderrLine?.(line);
    } catch {
      // Isolate host logging callback errors.
    }
  }

  private handleInboundFrame(frame: ProtocolEvent): void {
    const type = frame.type;
    if (type === "session" || type === "header") {
      const id =
        typeof frame.id === "string"
          ? frame.id
          : typeof frame.session_id === "string"
            ? frame.session_id
            : undefined;
      if (id) {
        this._sessionId = id;
      }
      this.settleStartupOk();
      this.dispatchEvent(frame);
      return;
    }
    if (type === "system_init") {
      if (typeof frame.session_id === "string" && frame.session_id) {
        this._sessionId = frame.session_id;
      }
      if (typeof frame.protocol_version === "string") {
        this._initializeResponse = frame as unknown as InitializeResponse;
      }
      this.settleStartupOk();
      this.dispatchEvent(frame);
      return;
    }
    if (type === "result") {
      const res = frame as unknown as ResultObject;
      if (res.session_id) {
        this._sessionId = res.session_id;
      }
      this.lastResultFailed = Boolean(res.is_error || res.subtype !== "success");
      this.releaseAbandonedQuery();
      const queue = this.activeQueue;
      this.activeQueue = undefined;
      if (queue) {
        queue.push(frame);
        queue.close();
      }
      return;
    }
    if (type === "control_response") {
      this.handleControlResponse(frame);
      return;
    }
    if (type === "control_cancel_request") {
      const reqId = (frame.request_id ?? frame.requestId) as string | undefined;
      if (reqId) {
        this.pendingInboundAbort.get(reqId)?.abort();
        this.pendingInboundAbort.delete(reqId);
      }
      return;
    }
    if (type === "control_request") {
      this.handleControlRequest(frame);
      this.dispatchEvent(frame);
      return;
    }
    this.dispatchEvent(frame);
  }

  private dispatchEvent(frame: ProtocolEvent): void {
    if (!this.startupDelivered) {
      this.startupEvents.push(frame);
    } else if (this.activeQueue) {
      this.activeQueue.push(frame);
    }
  }

  private handleControlResponse(frame: ProtocolEvent): void {
    const resp = frame.response as Record<string, unknown> | undefined;
    if (!resp || typeof resp !== "object") {
      return;
    }
    const requestId = (resp.request_id ?? resp.requestId) as string | undefined;
    if (!requestId) {
      return;
    }
    const entry = this.pendingControls.get(requestId);
    if (!entry) {
      if (!requestId.startsWith("sdk_cancel_")) {
        this.dispatchEvent(frame);
      }
      return;
    }
    if (resp.subtype === "success") {
      if (entry.isEndSession) {
        this.endSessionAcked = true;
      }
      if (entry.isInitialize && resp.response && typeof resp.response === "object" && !Array.isArray(resp.response)) {
        const response = resp.response as InitializeResponse;
        this._initializeResponse = response;
        if (Number.isSafeInteger(response.max_line_bytes) && response.max_line_bytes > 0) {
          this.maxLineBytes = Math.min(response.max_line_bytes, DEFAULT_MAX_LINE_BYTES);
        }
      }
      entry.deferred.resolve(resp.response as JsonValue | undefined);
    } else {
      const errorInfo = resp.error_info as ErrorInfo | undefined;
      const err = errorInfo
        ? classifyErrorInfo(errorInfo)
        : new KianaProtocolError(String(resp.error ?? "Control request failed"));
      entry.deferred.reject(err);
    }
    this.pendingControls.delete(requestId);
  }

  private handleControlRequest(frame: ProtocolEvent): void {
    const requestId = (frame.request_id ?? frame.requestId) as string | undefined;
    const req = frame.request as Record<string, unknown> | undefined;
    if (!requestId || !req || typeof req !== "object") {
      return;
    }
    const subtype = req.subtype;
    if (subtype === "can_use_tool") {
      this.dispatchPermissionRequest(requestId, req as unknown as PermissionPromptRequest);
    } else if (subtype === "call_host_tool" || subtype === "call_tool") {
      this.dispatchHostToolRequest(requestId, req);
    }
  }

  private dispatchPermissionRequest(requestId: string, prompt: PermissionPromptRequest): void {
    const controller = new AbortController();
    this.pendingInboundAbort.set(requestId, controller);
    const handler = this.options.onPermission;
    void (async () => {
      try {
        if (!handler) {
          this.sendControlError(requestId, "No permission handler is configured");
          return;
        }
        const outcome = await handler(prompt, controller.signal);
        if (controller.signal.aborted) {
          return;
        }
        const toolUseId = outcome.toolUseID ?? prompt.tool_use_id ?? null;
        const payload: JsonObject =
          outcome.behavior === "allow"
            ? {
                behavior: "allow",
                updatedInput: outcome.updatedInput ?? {},
                updatedPermissions: outcome.updatedPermissions ?? [],
                toolUseID: toolUseId,
              }
            : {
                behavior: "deny",
                message: outcome.message,
                interrupt: Boolean(outcome.interrupt),
                toolUseID: toolUseId,
              };
        this.sendControlSuccess(requestId, payload);
      } catch (err) {
        if (!controller.signal.aborted) {
          this.sendControlError(requestId, err instanceof Error ? err.message : String(err));
        }
      } finally {
        this.pendingInboundAbort.delete(requestId);
      }
    })();
  }

  private dispatchHostToolRequest(requestId: string, req: Record<string, unknown>): void {
    const controller = new AbortController();
    this.pendingInboundAbort.set(requestId, controller);
    const toolName = String(req.tool_name ?? req.toolName ?? req.name ?? "");
    const toolUseId = (req.tool_use_id ?? req.toolUseId ?? req.toolUseID ?? null) as string | null;
    const handlers = this.options.toolHandlers;
    const handler = handlers && Object.hasOwn(handlers, toolName) ? handlers[toolName] : undefined;
    void (async () => {
      try {
        if (!handler) {
          this.sendControlError(requestId, `No host tool registered with name '${toolName}'`);
          return;
        }
        const output = await handler(
          {
            tool_name: toolName,
            input: (req.input ?? req.args ?? {}) as JsonValue,
            tool_use_id: toolUseId,
          },
          controller.signal,
        );
        if (controller.signal.aborted) {
          return;
        }
        this.sendControlSuccess(requestId, {
          content: output.content,
          is_error: Boolean(output.is_error),
          ...(toolUseId ? { tool_use_id: toolUseId } : {}),
        });
      } catch (err) {
        if (!controller.signal.aborted) {
          this.sendControlError(requestId, err instanceof Error ? err.message : String(err));
        }
      } finally {
        this.pendingInboundAbort.delete(requestId);
      }
    })();
  }

  private sendControl(
    subtype: string,
    extra: Record<string, unknown> | undefined,
    trackReply: boolean,
  ): Promise<JsonValue | undefined> {
    const prefix = trackReply ? "sdk_" : "sdk_cancel_";
    const requestId = `${prefix}${this.nextControlId++}`;
    const line = JSON.stringify({
      type: "control_request",
      request_id: requestId,
      request: { subtype, ...extra },
    });
    if (!trackReply) {
      this.writeLine(line);
      return Promise.resolve(undefined);
    }
    const deferred = createDeferred<JsonValue | undefined>();
    this.pendingControls.set(requestId, {
      deferred,
      isEndSession: subtype === "end_session",
      isInitialize: subtype === "initialize",
    });
    this.writeLine(line);
    return deferred.promise;
  }

  private sendControlSuccess(requestId: string, response: JsonValue): void {
    this.writeLine(
      JSON.stringify({
        type: "control_response",
        response: { subtype: "success", request_id: requestId, response },
      }),
    );
  }

  private sendControlError(requestId: string, error: string): void {
    this.writeLine(
      JSON.stringify({
        type: "control_response",
        response: { subtype: "error", request_id: requestId, error },
      }),
    );
  }

  private writeLine(line: string): void {
    if (!this.child.stdin.destroyed && this.child.stdin.writable) {
      this.child.stdin.write(`${line}\n`);
    }
  }

  private settleStartupOk(): void {
    if (!this.startupSettled) {
      this.startupSettled = true;
      this.startupReady.resolve();
    }
  }

  private failSession(error: KianaSdkError): void {
    if (this.terminalError) {
      return;
    }
    this.terminalError = error;
    this.releaseAbandonedQuery();
    if (!this.startupSettled) {
      this.startupSettled = true;
      this.startupReady.reject(error);
    }
    if (this.activeQueue) {
      this.activeQueue.fail(error);
      this.activeQueue = undefined;
    }
    for (const [, entry] of this.pendingControls) {
      entry.deferred.reject(error);
    }
    this.pendingControls.clear();
    for (const controller of this.pendingInboundAbort.values()) {
      controller.abort();
    }
    this.pendingInboundAbort.clear();
  }

  private async waitForExitWithEscalation(
    gracefulMs: number,
    termMs: number,
  ): Promise<{ code: number | null; signal: NodeJS.Signals | null; escalated: boolean }> {
    const first = await raceExit(this.exited.promise, gracefulMs);
    if (first || this.childExited) {
      return { ...(first ?? await this.exited.promise), escalated: false };
    }
    try {
      this.child.kill("SIGTERM");
    } catch {
      // Child may already be exiting.
    }
    const second = await raceExit(this.exited.promise, termMs);
    if (second) {
      return { ...second, escalated: true };
    }
    this.forceKill();
    const finalExit = await raceExit(this.exited.promise, KILL_TIMEOUT_MS);
    return { ...(finalExit ?? { code: null, signal: "SIGKILL" }), escalated: true };
  }

  private forceKill(): void {
    try {
      this.child.kill("SIGKILL");
    } catch {
      // Ignore already exited child.
    }
    this.destroyPipes();
  }

  private destroyPipes(): void {
    this.stdoutLine = Buffer.alloc(0);
    this.stdoutLineBytes = 0;
    this.child.stdin.destroy();
    this.child.stdout.destroy();
    this.child.stderr.destroy();
  }
}

async function waitForDrain(completed: Promise<void>, signal?: AbortSignal): Promise<void> {
  if (!signal) {
    return completed;
  }
  const cancelled = createDeferred<never>();
  const onAbort = () => cancelled.reject(new KianaCancelledError());
  signal.addEventListener("abort", onAbort, { once: true });
  try {
    await Promise.race([completed, cancelled.promise]);
  } finally {
    signal.removeEventListener("abort", onAbort);
  }
}

async function raceExit<T>(promise: Promise<T>, ms: number): Promise<T | undefined> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      promise,
      new Promise<undefined>((resolve) => {
        timer = setTimeout(() => resolve(undefined), ms);
      }),
    ]);
  } finally {
    if (timer) {
      clearTimeout(timer);
    }
  }
}

async function withTimeout<T>(promise: Promise<T>, ms: number, onTimeout: () => void): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      promise,
      new Promise<never>((_, reject) => {
        timer = setTimeout(() => {
          onTimeout();
          reject(new KianaTimeoutError());
        }, ms);
      }),
    ]);
  } finally {
    if (timer) {
      clearTimeout(timer);
    }
  }
}

/** Entry point for starting Kiana sessions or running one-shot prompts. */
export class KianaClient {
  private readonly defaultOptions: KianaOptions;

  /**
   * Creates a client with reusable launch settings.
   * @param options - Defaults for subsequent instance calls.
   */
  constructor(options: KianaOptions = {}) {
    this.defaultOptions = options;
  }

  /**
   * Opens a running session for sequential turns. The caller is responsible for closing it.
   * @param options - Subprocess and protocol settings.
   */
  static connect(options: KianaOptions = {}): Promise<KianaSession> {
    return KianaSession.spawn(options);
  }

  /**
   * Runs one prompt in a new session and closes it before returning.
   * @param options - Subprocess and protocol settings.
   * @param input - Plain text or input blocks for the turn.
   * @param queryOptions - Per-turn correlation, schema, and cancellation settings.
   * @returns The collected text, terminal result, and final process diagnostics.
   */
  static async prompt(
    options: KianaOptions,
    input: QueryInput,
    queryOptions?: QueryOptions,
  ): Promise<PromptResult> {
    const session = await KianaClient.connect(options);
    let answer: PromptResult | undefined;
    let queryError: unknown;
    try {
      answer = await session.prompt(input, queryOptions);
    } catch (err) {
      queryError = err;
    }
    if (queryError !== undefined) {
      try {
        await session.close();
      } catch {
        // Prefer the original query error when shutdown also reports the failure.
      }
      throw queryError;
    }
    const diagnostics = await session.close();
    return { ...answer!, diagnostics };
  }

  /**
   * Collects structured output from a successful turn in a temporary session.
   * @typeParam T - Expected shape of the output.
   * @param options - Subprocess and protocol settings.
   * @param input - Plain text or input blocks for the turn.
   * @param schema - Optional JSON Schema for the turn and, when unset in options, for launch.
   * @param queryOptions - Per-turn correlation and cancellation settings.
   * @throws {KianaSdkError} The turn failed or the result lacked structured output.
   */
  static async promptStructured<T>(
    options: KianaOptions,
    input: QueryInput,
    schema?: JsonObject,
    queryOptions?: Omit<QueryOptions, "jsonSchema">,
  ): Promise<StructuredPromptResult<T>> {
    const merged: KianaOptions =
      schema && !options.jsonSchema ? { ...options, jsonSchema: schema } : options;
    const session = await KianaClient.connect(merged);
    let answer: StructuredPromptResult<T> | undefined;
    let queryError: unknown;
    try {
      answer = await session.promptStructured<T>(input, schema, queryOptions);
    } catch (err) {
      queryError = err;
    }
    if (queryError !== undefined) {
      try {
        await session.close();
      } catch {
        // Prefer the original query error when shutdown also reports the failure.
      }
      throw queryError;
    }
    const diagnostics = await session.close();
    return { ...answer!, diagnostics };
  }

  /**
   * Opens a session using the client's defaults. The caller is responsible for closing it.
   * @param overrides - Settings that replace matching top-level defaults.
   */
  connect(overrides: KianaOptions = {}): Promise<KianaSession> {
    return KianaClient.connect({ ...this.defaultOptions, ...overrides });
  }

  /**
   * Runs one prompt in a temporary session using the client's default launch settings.
   * @param input - Plain text or input blocks for the turn.
   * @param queryOptions - Per-turn correlation, schema, and cancellation settings.
   */
  prompt(input: QueryInput, queryOptions?: QueryOptions): Promise<PromptResult> {
    return KianaClient.prompt(this.defaultOptions, input, queryOptions);
  }

  /**
   * Collects structured output in a temporary session using the client's launch settings.
   * @typeParam T - Expected shape of the output.
   * @param input - Plain text or input blocks for the turn.
   * @param schema - JSON Schema for the turn's structured output.
   * @param queryOptions - Per-turn correlation and cancellation settings.
   */
  promptStructured<T>(
    input: QueryInput,
    schema?: JsonObject,
    queryOptions?: Omit<QueryOptions, "jsonSchema">,
  ): Promise<StructuredPromptResult<T>> {
    return KianaClient.promptStructured<T>(this.defaultOptions, input, schema, queryOptions);
  }
}
