use std::time::{Duration, Instant};

const EMPTY_CLOSE_AFTER: Duration = Duration::from_millis(500);
const DEFAULT_IDLE_CLOSE_AFTER: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Idle {
    Empty,
    Completed,
}

pub(super) struct DetachedExpiry {
    idle_timeout: Duration,
    since: Option<(Idle, Instant)>,
}

impl DetachedExpiry {
    pub(super) fn from_env() -> Self {
        Self::new(
            std::env::var("KIANA_TERMINAL_IDLE_TIMEOUT_SECS")
                .ok()
                .as_deref(),
        )
    }

    fn new(value: Option<&str>) -> Self {
        Self {
            idle_timeout: value
                .and_then(|value| value.trim().parse::<u64>().ok())
                .map(Duration::from_secs)
                .unwrap_or(DEFAULT_IDLE_CLOSE_AFTER),
            since: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.since = None;
    }

    pub(super) fn expired(&mut self, status: &str, now: Instant) -> bool {
        let (idle, timeout) = match status {
            "idle" => (Idle::Empty, EMPTY_CLOSE_AFTER),
            "done" => (Idle::Completed, self.idle_timeout),
            // Unknown state, drafts, active tasks and pending decisions must
            // survive the disconnect. A completed task gets a new idle period.
            _ => {
                self.reset();
                return false;
            }
        };
        if self.since.is_none_or(|(previous, _)| previous != idle) {
            self.since = Some((idle, now));
        }
        self.since
            .is_some_and(|(_, since)| now.duration_since(since) >= timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_gets_the_full_idle_period_after_finishing() {
        let mut expiry = DetachedExpiry::new(Some(" 2 "));
        let start = Instant::now();
        assert!(!expiry.expired("starting", start));
        assert!(!expiry.expired("starting", start + Duration::from_secs(10)));
        assert!(!expiry.expired("idle", start + Duration::from_secs(11)));
        assert!(!expiry.expired("working", start + Duration::from_secs(20)));
        assert!(!expiry.expired("waiting", start + Duration::from_secs(40)));
        let finished = start + Duration::from_secs(60);
        assert!(!expiry.expired("done", finished));
        assert!(!expiry.expired("done", finished + Duration::from_secs(1)));
        assert!(expiry.expired("done", finished + Duration::from_secs(2)));
    }

    #[test]
    fn drafts_survive_and_reattach_restarts_the_empty_grace_period() {
        let mut expiry = DetachedExpiry::new(Some("0"));
        let start = Instant::now();
        assert!(!expiry.expired("draft", start));
        let now = start + Duration::from_secs(3600);
        assert!(!expiry.expired("draft", now));
        assert!(!expiry.expired("idle", now));
        expiry.reset();
        let reclosed = now + Duration::from_secs(1);
        assert!(!expiry.expired("idle", reclosed));
        assert!(expiry.expired("idle", reclosed + EMPTY_CLOSE_AFTER));
    }

    #[test]
    fn invalid_idle_timeout_falls_back_to_thirty_minutes() {
        assert_eq!(
            DetachedExpiry::new(None).idle_timeout,
            DEFAULT_IDLE_CLOSE_AFTER
        );
        assert_eq!(
            DetachedExpiry::new(Some("-1")).idle_timeout,
            DEFAULT_IDLE_CLOSE_AFTER
        );
    }
}
