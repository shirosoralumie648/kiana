use std::path::PathBuf;

use kiana_memory::{AUDIT_FORMAT_VERSION, AuditRecord, MemoryError, now_millis};

#[test]
fn corrupt_index_explains_recovery_with_or_without_a_backup() {
    for backup in [None, Some(PathBuf::from("MEMORY.md.bak"))] {
        let has_backup = backup.is_some();
        let message = MemoryError::CorruptIndex {
            path: PathBuf::from("MEMORY.md"),
            message: "invalid entry on line 5".into(),
            backup,
        }
        .to_string();
        assert!(message.contains("invalid entry on line 5"));
        assert!(message.contains("`kiana memory rebuild`"));
        assert_eq!(message.contains("MEMORY.md.bak"), has_backup);
        assert!(!message.contains("Some(") && !message.contains("None"));
    }
}

#[test]
fn budget_and_missing_fields_explain_how_to_fix_the_write() {
    let budget = MemoryError::BudgetExceeded {
        used: 2 * 1024 * 1024 + 1024,
        limit: 2 * 1024 * 1024,
        extra: 1024,
    }
    .to_string();
    assert!(budget.contains("over the 2.00 MiB memory limit by 1.00 KiB"));
    assert!(budget.contains("kiana memory list"));
    let missing = MemoryError::MissingField {
        entry: "项目规范".into(),
        field: "body.why",
    }
    .to_string();
    assert!(missing.contains("原因：") && missing.contains("如何应用："));
}

#[test]
fn audit_display_uses_relative_time_and_preserves_structured_fields() {
    let ts_ms = now_millis() - 180_000;
    let record = AuditRecord {
        version: AUDIT_FORMAT_VERSION,
        ts_ms,
        scope: "project".into(),
        source: "tool".into(),
        op: "add".into(),
        entry: Some("db-rules".into()),
        name: None,
        outcome: "applied".into(),
        reason: None,
        revision: Some(4),
        redactions: 1,
    };
    let message = record.to_string();
    assert!(message.contains("3 minutes ago"));
    assert!(message.contains("entry db-rules"));
    assert!(message.contains("1 value redacted"));
    assert!(!message.contains(&ts_ms.to_string()));
    assert_eq!(serde_json::to_value(&record).unwrap()["ts_ms"], ts_ms);
}
