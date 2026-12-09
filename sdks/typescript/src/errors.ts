/** Error types and classification helpers for CLI exits and stream-json responses. */

import type {
  ErrorInfo,
  PermissionDenial,
  ProtocolErrorCode,
  ProtocolStopReason,
  ResultBudget,
  ResultObject,
} from "./protocol.js";

/** Standardized process exit codes from the Kiana headless CI contract. */
export const CiExitCode = {
  Success: 0,
  UsageOrConfigError: 2,
  AuthError: 3,
  PermissionDenied: 4,
  BudgetOrTimeoutExceeded: 5,
  Interrupted: 130,
} as const;

/** A recognized Kiana headless CI exit code. */
export type CiExitCode = (typeof CiExitCode)[keyof typeof CiExitCode];

const KNOWN_CI_EXIT_CODES: ReadonlySet<number> = new Set(Object.values(CiExitCode));

/**
 * Returns the standardized exit code when the process status matches the headless CI contract.
 * @param code - Raw process exit status.
 * @returns A recognized exit code, or undefined for other statuses.
 */
export function toCiExitCode(code: number | null | undefined): CiExitCode | undefined {
  if (typeof code === "number" && KNOWN_CI_EXIT_CODES.has(code)) {
    return code as CiExitCode;
  }
  return undefined;
}

/** Optional protocol and process context attached to an SDK error. */
export interface KianaErrorOptions {
  /** Standardized headless CI exit code, when known. */
  ciExitCode?: CiExitCode;
  /** Machine-readable protocol error code, when known. */
  errorCode?: ProtocolErrorCode;
  /** Structured error information from Kiana, when available. */
  errorInfo?: ErrorInfo;
  /** Captured subprocess stderr tail, when available. */
  stderr?: string;
  /** Original error that led to the SDK failure. */
  cause?: unknown;
}

/** Base error carrying the SDK classification and available protocol or process diagnostics. */
export class KianaSdkError extends Error {
  /** Standardized headless CI exit code, when known. */
  readonly ciExitCode: CiExitCode | undefined;
  /** Machine-readable protocol error code, when known. */
  readonly errorCode: ProtocolErrorCode | undefined;
  /** Structured error information from Kiana, when available. */
  readonly errorInfo: ErrorInfo | undefined;
  /** Captured subprocess stderr tail, when available. */
  readonly stderr: string | undefined;

  /**
   * @param message - Text shown for the error.
   * @param options - Structured error information, process diagnostics, and optional cause.
   */
  constructor(message: string, options: KianaErrorOptions = {}) {
    super(message, options.cause !== undefined ? { cause: options.cause } : undefined);
    this.name = "KianaSdkError";
    this.ciExitCode = options.ciExitCode;
    this.errorCode = options.errorCode ?? options.errorInfo?.code;
    this.errorInfo = options.errorInfo;
    this.stderr = options.stderr;
  }

  /** Whether the structured protocol error permits a retry. */
  get retryable(): boolean {
    return this.errorInfo?.retryable ?? false;
  }

  /** Suggested retry delay in milliseconds, when specified by Kiana. */
  get retryAfterMs(): number | undefined {
    return this.errorInfo?.retry_after_ms;
  }
}

/** The configured Kiana executable could not be found. */
export class KianaBinaryNotFoundError extends KianaSdkError {
  /** Executable path or name the SDK tried to launch. */
  readonly executable: string;

  /**
   * @param executable - Executable name or path the SDK tried to launch.
   * @param cause - Original subprocess startup error, when available.
   */
  constructor(executable: string, cause?: unknown) {
    super(
      `Failed to start Kiana binary at '${executable}' (not found). ` +
        `Fix: install \`kiana\` into PATH, set KIANA_BIN=/path/to/kiana, ` +
        `or pass { executable: "/path/to/kiana" }.`,
      { ciExitCode: CiExitCode.UsageOrConfigError, cause },
    );
    this.name = "KianaBinaryNotFoundError";
    this.executable = executable;
  }
}

/** A launch option, CLI argument, or request setting was rejected. */
export class KianaConfigError extends KianaSdkError {
  /** The invalid option or request category. */
  readonly field: string;
  /** Suggested correction, when available. */
  readonly suggestion: string | undefined;

  /**
   * @param field - Rejected option or request category.
   * @param message - Reason the configuration was rejected.
   * @param suggestion - Optional corrective action.
   */
  constructor(field: string, message: string, suggestion?: string) {
    const suffix = suggestion ? ` Suggestion: ${suggestion}` : "";
    super(`Invalid Kiana configuration (${field}): ${message}${suffix}`, {
      ciExitCode: CiExitCode.UsageOrConfigError,
    });
    this.name = "KianaConfigError";
    this.field = field;
    this.suggestion = suggestion;
  }
}

