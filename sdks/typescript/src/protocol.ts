/** Stream-json wire types and helpers for permission replies and incremental output. */

import type { CiExitCode } from "./errors.js";

/** A value that can be represented in JSON on the wire. */
export type JsonValue = null | boolean | number | string | JsonValue[] | JsonObject;
/** A JSON object keyed by strings. */
export type JsonObject = { [key: string]: JsonValue };

/** Machine-readable stream-json error codes. */
export type ProtocolErrorCode =
  | "invalid_request"
  | "unsupported_version"
  | "line_too_long"
  | "authentication_failed"
  | "permission_denied"
  | "billing_exhausted"
  | "rate_limited"
  | "overloaded"
  | "context_limit_exceeded"
  | "timeout"
  | "disconnected"
  | "cancelled"
  | "internal_error";

/** A protocol error with optional retry and provider metadata. */
export interface ErrorInfo {
  /** Machine-readable error code. */
  code: ProtocolErrorCode;
  /** Human-readable error detail. */
  message: string;
  /** Whether the server indicates the operation can be retried. */
  retryable: boolean;
  /** Suggested delay in milliseconds before retrying. */
  retry_after_ms?: number;
  /** HTTP status when an upstream provider supplied one. */
  http_status?: number;
  /** Additional error details supplied by Kiana. */
  details?: JsonValue;
}

/** The terminal outcome reported for a turn. */
export type ResultSubtype =
  | "success"
  | "error_during_execution"
  | "error_budget"
  | "error_max_structured_output_retries";

/** The broad error classification used by the headless CI contract. */
export type ResultErrorCategory =
  | "usage_or_config_error"
  | "auth_error"
  | "permission_denied"
  | "budget_or_timeout_exceeded"
  | "interrupted"
  | "execution_error";

/** The state or stopping condition of the underlying turn. */
export type ProtocolStopReason =
  | "pending"
  | "stop"
  | "length"
  | "toolUse"
  | "error"
  | "aborted"
  | "deferred"
  | "turnCapped"
  | "tokenCapped"
  | "costCapped"
  | "timeCapped";

/** Token usage and cost as reported by Kiana. */
export interface ResultUsage {
  /** Input token count. */
  input: number;
  /** Generated output token count. */
  output: number;
  /** Tokens read from the prompt cache. */
  cacheRead: number;
  /** Tokens written to the prompt cache. */
  cacheWrite: number;
  /** Total token count as reported by Kiana. */
  totalTokens: number;
  /** Reported cost in US dollars. */
  cost: number;
}

/** A tool invocation denied by the session permission policy. */
export interface PermissionDenial {
  /** Tool whose invocation was blocked. */
  tool_name: string;
  /** Permission failure detail from Kiana. */
  reason: string;
  /** Operation target as reported by Kiana. */
  target: string;
}

/** The configured limit and consumption for a budget that stopped the turn. */
export interface ResultBudget {
  /** Budget dimension that constrained the turn. */
  kind: "turn" | "token" | "cost" | "wallClock";
  /** Configured maximum in the units of the selected dimension. */
  limit: number;
  /** Amount consumed in the same units as the limit. */
  used: number;
}

/** Visible text channel and display text in a response containing a refusal. */
export interface ResultContentBlock {
  kind: "text" | "refusal";
  text: string;
}

/** The terminal stream-json result, including output, usage, and failure metadata. */
export interface ResultObject {
  /** Discriminator when the result is carried as a stream event. */
  type?: "result";
  /** Outcome reported by Kiana. */
  subtype: ResultSubtype;
  /** Whether Kiana flagged the turn as failed. */
  is_error: boolean;
  /** Final result text. */
  result: string;
  /** Ordered visible text blocks, present when the model explicitly refused. */
  content_blocks?: ResultContentBlock[] | null;
  /** Identifier of the session that produced the result. */
  session_id: string;
  /** Number of turns reported by Kiana. */
  num_turns: number;
  /** Total reported cost in US dollars. */
  total_cost_usd: number;
  /** Reported token usage and cost. */
  usage: ResultUsage;
  /** Stopping condition, when provided. */
  stop_reason: ProtocolStopReason | null;
  /** Tool invocations denied during the turn. */
  permission_denials: PermissionDenial[];
  /** Structured JSON output, or null when absent. */
  structured_output: JsonValue;
  /** Budget details for a limit stop, when reported. */
  budget?: ResultBudget | null;
  /** Protocol error code, when reported. */
  error_code?: ProtocolErrorCode | null;
  /** Headless CI failure category, when reported. */
  error_category?: ResultErrorCategory | null;
  /** Standardized headless CI exit code, when reported. */
  exit_code?: CiExitCode | null;
  /** Reported duration in milliseconds. */
  duration_ms?: number | null;
  /** Caller-supplied query ID echoed by Kiana. */
  query_id?: string | null;
}

