//! Shared process tracing subscriber and optional rolling-log writer bridge.
//!
//! Code logs through `tracing` macros only. This subscriber accepts Kiana's own
//! targets and hands each event to an installed [`LogWriter`] (the rolling
//! `kiana.log` file). It never writes to stderr unless `RUST_LOG` explicitly
//! selects a level, so terminal UIs and protocol stdout stay clean.
//!
//! Third-party targets are rejected before formatting, and the writer applies
//! the existing metadata-only privacy rules. `KIANA_LOG` controls the file
//! writer level through `kiana-config`; it is not a stderr switch.

use std::fmt::{self, Write as _};
use std::io::Write as _;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Once, RwLock};

use tracing::field::{Field, Visit};
use tracing::level_filters::LevelFilter;
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber};

/// Stable bare targets emitted by Kiana modules that predate module-path targets.
const BARE_TARGETS: &[&str] = &[
    "kiana",
    "settings",
    "keybindings",
    "session_bridge",
    "permission_audit",
    "provenance",
    "fleet",
    "mcp",
    "memory",
];

/// Destination for accepted Kiana tracing events, such as the rolling log file.
///
/// `write` is called synchronously on the logging thread without holding the
/// subscriber's writer lock. Implementations must not panic and must follow the
/// metadata-only privacy rules.
pub trait LogWriter: Send + Sync {
    fn write(&self, level: Level, target: &str, message: &str);
}

static FILE_LEVEL: AtomicU8 = AtomicU8::new(0);
static STDERR_LEVEL: AtomicU8 = AtomicU8::new(0);
static WRITER: RwLock<Option<Arc<dyn LogWriter>>> = RwLock::new(None);
static INSTALL: Once = Once::new();
static NEXT_SPAN_ID: AtomicU64 = AtomicU64::new(1);

/// Enables the stderr mirror only when `RUST_LOG` explicitly names a level.
///
/// `KIANA_LOG` is intentionally ignored here: it selects the `kiana.log` level
/// in `kiana-config`. Invalid or missing `RUST_LOG` keeps stderr disabled.
pub fn init_stderr_tracing() {
    let level = std::env::var("RUST_LOG")
        .ok()
        .and_then(|value| value.trim().parse::<LevelFilter>().ok())
        .unwrap_or(LevelFilter::OFF);
    STDERR_LEVEL.store(filter_rank(level), Ordering::Release);
    ensure_subscriber();
}

/// Installs the shared global subscriber once. Safe to call before any writer
/// is registered; events are dropped until a writer and level are installed.
pub fn ensure_subscriber() {
    INSTALL.call_once(|| {
        let _ = tracing::subscriber::set_global_default(SharedSubscriber);
    });
}

/// Installs or removes the rolling-log writer and its accepted file level.
///
/// The writer is stored behind a read-write lock and cloned before `write`, so
/// replacing it cannot block event emission or re-enter the caller's locks.
pub fn set_log_writer(writer: Option<Arc<dyn LogWriter>>, level: LevelFilter) {
    ensure_subscriber();
    FILE_LEVEL.store(filter_rank(level), Ordering::Release);
    let previous = {
        let mut slot = WRITER
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::replace(&mut *slot, writer)
    };
    drop(previous);
}

/// Emits one already-formatted event through the shared writer/stderr routing.
///
/// This is used by the thin `kiana_config::logging::log` compatibility wrapper;
/// new call sites should use `tracing` macros directly.
pub fn emit(level: Level, target: &str, message: &str) {
    if !is_kiana_target(target) {
        return;
    }
    let rank = level_rank(level);
    let file_enabled = rank <= FILE_LEVEL.load(Ordering::Acquire);
    let stderr_enabled = rank <= STDERR_LEVEL.load(Ordering::Acquire);
    if !file_enabled && !stderr_enabled {
        return;
    }
    if file_enabled {
        let writer = {
            let slot = WRITER
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            slot.clone()
        };
        if let Some(writer) = writer {
            writer.write(level, target, message);
        }
    }
    if stderr_enabled {
        let _ = writeln!(
            std::io::stderr().lock(),
            "{} {} {}",
            level.as_str(),
            target,
            message
        );
    }
}

/// Whether `target` belongs to Kiana rather than a third-party dependency.
pub fn is_kiana_target(target: &str) -> bool {
    target.starts_with("kiana::") || target.starts_with("kiana_") || BARE_TARGETS.contains(&target)
}

struct SharedSubscriber;

impl Subscriber for SharedSubscriber {
    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        if is_kiana_target(metadata.target()) {
            // Level can change after init (tests, embedded hosts), so evaluate
            // enabled() for Kiana callsites instead of caching a decision.
            Interest::sometimes()
        } else {
            Interest::never()
        }
    }

    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        if !is_kiana_target(metadata.target()) {
            return false;
        }
        let rank = level_rank(*metadata.level());
        rank <= FILE_LEVEL.load(Ordering::Acquire) || rank <= STDERR_LEVEL.load(Ordering::Acquire)
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        // Let enabled() decide dynamically; a static hint would prevent a later
        // init_with_level from enabling levels above the initial value.
        None
    }

    fn new_span(&self, _attributes: &Attributes<'_>) -> Id {
        Id::from_u64(NEXT_SPAN_ID.fetch_add(1, Ordering::Relaxed))
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let metadata = event.metadata();
        if !is_kiana_target(metadata.target()) {
            return;
        }
        let mut message = EventMessage::default();
        event.record(&mut message);
        emit(*metadata.level(), metadata.target(), &message.finish());
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

#[derive(Default)]
struct EventMessage {
    message: Option<String>,
    fields: String,
}

impl EventMessage {
    fn finish(self) -> String {
        match self.message {
            Some(message) if self.fields.is_empty() => message,
            Some(message) => format!("{message}{}", self.fields),
            None => self.fields.trim_start().to_owned(),
        }
    }
}

impl Visit for EventMessage {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            let mut message = String::new();
            let _ = write!(message, "{value:?}");
            self.message = Some(message);
        } else {
            let _ = write!(self.fields, " {}={value:?}", field.name());
        }
    }
}

fn level_rank(level: Level) -> u8 {
    if level == Level::ERROR {
        1
    } else if level == Level::WARN {
        2
    } else if level == Level::INFO {
        3
    } else if level == Level::DEBUG {
        4
    } else {
        5
    }
}

fn filter_rank(filter: LevelFilter) -> u8 {
    filter.into_level().map_or(0, level_rank)
}
