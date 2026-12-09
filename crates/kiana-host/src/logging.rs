//! Redacted stderr and optional bounded, asynchronous file logging.

use std::backtrace::Backtrace;
use std::fs::File;
use std::io::{self, Write};
use std::panic::PanicHookInfo;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use kiana_config::logging::{LogLevel, RollingLog, format_entry, timestamp_now};
use kiana_session_core::work_protocol::sanitize::sanitize_text;
use tokio::sync::mpsc;

const FILE_BYTES: u64 = 8 * 1024 * 1024;
const FILE_COUNT: usize = 3;
const QUEUE_SIZE: usize = 128;
const MAX_RECORD_BYTES: usize = 4096;

/// Redacts diagnostic messages before writing to stderr and an optional bounded file queue.
pub struct Diagnostics {
    secrets: Vec<String>,
    stderr: Mutex<File>,
    log: OnceLock<mpsc::Sender<LogRecord>>,
}

enum LogRecord {
    Line(String),
    Flush(tokio::sync::oneshot::Sender<()>),
}

impl Diagnostics {
    /// Keep the supplied stderr descriptor even if the host later redirects fd 2.
    pub fn new(stderr: File, token: Option<&str>) -> Arc<Self> {
        let mut secrets: Vec<_> = ["HOME", "USERPROFILE", crate::cli::DEFAULT_TOKEN_ENV]
            .into_iter()
            .filter_map(|name| std::env::var(name).ok())
            .collect();
        if let Some(home) = std::env::home_dir() {
            if let Ok(canonical) = home.canonicalize() {
                secrets.push(canonical.to_string_lossy().into_owned());
            }
            secrets.push(home.to_string_lossy().into_owned());
        }
        secrets.extend(token.map(str::to_owned));
        secrets.retain(|secret| !secret.is_empty() && secret != "/");
        Arc::new(Self {
            secrets,
            stderr: Mutex::new(stderr),
            log: OnceLock::new(),
        })
    }

    /// Installs a process-wide panic hook that records redacted messages, source locations, and backtraces.
    pub fn install_panic_hook(self: &Arc<Self>) {
        let diagnostics = Arc::clone(self);
        std::panic::set_hook(Box::new(move |panic| diagnostics.record_panic(panic)));
    }

