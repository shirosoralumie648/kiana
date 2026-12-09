//! JSONL diagnostics for terminal user interfaces.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

/// Appends a structured diagnostic without writing into the active terminal.
pub fn write_tui_diagnostic(log_directory: Option<&str>, mut event: Value) -> io::Result<()> {
    let directory = log_directory
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("tui"));
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let timestamp_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
    let fields = event.as_object_mut().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "TUI diagnostic must be an object",
        )
    })?;
    fields.insert("timestamp_ms".into(), Value::from(timestamp_ms));

    let mut line = kiana_json::stringify_native(&event);
    line.push('\n');
    append_log_line(&directory.join("kiana-tui-diagnostics.jsonl"), &line)
}

pub fn append_log_line(path: &Path, line: &str) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(line.as_bytes())
}