/** Inclusive range of supported stream-json protocol versions. */
export interface VersionRange {
  /** Oldest supported protocol version. */
  min: string;
  /** Newest supported protocol version. */
  max: string;
}

/** Client identity advertised during initialization. */
export interface ClientInfo {
  /** Host application name. */
  name: string;
  /** Host application version, when supplied. */
  version?: string;
}

/** Optional features that Kiana advertises for the negotiated protocol. */
export interface ProtocolCapabilities {
  /** Accepts input blocks beyond text. */
  multimodal_input?: boolean;
  /** Can emit Work events. */
  work_events?: boolean;
  /** Can emit subagent events. */
  subagent_events?: boolean;
  /** Supports structured result data. */
  structured_output?: boolean;
  /** Advertises experimental protocol support. */
  experimental?: boolean;
}

/** Controls how much of the event stream Kiana emits. */
export type EventProfile = "full" | "compact" | "result_only";

/** Negotiation settings sent to Kiana before the first turn. */
export interface InitializeRequest {
  /** Supported client version range. The SDK defaults to version 1.0. */
  protocol_version?: VersionRange;
  /** Optional identity of the calling SDK application. */
  client_info?: ClientInfo;
  /** Event types the client asks Kiana to suppress. */
  opt_out_events?: string[];
  /** Maximum JSONL line size requested by the client, in bytes. */
  max_line_bytes?: number;
  /** Requested level of detail of emitted events. */
  event_profile?: EventProfile;
  /** Tools registered by the host for Kiana to invoke. */
  host_tools?: ToolDefinition[];
}

/** Protocol version and settings accepted by Kiana. */
export interface InitializeResponse {
  /** Protocol version selected for the session. */
  protocol_version: string;
  /** Version range supported by Kiana. */
  supported_versions: VersionRange;
  /** Features advertised for the selected protocol. */
  capabilities: ProtocolCapabilities;
  /** Event types the server agreed to suppress. */
  opt_out_events?: string[];
  /** Negotiated maximum JSONL line size in bytes. */
  max_line_bytes: number;
  /** Event emission profile accepted by Kiana. */
  event_profile?: EventProfile;
}

/** Tool permission request forwarded to the host for a decision. */
export interface PermissionPromptRequest {
  /** Name of the tool requesting permission. */
  tool_name: string;
  /** Arguments supplied for the pending invocation. */
  input: JsonValue;
  /** Invocation identifier used to correlate the reply. */
  tool_use_id?: string | null;
  /** Suggested permission rule changes, when available. */
  permission_suggestions?: JsonValue[];
  /** Path relevant to the permission decision, when available. */
  blocked_path?: string | null;
  /** Reason permission is required, when available. */
  decision_reason?: string | null;
  /** Optional title for a host approval prompt. */
  title?: string | null;
  /** Optional display name for the invocation. */
  display_name?: string | null;
  /** Optional detail for a host approval prompt. */
  description?: string | null;
}

/** Host response that allows or denies a pending tool request. */
export type PermissionPromptOutcome =
  | {
      behavior: "allow";
      /** Replacement tool arguments for the allowed call. */
      updatedInput?: JsonObject | null;
      /** Permission updates included with the approval. */
      updatedPermissions?: JsonValue[];
      /** Correlation identifier. The session fills it from the request when omitted. */
      toolUseID?: string | null;
    }
  | {
      behavior: "deny";
      /** Reason returned to Kiana. */
      message: string;
      /** Requests interruption of the active turn as well as denial. */
      interrupt?: boolean;
      /** Correlation identifier. The session fills it from the request when omitted. */
      toolUseID?: string | null;
    };

/**
 * Allows a pending tool invocation.
 * @param updatedInput - Replacement tool arguments. The wire payload defaults to an empty object.
 */
export function allowPermission(updatedInput?: JsonObject): PermissionPromptOutcome {
  return {
    behavior: "allow",
    updatedInput: updatedInput ?? {},
    updatedPermissions: [],
  };
}

/**
 * Denies a pending tool invocation.
 * @param message - Reason returned to Kiana.
 * @param interrupt - Requests that Kiana also interrupt the active turn.
 */
export function denyPermission(message: string, interrupt = false): PermissionPromptOutcome {
  return {
    behavior: "deny",
    message,
    interrupt,
  };
}

/**
 * Denies a pending tool invocation and requests interruption of the turn.
 * @param message - Reason returned to Kiana.
 */
export function denyAndInterruptPermission(message: string): PermissionPromptOutcome {
  return denyPermission(message, true);
}