    fn record_panic(&self, panic: &PanicHookInfo<'_>) {
        let message = panic
            .payload()
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.payload().downcast_ref::<&str>().copied())
            .unwrap_or("non-string panic");
        let thread = std::thread::current();
        let thread = self.redact(thread.name().unwrap_or("<unnamed>"));
        let location = panic.location().map_or_else(
            || "<unknown>".to_owned(),
            |location| {
                let file = self.redact(location.file());
                format!(
                    "{}:{}:{}",
                    bounded(source_basename(&file), 256),
                    location.line(),
                    location.column()
                )
            },
        );
        let message = self.redact(message);
        // Short backtrace formatting omits instruction addresses. Trim source paths before logging.
        let stack = self.format_stack(&Backtrace::force_capture().to_string());
        self.write_record(
            LogLevel::Error,
            &format!(
                "panic: thread={} location={location} message={} backtrace={stack}",
                bounded(&thread, 128),
                bounded(&message, 1024),
            ),
            true,
        );
    }

    /// Starts a rolling-log writer in a background thread. Open and write failures go to stderr.
    pub fn start_file_log(self: &Arc<Self>, path: PathBuf) -> io::Result<()> {
        let (sender, mut receiver) = mpsc::channel(QUEUE_SIZE);
        let diagnostics = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("host-log".into())
            .spawn(move || {
                let mut log = match RollingLog::open(path, FILE_BYTES, FILE_COUNT) {
                    Ok(log) => log,
                    Err(error) => {
                        if let Some(diagnostics) = diagnostics.upgrade() {
                            diagnostics.stderr_line(
                                LogLevel::Error,
                                &format!("cannot open host log: {error}"),
                            );
                        }
                        return;
                    }
                };
                while let Some(record) = receiver.blocking_recv() {
                    match record {
                        LogRecord::Line(line) => {
                            if let Err(error) = log.write_line(&line) {
                                if let Some(diagnostics) = diagnostics.upgrade() {
                                    diagnostics.stderr_line(
                                        LogLevel::Error,
                                        &format!("cannot write host log: {error}"),
                                    );
                                }
                                return;
                            }
                        }
                        LogRecord::Flush(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            })?;
        self.log
            .set(sender)
            .map_err(|_| io::Error::other("host log already started"))
    }

    /// Writes an informational diagnostic with the same redaction and queue limits as other log levels.
    pub fn write(&self, message: &str) {
        self.write_level(LogLevel::Info, message);
    }

    /// Writes a leveled diagnostic to stderr and tries to enqueue a copy for the file log.
    pub fn write_level(&self, level: LogLevel, message: &str) {
        self.write_record(level, &self.redact(message), true);
    }

    fn stderr_line(&self, level: LogLevel, message: &str) {
        self.write_record(level, &self.redact(message), false);
    }

    fn write_record(&self, level: LogLevel, message: &str, enqueue: bool) {
        let mut stderr = self
            .stderr
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let line = format_entry(
            &timestamp_now(),
            level,
            &format!("pid={}", std::process::id()),
            bounded(message, MAX_RECORD_BYTES),
        );
        let _ = writeln!(stderr, "{line}");
        let _ = stderr.flush();
        if enqueue && let Some(log) = self.log.get() {
            let _ = log.try_send(LogRecord::Line(line));
        }
    }

    fn redact(&self, message: &str) -> String {
        let secrets: Vec<_> = self.secrets.iter().map(String::as_str).collect();
        let mut message = message.to_owned();
        for secret in secrets
            .iter()
            .filter(|secret| secret.chars().any(char::is_control))
        {
            message = message.replace(secret, "[redacted]");
        }
        let clean = sanitize_text(&message, &secrets);
        // The display sanitizer allows short sk- words. Diagnostics redact those too.
        let short_keys: Vec<_> = clean
            .split(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-')))
            .filter(|word| word.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("sk-")))
            .collect();
        sanitize_text(&clean, &short_keys)
    }

    fn format_stack(&self, stack: &str) -> String {
        stack
            .lines()
            .map(|line| {
                let line = line.trim_start();
                line.strip_prefix("at ").map_or_else(
                    || self.redact(line),
                    |source| format!("at {}", source_basename(&self.redact(source))),
                )
            })
            .collect::<Vec<_>>()
            .join(" | ")
    }

    /// Waits until the writer flushes earlier queued messages or the time budget expires.
    pub async fn flush(&self, budget: Duration) {
        let Some(log) = self.log.get() else {
            return;
        };
        let (done, flushed) = tokio::sync::oneshot::channel();
        if tokio::time::timeout(budget, async {
            if log.send(LogRecord::Flush(done)).await.is_ok() {
                let _ = flushed.await;
            }
        })
        .await
        .is_err()
        {
            self.stderr_line(
                LogLevel::Warn,
                "host log flush timed out; pending records discarded",
            );
        }
    }
}

fn bounded(text: &str, limit: usize) -> &str {
    &text[..text.floor_char_boundary(limit)]
}

fn source_basename(source: &str) -> &str {
    source.rsplit(['/', '\\']).next().unwrap_or(source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_writes_keep_prefixed_records_intact() {
        let output = tempfile::NamedTempFile::new().unwrap();
        let diagnostics = Diagnostics::new(output.reopen().unwrap(), None);
        let payload = "x".repeat(4000);
        let threads: Vec<_> = (0..4)
            .map(|worker| {
                let diagnostics = Arc::clone(&diagnostics);
                let payload = payload.clone();
                std::thread::spawn(move || {
                    for record in 0..16 {
                        diagnostics.write(&format!("{worker}-{record} {payload}"));
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }

        let output = std::fs::read_to_string(output.path()).unwrap();
        let prefix = format!("INFO  pid={}: ", std::process::id());
        let mut observed = std::collections::HashSet::new();
        for line in output.lines() {
            let (timestamp, record) = line.split_once(' ').unwrap();
            assert_eq!(timestamp.len(), 24);
            assert_eq!(&timestamp[10..11], "T");
            assert!(timestamp.ends_with('Z'));
            let (id, message) = record
                .strip_prefix(&prefix)
                .unwrap()
                .split_once(' ')
                .unwrap();
            assert_eq!(message, payload);
            assert!(observed.insert(id));
        }
        assert_eq!(observed.len(), 64);
    }

    #[test]
    fn panic_hook_records_thread_location_and_redacted_stack() {
        const LOG: &str = "__KIANA_HOST_TEST_PANIC_LOG";
        const TOKEN: &str = "host-panic-token-value";
        if let Some(path) = std::env::var_os(LOG) {
            let diagnostics = Diagnostics::new(File::create(path).unwrap(), Some(TOKEN));
            diagnostics.install_panic_hook();
            let result = std::thread::Builder::new()
                .name("named-host-thread".into())
                .spawn(|| panic!("private test panic {TOKEN} sk-demo"))
                .unwrap()
                .join();
            assert!(result.is_err());
            return;
        }

        let output = tempfile::NamedTempFile::new().unwrap();
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "logging::tests::panic_hook_records_thread_location_and_redacted_stack",
                "--quiet",
            ])
            .env(LOG, output.path())
            .output()
            .unwrap();
        assert!(run.status.success(), "{run:?}");
        let record = std::fs::read_to_string(output.path()).unwrap();
        assert_eq!(record.lines().count(), 1);
        assert!(record.contains("ERROR pid="));
        assert!(record.contains("thread=named-host-thread location=logging.rs:"));
        assert!(record.contains("private test panic [redacted] [redacted]"));
        assert!(record.contains("backtrace=0:"));
        assert!(!record.contains(TOKEN));
        assert!(!record.contains("sk-demo"));
    }

    #[test]
    fn stack_source_locations_keep_only_file_names() {
        let output = tempfile::tempfile().unwrap();
        let diagnostics = Diagnostics::new(output, Some("private/unix/secret-token"));
        let stack = r"0: host::test
            at /private/unix/host.rs:10:2
            at C:\private\windows\host.rs:12
            at /private/unix/secret-token.rs:14";
        assert_eq!(
            diagnostics.format_stack(stack),
            "0: host::test | at host.rs:10:2 | at host.rs:12 | at [redacted].rs:14"
        );
    }
}
