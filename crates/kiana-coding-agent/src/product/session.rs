//! Observe typed lifecycle boundaries only. Never serialize a session event.
use super::queue;
use kiana_agent_core::AgentMessage;
use kiana_ai::types::{Message, StopReason};
use kiana_session::agent_session::{
    AgentSession, AgentSessionEvent as Signal, AgentSessionUnsubscribe,
};
use kiana_telemetry::product_events::{Category, Command, ProductEvent as Event};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Default)]
struct Stats {
    start: Option<Instant>,
    turn: Option<Instant>,
    turns: u32,
    tools: u32,
    success: bool,
    provider: Option<Event>,
}

fn millis(start: Instant) -> u32 {
    u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX)
}

fn classify(reason: Option<&str>) -> Category {
    let text = reason.unwrap_or_default().to_ascii_lowercase();
    for (kind, hints) in [
        (Category::Auth, ["401", "unauthorized", "api key"]),
        (Category::Timeout, ["timeout", "timed out", "deadline"]),
        (Category::Quota, ["429", "quota", "rate limit"]),
        (Category::Permission, ["403", "forbidden", "permission"]),
        (Category::Network, ["network", "connect", "dns"]),
    ] {
        if hints.iter().any(|hint| text.contains(hint)) {
            return kind;
        }
    }
    Category::Model
}

impl Stats {
    fn signal(&mut self, signal: &Signal, dir: &Path) {
        // Token deltas are deliberately not observed, including for long streams.
        if !matches!(
            signal,
            Signal::AgentStart
                | Signal::AgentSettled { .. }
                | Signal::MessageEnd { .. }
                | Signal::ToolExecutionStart { .. }
                | Signal::ToolExecutionEnd { is_error: true, .. }
        ) {
            return;
        }
        if !queue::permitted(dir) {
            *self = Self::default();
            return;
        }
        match signal {
            Signal::AgentStart => {
                let now = Instant::now();
                self.start.get_or_insert(now);
                self.turn.get_or_insert(now);
                self.success = false;
            }
            _ if self.turn.is_none() => {}
            Signal::ToolExecutionStart { .. } => self.tools = self.tools.saturating_add(1),
            Signal::ToolExecutionEnd { is_error: true, .. } => {
                queue::record(
                    dir,
                    vec![Event::Error {
                        category: Category::Tool,
                    }],
                );
            }
            Signal::MessageEnd {
                message: AgentMessage::Standard(Message::Assistant(message)),
            } => {
                self.provider = Some(Event::channel(&message.provider, &message.api));
                match message.stop_reason {
                    StopReason::Stop | StopReason::Length => self.success = true,
                    StopReason::Error => queue::record(
                        dir,
                        vec![Event::Error {
                            category: classify(message.error_message.as_deref()),
                        }],
                    ),
                    _ => {}
                }
            }
            Signal::AgentSettled { aborted } => {
                let Some(turn) = self.turn.take() else { return };
                self.turns = self.turns.saturating_add(1);
                let mut events = vec![Event::Command {
                    command: Command::Chat,
                    count: 1,
                }];
                events.extend(self.provider.take());
                if self.success && !aborted {
                    events.push(Event::FirstTurn {
                        duration_ms: millis(turn),
                    });
                }
                if self.tools > 0 {
                    events.push(Event::Tool {
                        count: std::mem::take(&mut self.tools),
                    });
                }
                queue::record(dir, events);
            }
            _ => {}
        }
    }
}

pub(crate) struct Observer {
    dir: PathBuf,
    stats: Arc<Mutex<Stats>>,
    unsubscribe: AgentSessionUnsubscribe,
}

pub(crate) fn observe(session: &AgentSession) -> Observer {
    let dir = session.settings_manager().agent_dir();
    let stats = Arc::new(Mutex::new(Stats::default()));
    let state = stats.clone();
    let path = dir.clone();
    let unsubscribe = session.subscribe(Arc::new(move |signal| {
        if let Ok(mut current) = state.lock() {
            current.signal(signal, &path);
        }
    }));
    Observer {
        dir,
        stats,
        unsubscribe,
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        (self.unsubscribe)();
        if let Ok(stats) = self.stats.lock()
            && let Some(start) = stats.start
        {
            queue::record(
                &self.dir,
                vec![Event::Session {
                    duration_ms: millis(start),
                    turns: stats.turns,
                }],
            );
        }
    }
}
