//! Redacted stderr and optional bounded, asynchronous file logging.

use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use kiana_config::logging::RollingLog;
use kiana_session_core::work_protocol::sanitize::sanitize_text;
use tokio::sync::mpsc;

const FILE_BYTES: u64 = 8 * 1024 * 1024;
const FILE_COUNT: usize = 3;
const QUEUE_SIZE: usize = 128;
const MAX_RECORD_BYTES: usize = 4096;

pub struct Diagnostics {
    secrets: Vec<String>,
    stderr: std::fs::File,
    log: OnceLock<mpsc::Sender<LogRecord>>,
}

enum LogRecord {
    Line(String),
    Flush(tokio::sync::oneshot::Sender<()>),
}

impl Diagnostics {
    /// Keep the supplied stderr descriptor even if the host later redirects fd 2.
    pub fn new(stderr: std::fs::File, token: Option<&str>) -> Arc<Self> {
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
            stderr,
            log: OnceLock::new(),
        })
    }

    pub fn install_panic_hook(self: &Arc<Self>) {
        let diagnostics = Arc::clone(self);
        std::panic::set_hook(Box::new(move |panic| {
            let message = panic
                .payload()
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.payload().downcast_ref::<&str>().copied())
                .unwrap_or("non-string panic");
            diagnostics.write(&format!("panic: {message}"));
        }));
    }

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
                            diagnostics.stderr_line(&format!("cannot open host log: {error}"));
                        }
                        return;
                    }
                };
                while let Some(record) = receiver.blocking_recv() {
                    match record {
                        LogRecord::Line(line) => {
                            if let Err(error) = log.write_line(&line) {
                                if let Some(diagnostics) = diagnostics.upgrade() {
                                    diagnostics
                                        .stderr_line(&format!("cannot write host log: {error}"));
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

    pub fn write(&self, message: &str) {
        let line = self.redact(message);
        self.write_clean_line(&line);
        if let Some(log) = self.log.get() {
            let _ = log.try_send(LogRecord::Line(line));
        }
    }

    fn stderr_line(&self, message: &str) {
        self.write_clean_line(&self.redact(message));
    }

    fn write_clean_line(&self, line: &str) {
        let mut record = line.to_owned();
        record.push('\n');
        let stderr = &mut &self.stderr;
        let _ = stderr.write_all(record.as_bytes());
        let _ = stderr.flush();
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
        let mut line = sanitize_text(&clean, &short_keys);
        line.truncate(line.floor_char_boundary(MAX_RECORD_BYTES));
        line
    }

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
            self.stderr_line("host log flush timed out; pending records discarded");
        }
    }
}
