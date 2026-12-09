//! Limits enforced by the host before any script options reach the sandbox.

use std::sync::atomic::{AtomicUsize, Ordering};

use kiana_ai::types::JsonValue;
use kiana_codemode::{
    CODEMODE_OPTIONS_PREFIX, CodemodeSourceError, CodemodeSourceOptions, ParsedCodemodeSource,
    parse_codemode_source,
};
use kiana_json::js_string::js_trim;
use tokio::sync::{Semaphore, SemaphorePermit};
use tokio_util::sync::CancellationToken;

const MAX_TIMEOUT_MS: u32 = 300_000;
const DEFAULT_MAX_OUTPUT_TOKENS: u32 = 10_000;
const MAX_OUTPUT_TOKENS_CAP: u32 = 25_000;
const MAX_NESTED_CALLS: usize = 128;
const MAX_CONCURRENT_NESTED_CALLS: usize = 8;

pub(super) const MAX_OUTPUT_BYTES: usize = 256 * 1024;
pub(super) const MAX_OUTPUT_LINES: usize = 4_000;

pub(super) struct ScriptLimits {
    pub(super) timeout_ms: f64,
    pub(super) max_output_tokens: f64,
}

impl ScriptLimits {
    pub(super) fn from_options(options: CodemodeSourceOptions) -> Self {
        Self::with_caps(
            options,
            host_cap("KIANA_CODEMODE_MAX_TIMEOUT_MS", MAX_TIMEOUT_MS),
            host_cap("KIANA_CODEMODE_MAX_OUTPUT_TOKENS", MAX_OUTPUT_TOKENS_CAP),
        )
    }

    fn with_caps(options: CodemodeSourceOptions, timeout_cap: u32, token_cap: u32) -> Self {
        let timeout_cap = f64::from(timeout_cap);
        Self {
            timeout_ms: options.timeout_ms.unwrap_or(timeout_cap).min(timeout_cap),
            max_output_tokens: options
                .max_output_tokens
                .unwrap_or(f64::from(DEFAULT_MAX_OUTPUT_TOKENS))
                .min(f64::from(token_cap)),
        }
    }
}

fn host_cap(name: &str, hard_cap: u32) -> u32 {
    parse_host_cap(std::env::var(name).ok().as_deref(), hard_cap)
}

fn parse_host_cap(value: Option<&str>, hard_cap: u32) -> u32 {
    value
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|value| *value > 0)
        .map_or(hard_cap, |value| value.min(hard_cap))
}

/// The shared parser validates the documented snake_case fields. The extension also accepts the
/// camelCase spellings used by the external JSON options type.
pub(super) fn parse_source(code: &str) -> Result<ParsedCodemodeSource, CodemodeSourceError> {
    let Some((first_line, body)) = code.split_once('\n') else {
        return parse_codemode_source(code);
    };
    let Some(directive) = js_trim(first_line).strip_prefix(CODEMODE_OPTIONS_PREFIX) else {
        return parse_codemode_source(code);
    };
    let Ok(JsonValue::Object(mut fields)) = kiana_json::parse(js_trim(directive)) else {
        return parse_codemode_source(code);
    };
    let mut changed = false;
    for (alias, canonical) in [
        ("timeoutMs", "timeout_ms"),
        ("maxOutputTokens", "max_output_tokens"),
    ] {
        if let Some(value) = fields.shift_remove(alias) {
            if fields.insert(canonical.to_owned(), value).is_some() {
                return Err(CodemodeSourceError::new(format!(
                    "@options cannot specify both `{alias}` and `{canonical}`"
                )));
            }
            changed = true;
        }
    }
    if changed {
        let options = kiana_json::js_object::stringify(&JsonValue::Object(fields));
        parse_codemode_source(&format!("{CODEMODE_OPTIONS_PREFIX} {options}\n{body}"))
    } else {
        parse_codemode_source(code)
    }
}

/// Counts attempts before queueing so the number of waiting tool calls is also bounded.
pub(super) struct NestedToolBudget {
    calls: AtomicUsize,
    permits: Semaphore,
}

