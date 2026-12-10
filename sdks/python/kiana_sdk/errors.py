"""Semantic error hierarchy and CiExitCode mapping for kiana-sdk."""

from __future__ import annotations

from enum import IntEnum
from typing import TYPE_CHECKING, Any, Optional

if TYPE_CHECKING:
    from .protocol import ErrorInfo, PermissionDenial, ResultBudget, ResultObject


class CiExitCode(IntEnum):
    """Standardized process exit codes defined by the Kiana headless CI contract."""

    SUCCESS = 0
    USAGE_OR_CONFIG_ERROR = 2
    AUTH_ERROR = 3
    PERMISSION_DENIED = 4
    BUDGET_OR_TIMEOUT_EXCEEDED = 5
    INTERRUPTED = 130


_KNOWN_CI_EXIT_CODES = {code.value: code for code in CiExitCode}


def to_ci_exit_code(code: Optional[int]) -> Optional[CiExitCode]:
    """Return a recognized headless CI exit code, or None for other process statuses."""
    if code is None or isinstance(code, bool):
        return None
    return _KNOWN_CI_EXIT_CODES.get(code)


class KianaSdkError(Exception):
    """Base exception carrying SDK classification and available protocol or process context."""

    def __init__(
        self,
        message: str,
        *,
        ci_exit_code: Optional[CiExitCode] = None,
        error_code: Optional[str] = None,
        error_info: Optional[ErrorInfo] = None,
        stderr: Optional[str] = None,
    ) -> None:
        """Store the message and any supplied CI code, protocol error, or stderr tail."""
        super().__init__(message)
        self.ci_exit_code = ci_exit_code
        self.error_code = error_code or (error_info.code if error_info else None)
        self.error_info = error_info
        self.stderr = stderr

    @property
    def retryable(self) -> bool:
        """Whether the structured protocol error indicates that a retry is possible."""
        return bool(self.error_info and self.error_info.retryable)

    @property
    def retry_after_ms(self) -> Optional[int]:
        """Suggested retry delay in milliseconds, or None when unavailable."""
        return self.error_info.retry_after_ms if self.error_info else None


class KianaBinaryNotFoundError(KianaSdkError):
    """The configured Kiana executable could not be found."""
    def __init__(self, executable: str) -> None:
        """Record the executable name or path that the SDK tried to launch."""
        super().__init__(
            f"Failed to start Kiana binary at '{executable}' (not found). "
            "Fix: install `kiana` into PATH, set KIANA_BIN=/path/to/kiana, "
            "or pass KianaOptions(executable='/path/to/kiana').",
            ci_exit_code=CiExitCode.USAGE_OR_CONFIG_ERROR,
        )
        self.executable = executable


class KianaConfigError(KianaSdkError):
    """A launch option, CLI argument, or request setting was rejected."""
    def __init__(
        self, field: str, message: str, suggestion: Optional[str] = None
    ) -> None:
        """Record the rejected field, reason, and optional suggested correction."""
        suffix = f" Suggestion: {suggestion}" if suggestion else ""
        super().__init__(
            f"Invalid Kiana configuration ({field}): {message}{suffix}",
            ci_exit_code=CiExitCode.USAGE_OR_CONFIG_ERROR,
        )
        self.field = field
        self.suggestion = suggestion


class KianaAuthError(KianaSdkError):
    """Provider credentials were missing or rejected."""
    def __init__(
        self,
        detail: str,
        *,
        provider: Optional[str] = None,
        error_info: Optional[ErrorInfo] = None,
        stderr: Optional[str] = None,
    ) -> None:
        """Record authentication details and any provider, protocol error, or stderr context."""
        super().__init__(
            f"Kiana authentication failed: {detail}",
            ci_exit_code=CiExitCode.AUTH_ERROR,
            error_code=(error_info.code if error_info else "authentication_failed"),
            error_info=error_info,
            stderr=stderr,
        )
        self.provider = provider


