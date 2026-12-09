use super::file_backup::create_session_backup_at;
use super::jsonl::incomplete_utf8_suffix_len;
use super::paths::path_basename;
use super::{assert_valid_session_id, js_trim};

#[test]
fn incomplete_utf8_suffix_detection() {
    assert_eq!(incomplete_utf8_suffix_len(b"abc"), 0);
    assert_eq!(incomplete_utf8_suffix_len("é".as_bytes()), 0);
    assert_eq!(incomplete_utf8_suffix_len(&[0xC3]), 1);
    assert_eq!(incomplete_utf8_suffix_len(&[0x61, 0xC3]), 1);
    assert_eq!(incomplete_utf8_suffix_len(&[0xE2, 0x82]), 2);
    assert_eq!(incomplete_utf8_suffix_len(&[0xF0, 0x9F, 0x98]), 3);
    assert_eq!(incomplete_utf8_suffix_len(&[0xFF]), 0);
}

#[test]
fn validates_session_ids_like_the_ts_regex() {
    for valid in ["a", "abc-123_def.456", "A1", "x.y", "0"] {
        assert!(assert_valid_session_id(valid).is_ok(), "{valid}");
    }
    for invalid in [
        "", "-abc", "abc-", "_abc", "abc_", ".abc", "abc.", "abc/def", "abc\\def", "abc def", "é",
    ] {
        assert!(assert_valid_session_id(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn trims_like_javascript() {
    assert_eq!(js_trim("\u{00a0} hi \u{3000}"), "hi");
    assert_eq!(js_trim("\u{feff}x"), "x");
}

/// 同名备份已存在时必须追加序号后缀，而不是覆盖已有备份。
#[test]
fn backup_names_get_a_sequence_suffix_on_collision() {
    let dir = tempfile::tempdir().unwrap();
    let session_file = dir.path().join("s.jsonl");
    let original = "{\"type\":\"session\",\"id\":\"s\"}\n";
    std::fs::write(&session_file, original).unwrap();
    let path = session_file.to_str().unwrap();

    let first = create_session_backup_at(path, "2026-01-01T00-00-00-000Z").unwrap();
    let second = create_session_backup_at(path, "2026-01-01T00-00-00-000Z").unwrap();
    let third = create_session_backup_at(path, "2026-01-01T00-00-00-000Z").unwrap();

    assert_eq!(
        path_basename(&first),
        "s.jsonl.bak-2026-01-01T00-00-00-000Z"
    );
    assert_eq!(
        path_basename(&second),
        "s.jsonl.bak-2026-01-01T00-00-00-000Z-1"
    );
    assert_eq!(
        path_basename(&third),
        "s.jsonl.bak-2026-01-01T00-00-00-000Z-2"
    );
    for backup in [&first, &second, &third] {
        assert_eq!(std::fs::read_to_string(backup).unwrap(), original);
    }
}