impl NestedToolBudget {
    pub(super) fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            permits: Semaphore::new(MAX_CONCURRENT_NESTED_CALLS),
        }
    }

    pub(super) async fn acquire(
        &self,
        signal: &CancellationToken,
    ) -> Result<SemaphorePermit<'_>, String> {
        self.calls
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |calls| {
                (calls < MAX_NESTED_CALLS).then_some(calls + 1)
            })
            .map_err(|_| {
                format!("Script reached the limit of {MAX_NESTED_CALLS} nested tool calls")
            })?;
        tokio::select! {
            biased;
            _ = signal.cancelled() => Err("Script stopped while waiting to call a tool".to_owned()),
            permit = self.permits.acquire() => permit.map_err(|error| error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::task::Poll;

    use super::*;

    #[test]
    fn clamps_large_options_using_both_accepted_spellings() {
        for (timeout, tokens) in [
            ("timeoutMs", "maxOutputTokens"),
            ("timeout_ms", "max_output_tokens"),
        ] {
            let script = format!(
                "// @options: {{\"{timeout}\":999999999,\"{tokens}\":999999999}}\nreturn 1"
            );
            let parsed = parse_source(&script).unwrap();
            assert_eq!(parsed.code, "\nreturn 1");
            let limits =
                ScriptLimits::with_caps(parsed.options, MAX_TIMEOUT_MS, MAX_OUTPUT_TOKENS_CAP);
            assert_eq!(limits.timeout_ms, 300_000.0);
            assert_eq!(limits.max_output_tokens, 25_000.0);
        }
    }

    #[test]
    fn host_can_only_tighten_the_limits_and_zero_script_tokens_remain_valid() {
        assert_eq!(parse_host_cap(Some("1000"), MAX_TIMEOUT_MS), 1_000);
        for value in [None, Some("x"), Some("0"), Some("900000")] {
            assert_eq!(parse_host_cap(value, MAX_TIMEOUT_MS), MAX_TIMEOUT_MS);
        }
        let defaults = ScriptLimits::with_caps(CodemodeSourceOptions::default(), 15, 200);
        assert_eq!(defaults.timeout_ms, 15.0);
        assert_eq!(defaults.max_output_tokens, 200.0);
        let parsed =
            parse_source("// @options: {\"timeoutMs\": 5, \"maxOutputTokens\": 0}\nreturn 1")
                .unwrap();
        let limits = ScriptLimits::with_caps(parsed.options, 15, 200);
        assert_eq!(limits.timeout_ms, 5.0);
        assert_eq!(limits.max_output_tokens, 0.0);
    }

    #[test]
    fn aliases_still_use_the_shared_parser_validation() {
        assert!(parse_source("// @options: {\"timeoutMs\":0}\nreturn 1").is_err());
        assert!(parse_source("// @options: {\"timeoutMs\":1,\"timeout_ms\":1}\nreturn 1").is_err());
        assert!(parse_source("// @options: {\"timeoutMs\":1,\"other\":2}\nreturn 1").is_err());
        assert!(parse_source("return 1\n// @options: {\"timeoutMs\":1}").is_err());
    }

    #[tokio::test]
    async fn nested_tool_concurrency_and_total_calls_are_bounded() {
        let budget = NestedToolBudget::new();
        let signal = CancellationToken::new();
        let mut in_flight = Vec::new();
        for _ in 0..8 {
            in_flight.push(budget.acquire(&signal).await.unwrap());
        }
        let waiting = budget.acquire(&signal);
        tokio::pin!(waiting);
        assert!(matches!(futures::poll!(&mut waiting), Poll::Pending));
        drop(in_flight.pop());
        assert!(waiting.await.is_ok());
        drop(in_flight);

        for _ in 9..128 {
            assert!(budget.acquire(&signal).await.is_ok());
        }
        assert_eq!(
            budget.acquire(&signal).await.unwrap_err(),
            "Script reached the limit of 128 nested tool calls"
        );
    }

    #[tokio::test]
    async fn cancelling_a_waiting_tool_call_does_not_start_it() {
        let budget = NestedToolBudget::new();
        let signal = CancellationToken::new();
        let mut in_flight = Vec::new();
        for _ in 0..8 {
            in_flight.push(budget.acquire(&signal).await.unwrap());
        }
        let waiting = budget.acquire(&signal);
        tokio::pin!(waiting);
        assert!(matches!(futures::poll!(&mut waiting), Poll::Pending));
        signal.cancel();
        drop(in_flight);
        assert_eq!(
            waiting.await.unwrap_err(),
            "Script stopped while waiting to call a tool"
        );
    }
}