class KianaPermissionError(KianaSdkError):
    """A session permission or sandbox policy blocked a tool operation."""
    def __init__(
        self,
        detail: str,
        *,
        denials: Optional[list[PermissionDenial]] = None,
        error_info: Optional[ErrorInfo] = None,
        stderr: Optional[str] = None,
    ) -> None:
        """Record the failure detail and any denied calls, protocol error, or stderr context."""
        super().__init__(
            f"Kiana permission denied: {detail}",
            ci_exit_code=CiExitCode.PERMISSION_DENIED,
            error_code=(error_info.code if error_info else "permission_denied"),
            error_info=error_info,
            stderr=stderr,
        )
        self.denials = list(denials) if denials else []


class KianaBudgetError(KianaSdkError):
    """A budget, provider limit, or timeout condition stopped the turn."""
    def __init__(
        self,
        detail: str,
        *,
        budget: Optional[ResultBudget] = None,
        stop_reason: Optional[str] = None,
        error_info: Optional[ErrorInfo] = None,
        stderr: Optional[str] = None,
    ) -> None:
        """Record the failure detail and available budget, stop reason, or diagnostics."""
        super().__init__(
            f"Kiana budget or limit exceeded: {detail}",
            ci_exit_code=CiExitCode.BUDGET_OR_TIMEOUT_EXCEEDED,
            error_code=(error_info.code if error_info else None),
            error_info=error_info,
            stderr=stderr,
        )
        self.budget = budget
        self.stop_reason = stop_reason


class KianaUnsupportedProtocolError(KianaSdkError):
    """Kiana rejected the requested stream-json version."""
    def __init__(self, detail: str, *, error_info: Optional[ErrorInfo] = None) -> None:
        """Record the version mismatch and optional protocol error details."""
        super().__init__(
            f"Unsupported Kiana protocol version: {detail}",
            ci_exit_code=CiExitCode.USAGE_OR_CONFIG_ERROR,
            error_code="unsupported_version",
            error_info=error_info,
        )


class KianaProtocolError(KianaSdkError):
    """An unexpected message, protocol state, or response prevented the operation."""
    def __init__(
        self,
        message: str,
        *,
        error_info: Optional[ErrorInfo] = None,
        stderr: Optional[str] = None,
    ) -> None:
        """Record the protocol failure and optional structured error or stderr context."""
        super().__init__(
            f"Kiana protocol error: {message}",
            ci_exit_code=CiExitCode.USAGE_OR_CONFIG_ERROR,
            error_info=error_info,
            stderr=stderr,
        )


class KianaProcessExitError(KianaSdkError):
    """The Kiana subprocess exited with no more specific failure classification."""
    def __init__(self, exit_code: Optional[int], stderr: str) -> None:
        """Record the raw process exit status and captured stderr."""
        super().__init__(
            f"Kiana exited with code {exit_code}. Stderr: {stderr}",
            ci_exit_code=to_ci_exit_code(exit_code),
            stderr=stderr,
        )
        self.exit_code = exit_code


class KianaTimeoutError(KianaSdkError):
    """An SDK operation exceeded its deadline."""
    def __init__(self, message: str = "Kiana operation timed out") -> None:
        """Create a timeout error with the supplied or default message."""
        super().__init__(
            message,
            ci_exit_code=CiExitCode.BUDGET_OR_TIMEOUT_EXCEEDED,
            error_code="timeout",
        )


class KianaCancelledError(KianaSdkError):
    """An SDK operation was stopped or interrupted."""
    def __init__(self, message: str = "Kiana operation was cancelled") -> None:
        """Create a cancellation error with the supplied or default message."""
        super().__init__(
            message,
            ci_exit_code=CiExitCode.INTERRUPTED,
            error_code="cancelled",
        )