/** The provider credentials were missing or rejected. */
export class KianaAuthError extends KianaSdkError {
  /** Provider associated with the authentication failure, when known. */
  readonly provider: string | undefined;

  /**
   * @param detail - Authentication error detail.
   * @param options - Optional provider name, protocol error, and stderr tail.
   */
  constructor(detail: string, options: { provider?: string; errorInfo?: ErrorInfo; stderr?: string } = {}) {
    super(`Kiana authentication failed: ${detail}`, {
      ciExitCode: CiExitCode.AuthError,
      errorCode: options.errorInfo?.code ?? "authentication_failed",
      errorInfo: options.errorInfo,
      stderr: options.stderr,
    });
    this.name = "KianaAuthError";
    this.provider = options.provider;
  }
}

/** The session permission or sandbox policy blocked a tool operation. */
export class KianaPermissionError extends KianaSdkError {
  /** Tool permission denials reported for the turn. */
  readonly denials: PermissionDenial[];

  /**
   * @param detail - Reason access was denied.
   * @param options - Optional denied operations, protocol error, and stderr tail.
   */
  constructor(
    detail: string,
    options: { denials?: PermissionDenial[]; errorInfo?: ErrorInfo; stderr?: string } = {},
  ) {
    super(`Kiana permission denied: ${detail}`, {
      ciExitCode: CiExitCode.PermissionDenied,
      errorCode: options.errorInfo?.code ?? "permission_denied",
      errorInfo: options.errorInfo,
      stderr: options.stderr,
    });
    this.name = "KianaPermissionError";
    this.denials = options.denials ?? [];
  }
}

/** A budget, provider limit, or timeout condition stopped the turn. */
export class KianaBudgetError extends KianaSdkError {
  /** Limit and usage information when reported for the turn. */
  readonly budget: ResultBudget | undefined;
  /** Protocol stop reason, when reported. */
  readonly stopReason: ProtocolStopReason | undefined;

  /**
   * @param detail - Reason the limit was reached.
   * @param options - Optional budget, stop reason, protocol error, and stderr tail.
   */
  constructor(
    detail: string,
    options: {
      budget?: ResultBudget;
      stopReason?: ProtocolStopReason;
      errorInfo?: ErrorInfo;
      stderr?: string;
    } = {},
  ) {
    super(`Kiana budget or limit exceeded: ${detail}`, {
      ciExitCode: CiExitCode.BudgetOrTimeoutExceeded,
      errorCode: options.errorInfo?.code,
      errorInfo: options.errorInfo,
      stderr: options.stderr,
    });
    this.name = "KianaBudgetError";
    this.budget = options.budget;
    this.stopReason = options.stopReason;
  }
}

/** Kiana rejected the requested protocol version. */
export class KianaUnsupportedProtocolError extends KianaSdkError {
  /**
   * @param detail - Version mismatch detail.
   * @param errorInfo - Protocol error returned by Kiana, when available.
   */
  constructor(detail: string, errorInfo?: ErrorInfo) {
    super(`Unsupported Kiana protocol version: ${detail}`, {
      ciExitCode: CiExitCode.UsageOrConfigError,
      errorCode: "unsupported_version",
      errorInfo,
    });
    this.name = "KianaUnsupportedProtocolError";
  }
}

/** An unexpected message, protocol state, or response prevented the operation. */
export class KianaProtocolError extends KianaSdkError {
  /**
   * @param message - Protocol failure detail.
   * @param options - Optional structured error and stderr tail.
   */
  constructor(message: string, options: { errorInfo?: ErrorInfo; stderr?: string } = {}) {
    super(`Kiana protocol error: ${message}`, {
      ciExitCode: CiExitCode.UsageOrConfigError,
      errorInfo: options.errorInfo,
      stderr: options.stderr,
    });
    this.name = "KianaProtocolError";
  }
}

/** Kiana exited without a more specific SDK error classification. */
export class KianaProcessExitError extends KianaSdkError {
  /** Raw subprocess exit status, or null when absent. */
  readonly exitCode: number | null;
  /** Process termination signal, or null when absent. */
  readonly signal: NodeJS.Signals | null;

  /**
   * @param exitCode - Subprocess exit code, if available.
   * @param signal - Signal that terminated the process, if available.
   * @param stderr - Captured stderr tail.
   */
  constructor(exitCode: number | null, signal: NodeJS.Signals | null, stderr: string) {
    super(`Kiana exited with code ${exitCode} (signal ${signal ?? "none"}). Stderr: ${stderr}`, {
      ciExitCode: toCiExitCode(exitCode),
      stderr,
    });
    this.name = "KianaProcessExitError";
    this.exitCode = exitCode;
    this.signal = signal;
  }
}

