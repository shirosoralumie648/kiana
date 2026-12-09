use std::time::Duration;

use serde_json::Value;
use tokio_util::sync::CancellationToken;

const MAX_DELAY_MS: f64 = 30_000.0;

pub(super) async fn wait(
    args: Option<&Value>,
    remaining: Option<Duration>,
    signal: &CancellationToken,
) -> Result<Value, String> {
    let delay_ms = args
        .and_then(Value::as_str)
        .and_then(|json| kiana_json::js_parse::parse(json).ok())
        .and_then(|value| value.as_f64())
        .filter(|ms| (0.0..=MAX_DELAY_MS).contains(ms))
        .ok_or_else(|| {
            format!("sleep() requires a delay between 0 and {MAX_DELAY_MS} milliseconds.")
        })?;
    let delay = Duration::from_secs_f64(delay_ms / 1000.0);
    if remaining.is_some_and(|remaining| delay >= remaining) {
        return Err("sleep() exceeds the remaining script time.".to_owned());
    }
    tokio::select! {
        biased;
        () = signal.cancelled() => Err("sleep() was cancelled.".to_owned()),
        () = tokio::time::sleep(delay) => Ok(Value::Null),
    }
}