class KianaTurnFailedError(KianaSdkError):
    """A terminal result reported a failure with no more specific classification."""
    def __init__(self, result: ResultObject) -> None:
        """Keep the full failed result and derive its classification and message."""
        detail = result.result.strip() or f"turn finished with subtype {result.subtype}"
        super().__init__(
            f"Kiana turn failed ({result.subtype}): {detail}",
            ci_exit_code=infer_result_ci_exit_code(result),
            error_code=result.error_code,
        )
        self.result = result


def _looks_like_auth_failure(text: str) -> bool:
    lower = text.lower()
    return any(
        needle in lower
        for needle in (
            "no models available",
            "authentication failed",
            "invalid api key",
            "missing api key",
            "api key is required",
            "unauthorized",
        )
    )


def _detect_provider_hint(text: str) -> Optional[str]:
    lower = text.lower()
    for provider in ("anthropic", "openai", "google", "gemini", "openrouter"):
        if provider in lower:
            return provider
    return None


def _format_headless_auth_detail(raw: str) -> str:
    base = raw.strip() or "Missing or invalid provider credentials"
    if "/login" in base:
        return (
            f"{base} (Headless fix: set ANTHROPIC_API_KEY / OPENAI_API_KEY / GEMINI_API_KEY, "
            "or pass credentials via KianaOptions(env={...}).)"
        )
    return base


def infer_result_ci_exit_code(result: ResultObject) -> Optional[CiExitCode]:
    """Infer a headless CI exit code from a result, or return None if unclassified."""
    if result.exit_code is not None:
        mapped = to_ci_exit_code(result.exit_code)
        if mapped is not None:
            return mapped
    code_map = {
        "invalid_request": CiExitCode.USAGE_OR_CONFIG_ERROR,
        "unsupported_version": CiExitCode.USAGE_OR_CONFIG_ERROR,
        "line_too_long": CiExitCode.USAGE_OR_CONFIG_ERROR,
        "authentication_failed": CiExitCode.AUTH_ERROR,
        "permission_denied": CiExitCode.PERMISSION_DENIED,
        "billing_exhausted": CiExitCode.BUDGET_OR_TIMEOUT_EXCEEDED,
        "rate_limited": CiExitCode.BUDGET_OR_TIMEOUT_EXCEEDED,
        "context_limit_exceeded": CiExitCode.BUDGET_OR_TIMEOUT_EXCEEDED,
        "timeout": CiExitCode.BUDGET_OR_TIMEOUT_EXCEEDED,
        "cancelled": CiExitCode.INTERRUPTED,
    }
    if result.error_code and result.error_code in code_map:
        return code_map[result.error_code]
    category_map = {
        "usage_or_config_error": CiExitCode.USAGE_OR_CONFIG_ERROR,
        "auth_error": CiExitCode.AUTH_ERROR,
        "permission_denied": CiExitCode.PERMISSION_DENIED,
        "budget_or_timeout_exceeded": CiExitCode.BUDGET_OR_TIMEOUT_EXCEEDED,
        "interrupted": CiExitCode.INTERRUPTED,
    }
    if result.error_category and result.error_category in category_map:
        return category_map[result.error_category]
    if result.stop_reason == "aborted":
        return CiExitCode.INTERRUPTED
    if result.subtype in ("error_budget", "error_max_structured_output_retries") or (
        result.stop_reason in ("turnCapped", "tokenCapped", "costCapped", "timeCapped")
    ):
        return CiExitCode.BUDGET_OR_TIMEOUT_EXCEEDED
    if not result.is_error and result.subtype == "success":
        return CiExitCode.SUCCESS
    return None