/** An SDK operation exceeded its deadline. */
export class KianaTimeoutError extends KianaSdkError {
  /**
   * @param message - Optional deadline error message.
   */
  constructor(message = "Kiana operation timed out") {
    super(message, { ciExitCode: CiExitCode.BudgetOrTimeoutExceeded, errorCode: "timeout" });
    this.name = "KianaTimeoutError";
  }
}

/** An SDK operation was interrupted or cancelled. */
export class KianaCancelledError extends KianaSdkError {
  /**
   * @param message - Optional cancellation error message.
   */
  constructor(message = "Kiana operation was cancelled") {
    super(message, { ciExitCode: CiExitCode.Interrupted, errorCode: "cancelled" });
    this.name = "KianaCancelledError";
  }
}

/** A failed terminal result with no more specific SDK error classification. */
export class KianaTurnFailedError extends KianaSdkError {
  /** Terminal result carrying the failed turn details. */
  readonly result: ResultObject;

  /**
   * @param result - Terminal result that reported failure.
   */
  constructor(result: ResultObject) {
    const detail = result.result.trim() || `turn finished with subtype ${result.subtype}`;
    super(`Kiana turn failed (${result.subtype}): ${detail}`, {
      ciExitCode: inferResultCiExitCode(result),
      errorCode: result.error_code ?? undefined,
    });
    this.name = "KianaTurnFailedError";
    this.result = result;
  }
}

function looksLikeAuthFailure(text: string): boolean {
  const lower = text.toLowerCase();
  return (
    lower.includes("no models available") ||
    lower.includes("authentication failed") ||
    lower.includes("invalid api key") ||
    lower.includes("missing api key") ||
    lower.includes("api key is required") ||
    lower.includes("unauthorized")
  );
}

function detectProviderHint(text: string): string | undefined {
  const lower = text.toLowerCase();
  for (const provider of ["anthropic", "openai", "google", "gemini", "openrouter"]) {
    if (lower.includes(provider)) {
      return provider;
    }
  }
  return undefined;
}

function formatHeadlessAuthDetail(raw: string): string {
  const base = raw.trim() || "Missing or invalid provider credentials";
  if (base.includes("/login")) {
    return (
      `${base} (Headless fix: set ANTHROPIC_API_KEY / OPENAI_API_KEY / GEMINI_API_KEY, ` +
      `or pass credentials via KianaOptions.env.)`
    );
  }
  return base;
}

/**
 * Infers a standardized exit code from a terminal protocol result.
 * @param result - Result carrying the explicit code, failure details, or stop reason.
 * @returns The matching CI exit code, or undefined when the result cannot be classified.
 */
export function inferResultCiExitCode(result: ResultObject): CiExitCode | undefined {
  const explicit = toCiExitCode(result.exit_code);
  if (explicit !== undefined) {
    return explicit;
  }
  if (result.error_code) {
    switch (result.error_code) {
      case "invalid_request":
      case "unsupported_version":
      case "line_too_long":
        return CiExitCode.UsageOrConfigError;
      case "authentication_failed":
        return CiExitCode.AuthError;
      case "permission_denied":
        return CiExitCode.PermissionDenied;
      case "billing_exhausted":
      case "rate_limited":
      case "context_limit_exceeded":
      case "timeout":
        return CiExitCode.BudgetOrTimeoutExceeded;
      case "cancelled":
        return CiExitCode.Interrupted;
      default:
        break;
    }
  }
  switch (result.error_category) {
    case "usage_or_config_error":
      return CiExitCode.UsageOrConfigError;
    case "auth_error":
      return CiExitCode.AuthError;
    case "permission_denied":
      return CiExitCode.PermissionDenied;
    case "budget_or_timeout_exceeded":
      return CiExitCode.BudgetOrTimeoutExceeded;
    case "interrupted":
      return CiExitCode.Interrupted;
    default:
      break;
  }
  if (result.stop_reason === "aborted") {
    return CiExitCode.Interrupted;
  }
  if (
    result.subtype === "error_budget" ||
    result.subtype === "error_max_structured_output_retries" ||
    result.stop_reason === "turnCapped" ||
    result.stop_reason === "tokenCapped" ||
    result.stop_reason === "costCapped" ||
    result.stop_reason === "timeCapped"
  ) {
    return CiExitCode.BudgetOrTimeoutExceeded;
  }
  if (!result.is_error && result.subtype === "success") {
    return CiExitCode.Success;
  }
  return undefined;
}

/**
 * Maps an unsuccessful subprocess exit to an SDK error.
 * @param code - Raw process exit code, if available.
 * @param signal - Process termination signal, if available.
 * @param stderr - Captured stderr used for diagnostics and authentication hints.
 */