/** Host-provided tool metadata registered during initialization. */
export interface ToolDefinition {
  /** Name used to dispatch calls to the matching host handler. */
  name: string;
  /** Description exposed to the model. */
  description: string;
  /** JSON Schema for tool arguments. */
  inputSchema: JsonObject;
}

/** Invocation forwarded to a tool implementation in the host. */
export interface ToolCallRequest {
  /** Host tool to invoke. */
  tool_name: string;
  /** Arguments provided by Kiana. */
  input: JsonValue;
  /** Invocation identifier, when available. */
  tool_use_id?: string | null;
}

/** JSON output from a host-provided tool. */
export interface ToolCallOutput {
  /** JSON payload returned to Kiana. */
  content: JsonValue;
  /** Marks the payload as a tool failure when true. */
  is_error?: boolean;
}

/** Text content or a base64-encoded image with its media type. */
export type InputBlock =
  | { type: "text"; text: string }
  | { type: "image"; media_type: string; data: string };

/** Plain text or a sequence of typed content blocks for one turn. */
export type QueryInput = string | InputBlock[];

/** A stream-json event with a discriminator and event-specific fields. */
export interface ProtocolEvent {
  /** Event type as sent by Kiana. */
  type: string;
  /** Event-specific wire fields, which callers should narrow before use. */
  [key: string]: unknown;
}

/** Aggregated lifecycle data for one streamed tool invocation. */
export interface ToolCallRecord {
  /** Identifier shared by lifecycle events for the invocation. */
  toolCallId: string;
  /** Name of the invoked tool. */
  toolName: string;
  /** Arguments reported when the call started. */
  args: JsonValue;
  /** Parent invocation identifier, when available. */
  parentToolCallId?: string;
  /** Intermediate output in delivery order. */
  partialResults: JsonValue[];
  /** Final tool payload, when available. */
  result?: JsonValue;
  /** Whether the final event reported failure. */
  isError: boolean;
  /** Tool runtime in milliseconds, when reported. */
  durationMs?: number;
  /** Whether a tool execution end event was received. */
  completed: boolean;
}

/** A permission request, decision, or denial observed during a turn. */
export interface PermissionEventRecord {
  /** Stage of the permission decision. */
  kind: "requested" | "decided" | "denied";
  /** Tool involved in the permission event. */
  toolName: string;
  /** Operation target, or an empty string when unavailable. */
  target: string;
  /** Requested action, when reported. */
  action?: string;
  /** Request summary, when reported. */
  summary?: string;
  /** Decision taken, when reported. */
  decision?: string;
  /** Scope of the decision, when reported. */
  scope?: string;
  /** Reason for the request, decision, or denial. */
  reason?: string;
  /** Identifier shared by events for the same approval. */
  approvalId?: string;
}

/** Collected text, tool activity, permission activity, and result for one turn. */
export interface TurnSummary {
  /** Final result text with streamed text as a fallback. */
  text: string;
  /** Concatenated assistant reasoning fragments. */
  thinking: string;
  /** Concatenated shell output fragments. */
  bashOutput: string;
  /** Terminal result for the turn. */
  result: ResultObject;
  /** Invocations assembled from the observed tool lifecycle events. */
  toolCalls: ToolCallRecord[];
  /** Permission activity in delivery order. */
  permissionEvents: PermissionEventRecord[];
}

/** Returns assistant text from a top-level or nested delta event, or undefined for other events. */
export function extractTextDelta(event: ProtocolEvent): string | undefined {
  if (event.type === "text_delta" && typeof event.delta === "string") {
    return event.delta;
  }
  if (event.type === "message_update" && typeof event.assistantMessageEvent === "object" && event.assistantMessageEvent !== null) {
    const inner = event.assistantMessageEvent as Record<string, unknown>;
    if (inner.type === "text_delta" && typeof inner.delta === "string") {
      return inner.delta;
    }
  }
  return undefined;
}

/** Returns assistant thinking from a top-level or nested delta event, or undefined for other events. */
export function extractThinkingDelta(event: ProtocolEvent): string | undefined {
  if (event.type === "thinking_delta" && typeof event.delta === "string") {
    return event.delta;
  }
  if (event.type === "message_update" && typeof event.assistantMessageEvent === "object" && event.assistantMessageEvent !== null) {
    const inner = event.assistantMessageEvent as Record<string, unknown>;
    if (inner.type === "thinking_delta" && typeof inner.delta === "string") {
      return inner.delta;
    }
  }
  return undefined;
}

/** Returns shell output from a bash execution update, or undefined for other events. */
export function extractBashOutputDelta(event: ProtocolEvent): string | undefined {
  if (event.type === "bash_execution_update" && typeof event.delta === "string") {
    return event.delta;
  }
  return undefined;
}