def classify_exit_error(exit_code: Optional[int], stderr: str) -> KianaSdkError:
    """Map an unsuccessful subprocess exit and stderr tail to an SDK exception."""
    if exit_code == CiExitCode.AUTH_ERROR or _looks_like_auth_failure(stderr):
        return KianaAuthError(
            _format_headless_auth_detail(stderr),
            provider=_detect_provider_hint(stderr),
            stderr=stderr,
        )
    if exit_code == CiExitCode.PERMISSION_DENIED:
        return KianaPermissionError(
            stderr.strip() or "Permission or sandbox policy blocked the operation",
            stderr=stderr,
        )
    if exit_code == CiExitCode.BUDGET_OR_TIMEOUT_EXCEEDED:
        return KianaBudgetError(
            stderr.strip() or "Budget, turn, or time limit exceeded",
            stderr=stderr,
        )
    if exit_code == CiExitCode.INTERRUPTED:
        return KianaCancelledError()
    if exit_code == CiExitCode.USAGE_OR_CONFIG_ERROR:
        return KianaConfigError(
            "cli",
            stderr.strip() or "Kiana rejected CLI arguments or configuration",
        )
    return KianaProcessExitError(exit_code, stderr)


def classify_error_info(info: ErrorInfo) -> KianaSdkError:
    """Map a protocol error payload to the corresponding SDK exception."""
    if info.code == "authentication_failed":
        return KianaAuthError(
            _format_headless_auth_detail(info.message),
            provider=_detect_provider_hint(info.message),
            error_info=info,
        )
    if info.code == "permission_denied":
        return KianaPermissionError(info.message, error_info=info)
    if info.code in ("billing_exhausted", "rate_limited", "context_limit_exceeded"):
        return KianaBudgetError(info.message, error_info=info)
    if info.code == "timeout":
        return KianaTimeoutError(info.message)
    if info.code == "cancelled":
        return KianaCancelledError(info.message)
    if info.code == "unsupported_version":
        return KianaUnsupportedProtocolError(info.message, error_info=info)
    return KianaProtocolError(info.message, error_info=info)


def classify_result_error(result: ResultObject) -> KianaSdkError:
    """Map a failed turn result to the corresponding SDK exception."""
    exit_code = infer_result_ci_exit_code(result)
    detail = result.result.strip() or f"turn finished with subtype {result.subtype}"

    if (
        result.error_code == "authentication_failed"
        or result.error_category == "auth_error"
        or exit_code == CiExitCode.AUTH_ERROR
        or _looks_like_auth_failure(result.result)
    ):
        return KianaAuthError(
            _format_headless_auth_detail(detail),
            provider=_detect_provider_hint(detail),
        )
    if (
        result.error_code == "permission_denied"
        or result.error_category == "permission_denied"
        or exit_code == CiExitCode.PERMISSION_DENIED
        or result.permission_denials
    ):
        denial_detail = result.result.strip() or "; ".join(
            f"{d.tool_name}: {d.reason}" for d in result.permission_denials
        )
        return KianaPermissionError(
            denial_detail or detail, denials=result.permission_denials
        )
    if (
        result.error_code
        in ("billing_exhausted", "rate_limited", "context_limit_exceeded", "timeout")
        or result.error_category == "budget_or_timeout_exceeded"
        or exit_code == CiExitCode.BUDGET_OR_TIMEOUT_EXCEEDED
        or result.subtype == "error_budget"
        or result.budget is not None
    ):
        return KianaBudgetError(
            detail, budget=result.budget, stop_reason=result.stop_reason
        )
    if (
        result.error_code == "cancelled"
        or result.error_category == "interrupted"
        or exit_code == CiExitCode.INTERRUPTED
        or result.stop_reason == "aborted"
    ):
        return KianaCancelledError(detail)
    if result.error_code == "unsupported_version":
        return KianaUnsupportedProtocolError(detail)
    if (
        result.error_category == "usage_or_config_error"
        or exit_code == CiExitCode.USAGE_OR_CONFIG_ERROR
    ):
        return KianaConfigError("request", detail)
    return KianaTurnFailedError(result)


def assert_result_ok(result: ResultObject) -> ResultObject:
    """Return a successful terminal result or raise its classified SDK exception."""
    if result.is_error or result.subtype != "success" or result.stop_reason == "pending":
        raise classify_result_error(result)
    return result