export function classifyExitError(
  code: number | null,
  signal: NodeJS.Signals | null,
  stderr: string,
): KianaSdkError {
  if (code === CiExitCode.AuthError || looksLikeAuthFailure(stderr)) {
    return new KianaAuthError(formatHeadlessAuthDetail(stderr), {
      provider: detectProviderHint(stderr),
      stderr,
    });
  }
  if (code === CiExitCode.PermissionDenied) {
    return new KianaPermissionError(
      stderr.trim() || "Permission or sandbox policy blocked the operation",
      { stderr },
    );
  }
  if (code === CiExitCode.BudgetOrTimeoutExceeded) {
    return new KianaBudgetError(stderr.trim() || "Budget, turn, or time limit exceeded", {
      stderr,
    });
  }
  if (code === CiExitCode.Interrupted) {
    return new KianaCancelledError();
  }
  if (code === CiExitCode.UsageOrConfigError) {
    return new KianaConfigError(
      "cli",
      stderr.trim() || "Kiana rejected CLI arguments or configuration",
    );
  }
  return new KianaProcessExitError(code, signal, stderr);
}

/**
 * Maps a structured protocol error to its SDK error class.
 * @param info - Error payload returned by Kiana.
 */
export function classifyErrorInfo(info: ErrorInfo): KianaSdkError {
  switch (info.code) {
    case "authentication_failed":
      return new KianaAuthError(formatHeadlessAuthDetail(info.message), {
        provider: detectProviderHint(info.message),
        errorInfo: info,
      });
    case "permission_denied":
      return new KianaPermissionError(info.message, { errorInfo: info });
    case "billing_exhausted":
    case "rate_limited":
    case "context_limit_exceeded":
      return new KianaBudgetError(info.message, { errorInfo: info });
    case "timeout":
      return new KianaTimeoutError(info.message);
    case "cancelled":
      return new KianaCancelledError(info.message);
    case "unsupported_version":
      return new KianaUnsupportedProtocolError(info.message, info);
    default:
      return new KianaProtocolError(info.message, { errorInfo: info });
  }
}

/**
 * Maps a failed turn result to its SDK error class.
 * @param result - Terminal result carrying the failure details.
 */
export function classifyResultError(result: ResultObject): KianaSdkError {
  const exitCode = inferResultCiExitCode(result);
  const detail = result.result.trim() || `turn finished with subtype ${result.subtype}`;

  if (
    result.error_code === "authentication_failed" ||
    result.error_category === "auth_error" ||
    exitCode === CiExitCode.AuthError ||
    looksLikeAuthFailure(result.result)
  ) {
    return new KianaAuthError(formatHeadlessAuthDetail(detail), {
      provider: detectProviderHint(detail),
    });
  }
  if (
    result.error_code === "permission_denied" ||
    result.error_category === "permission_denied" ||
    exitCode === CiExitCode.PermissionDenied ||
    result.permission_denials.length > 0
  ) {
    const denialDetail =
      result.result.trim() ||
      result.permission_denials.map((d) => `${d.tool_name}: ${d.reason}`).join("; ");
    return new KianaPermissionError(denialDetail || detail, {
      denials: result.permission_denials,
    });
  }
  if (
    result.error_code === "billing_exhausted" ||
    result.error_code === "rate_limited" ||
    result.error_code === "context_limit_exceeded" ||
    result.error_code === "timeout" ||
    result.error_category === "budget_or_timeout_exceeded" ||
    exitCode === CiExitCode.BudgetOrTimeoutExceeded ||
    result.subtype === "error_budget" ||
    result.budget != null
  ) {
    return new KianaBudgetError(detail, {
      budget: result.budget ?? undefined,
      stopReason: result.stop_reason ?? undefined,
    });
  }
  if (
    result.error_code === "cancelled" ||
    result.error_category === "interrupted" ||
    exitCode === CiExitCode.Interrupted ||
    result.stop_reason === "aborted"
  ) {
    return new KianaCancelledError(detail);
  }
  if (result.error_code === "unsupported_version") {
    return new KianaUnsupportedProtocolError(detail);
  }
  if (
    result.error_category === "usage_or_config_error" ||
    exitCode === CiExitCode.UsageOrConfigError
  ) {
    return new KianaConfigError("request", detail);
  }
  return new KianaTurnFailedError(result);
}

/**
 * Returns the terminal result when the turn completed successfully.
 * @param result - Terminal result to check.
 * @throws {KianaSdkError} The turn failed, carries a non-success subtype, or is still pending.
 */
export function assertResultOk(result: ResultObject): ResultObject {
  if (result.is_error || result.subtype !== "success" || result.stop_reason === "pending") {
    throw classifyResultError(result);
  }
  return result;
}
