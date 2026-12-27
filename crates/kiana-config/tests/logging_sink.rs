use std::fs;
use std::sync::{Arc, Mutex};

use kiana_config::logging::{
    LogLevel, LogSink, LogSinkGuard, LogSinkRecord, RollingLog, init_with_level, log, set_log_sink,
};
use kiana_core::tracing;

static LOGGER_TEST: Mutex<()> = Mutex::new(());

#[test]
fn default_no_sink() {
    let _serial = LOGGER_TEST.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rolling.log");
    let mut rolling = RollingLog::open_default(&path).unwrap();
    rolling
        .write_line(r"2026-01-02T03:04:05.006Z WARN  kiana::app: ready\nnext\r")
        .unwrap();
    assert_eq!(
        fs::read(&path).unwrap(),
        b"2026-01-02T03:04:05.006Z WARN  kiana::app: ready\\nnext\\r\n"
    );

    let initialized = init_with_level(dir.path(), LogLevel::Info);
    assert!(initialized.enabled);
    log(LogLevel::Warn, "kiana::app", "ready\nnext\r");
    let bytes = fs::read(&initialized.path).unwrap();
    assert!(bytes.ends_with(b" WARN  kiana::app: ready\\nnext\\r\n"));
    assert_eq!(
        bytes.len(),
        24 + b" WARN  kiana::app: ready\\nnext\\r\n".len()
    );
    init_with_level(dir.path(), LogLevel::Off);
}

#[derive(Debug, PartialEq, Eq)]
struct CapturedRecord {
    timestamp: String,
    level: LogLevel,
    target: String,
    message: String,
}

#[derive(Default)]
struct CapturingSink(Mutex<Vec<CapturedRecord>>);

impl LogSink for CapturingSink {
    fn on_record(&self, record: &LogSinkRecord<'_>) {
        self.0.lock().unwrap().push(CapturedRecord {
            timestamp: record.timestamp.to_owned(),
            level: record.level,
            target: record.target.to_owned(),
            message: record.message.to_owned(),
        });
    }
}

#[test]
fn opt_in_sink_captures_records_without_altering_file_bytes() {
    let _serial = LOGGER_TEST.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let initialized = init_with_level(dir.path(), LogLevel::Info);
    assert!(initialized.enabled);

    let sink = Arc::new(CapturingSink::default());
    let guard = LogSinkGuard::install(sink.clone());
    log(LogLevel::Debug, "kiana::app", "filtered");
    log(LogLevel::Warn, "kiana::app", "ready\nnext\r");

    let records = sink.0.lock().unwrap();
    let [record] = records.as_slice() else {
        panic!("expected one captured record, got {records:?}");
    };
    assert_eq!(record.level, LogLevel::Warn);
    assert_eq!(record.target, "kiana::app");
    assert_eq!(record.message, "ready\nnext\r");
    assert!(chrono::DateTime::parse_from_rfc3339(&record.timestamp).is_ok());
    let expected = format!("{} WARN  kiana::app: ready\\nnext\\r\n", record.timestamp);
    assert_eq!(fs::read(&initialized.path).unwrap(), expected.as_bytes());
    drop(records);

    drop(guard);
    log(LogLevel::Warn, "kiana::app", "file only");
    assert_eq!(sink.0.lock().unwrap().len(), 1);
    assert!(
        fs::read(&initialized.path)
            .unwrap()
            .ends_with(b" WARN  kiana::app: file only\n")
    );
    init_with_level(dir.path(), LogLevel::Off);
}

#[test]
fn stale_guard_preserves_replacement_and_sink_can_be_cleared() {
    let _serial = LOGGER_TEST.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    assert!(init_with_level(dir.path(), LogLevel::Info).enabled);
    let sink = Arc::new(CapturingSink::default());
    let guard = LogSinkGuard::install(sink.clone());
    set_log_sink(Some(sink.clone()));
    drop(guard);
    log(LogLevel::Info, "kiana::app", "replacement");
    set_log_sink(None);
    log(LogLevel::Info, "kiana::app", "file only");
    let records = sink.0.lock().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].message, "replacement");
    init_with_level(dir.path(), LogLevel::Off);
}

#[test]
fn tracing_macros_write_kiana_targets_to_log_by_default() {
    let _serial = LOGGER_TEST.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let initialized = init_with_level(dir.path(), LogLevel::Info);
    assert!(initialized.enabled);
    let sink = Arc::new(CapturingSink::default());
    let guard = LogSinkGuard::install(sink.clone());

    tracing::warn!(target: "kiana::app", "ready\nnext\r");
    tracing::info!(target: "kiana::executor", "task_id={}", 42);
    tracing::error!(target: "kiana::app", "boom");
    tracing::debug!(target: "kiana::app", "hidden");
    tracing::warn!(target: "hyper::proto", "third party");

    drop(guard);
    let bytes = fs::read_to_string(&initialized.path).unwrap();
    let lines: Vec<&str> = bytes.lines().collect();
    assert_eq!(lines.len(), 3, "{bytes}");
    assert!(
        lines[0].ends_with(" WARN  kiana::app: ready\\nnext\\r"),
        "{bytes}"
    );
    assert!(
        lines[1].ends_with(" INFO  kiana::executor: task_id=42"),
        "{bytes}"
    );
    assert!(lines[2].ends_with(" ERROR kiana::app: boom"), "{bytes}");
    assert!(!bytes.contains("hidden"), "{bytes}");
    assert!(!bytes.contains("third party"), "{bytes}");

    let records = sink.0.lock().unwrap();
    assert_eq!(records.len(), 3, "{records:?}");
    assert_eq!(records[0].level, LogLevel::Warn);
    assert_eq!(records[0].target, "kiana::app");
    assert_eq!(records[0].message, "ready\nnext\r");
    assert_eq!(records[1].level, LogLevel::Info);
    assert_eq!(records[1].message, "task_id=42");
    assert_eq!(records[2].level, LogLevel::Error);
    drop(records);
    init_with_level(dir.path(), LogLevel::Off);
}

#[test]
fn off_level_drops_tracing_and_compat_log_without_touching_files() {
    let _serial = LOGGER_TEST.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let initialized = init_with_level(dir.path(), LogLevel::Off);
    assert!(!initialized.enabled);
    let sink = Arc::new(CapturingSink::default());
    let guard = LogSinkGuard::install(sink.clone());

    tracing::error!(target: "kiana::app", "dropped");
    log(LogLevel::Error, "kiana::app", "dropped too");

    drop(guard);
    assert!(sink.0.lock().unwrap().is_empty());
    assert!(!initialized.path.exists());
    init_with_level(dir.path(), LogLevel::Off);
}

#[test]
fn compat_log_uses_the_same_target_filter_as_tracing() {
    let _serial = LOGGER_TEST.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let initialized = init_with_level(dir.path(), LogLevel::Info);
    assert!(initialized.enabled);
    let sink = Arc::new(CapturingSink::default());
    let guard = LogSinkGuard::install(sink.clone());

    log(LogLevel::Warn, "hyper::proto", "third party");
    log(LogLevel::Warn, "kiana::app", "kept");

    drop(guard);
    let records = sink.0.lock().unwrap();
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0].target, "kiana::app");
    assert_eq!(records[0].message, "kept");
    drop(records);
    let bytes = fs::read_to_string(&initialized.path).unwrap();
    assert!(!bytes.contains("third party"), "{bytes}");
    assert!(bytes.ends_with(" WARN  kiana::app: kept\n"), "{bytes}");
    init_with_level(dir.path(), LogLevel::Off);
}
