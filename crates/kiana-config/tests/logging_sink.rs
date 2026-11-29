use std::fs;
use std::sync::{Arc, Mutex};

use kiana_config::logging::{
    LogLevel, LogSink, LogSinkGuard, LogSinkRecord, RollingLog, init_with_level, log, set_log_sink,
};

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
