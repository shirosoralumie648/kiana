//! TS: `test/session-manager/file-operations.test.ts`（35 例，含 `it.each` 的 3 个参数化用例）。

use crate::common;

use std::io::{Seek, SeekFrom, Write};
use std::sync::Arc;
use std::time::Duration;

use common::*;
use kiana_ai::utils::abort::AbortScope;
use kiana_session_core::session_manager::{
    FileEntry, SessionInfo, SessionListError, SessionManager, entry_json_string,
    find_most_recent_session, load_entries_from_file,
};

const HEADER_SCAN_LIMIT_BYTES: usize = 1024 * 1024;
/// Node 的 `buffer.constants.MAX_STRING_LENGTH`（64 位 V8：2^29 - 24）。
const NODE_MAX_STRING_LENGTH: u64 = 536_870_888;

fn json_line<T: serde::Serialize>(value: &T) -> String {
    format!("{}\n", entry_json_string(value))
}

fn write_session_header(file: &str, cwd: &str, id: &str, prefix: &str) {
    let header = session_header(id, Some(cwd), None);
    std::fs::write(
        file,
        format!("{prefix}{}", json_line(&FileEntry::Header(header))),
    )
    .unwrap();
}

fn temp_path(prefix: &str) -> (TempProject, String) {
    let temp = TempProject::with_prefix(prefix);
    let dir = temp.scratch_dir().to_string_lossy().into_owned();
    (temp, dir)
}

fn wait_for_distinct_mtime() {
    std::thread::sleep(Duration::from_millis(10));
}

fn paths(infos: &[SessionInfo]) -> Vec<String> {
    infos.iter().map(|info| info.path.clone()).collect()
}

mod load_entries_from_file {
    use super::*;

    fn file_with(dir: &str, name: &str, content: &str) -> String {
        let file = format!("{dir}/{name}");
        std::fs::write(&file, content).unwrap();
        file
    }

    /// TS: "returns empty array for non-existent file"
    #[test]
    fn returns_empty_array_for_non_existent_file() {
        let (_temp, dir) = temp_path("session-test-");
        let entries = load_entries_from_file(&format!("{dir}/nonexistent.jsonl")).unwrap();
        assert!(entries.is_empty());
    }

    /// TS: "returns empty array for empty file"
    #[test]
    fn returns_empty_array_for_empty_file() {
        let (_temp, dir) = temp_path("session-test-");
        let file = file_with(&dir, "empty.jsonl", "");
        assert!(load_entries_from_file(&file).unwrap().is_empty());
    }

    /// TS: "returns empty array for file without valid session header"
    #[test]
    fn returns_empty_array_for_file_without_valid_session_header() {
        let (_temp, dir) = temp_path("session-test-");
        let file = file_with(
            &dir,
            "no-header.jsonl",
            "{\"type\":\"message\",\"id\":\"1\"}\n",
        );
        assert!(load_entries_from_file(&file).unwrap().is_empty());
    }

    /// TS: "returns empty array for malformed JSON"
    #[test]
    fn returns_empty_array_for_malformed_json() {
        let (_temp, dir) = temp_path("session-test-");
        let file = file_with(&dir, "malformed.jsonl", "not json\n");
        assert!(load_entries_from_file(&file).unwrap().is_empty());
    }

    /// TS: "loads valid session file"
    #[test]
    fn loads_valid_session_file() {
        let (_temp, dir) = temp_path("session-test-");
        let file = file_with(
            &dir,
            "valid.jsonl",
            "{\"type\":\"session\",\"id\":\"abc\",\"timestamp\":\"2025-01-01T00:00:00Z\",\"cwd\":\"/tmp\"}\n\
             {\"type\":\"message\",\"id\":\"1\",\"parentId\":null,\"timestamp\":\"2025-01-01T00:00:01Z\",\"message\":{\"role\":\"user\",\"content\":\"hi\",\"timestamp\":1}}\n",
        );
        let entries = load_entries_from_file(&file).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].kind(), "session");
        assert_eq!(entries[1].kind(), "message");
    }

    /// TS: "skips malformed lines but keeps valid ones"
    #[test]
    fn skips_malformed_lines_but_keeps_valid_ones() {
        let (_temp, dir) = temp_path("session-test-");
        let file = file_with(
            &dir,
            "mixed.jsonl",
            "{\"type\":\"session\",\"id\":\"abc\",\"timestamp\":\"2025-01-01T00:00:00Z\",\"cwd\":\"/tmp\"}\n\
             not valid json\n\
             {\"type\":\"message\",\"id\":\"1\",\"parentId\":null,\"timestamp\":\"2025-01-01T00:00:01Z\",\"message\":{\"role\":\"user\",\"content\":\"hi\",\"timestamp\":1}}\n",
        );
        assert_eq!(load_entries_from_file(&file).unwrap().len(), 2);
    }

    /// ADR-002 有意偏离 TS：读取不修改文件。
    ///
    /// TS 的 `loadEntriesFromFile` 会在读取时给缺少末尾换行的文件补 `\n`；Kiana 的读路径
    /// 不取 writer lease，因此禁止写文件。换行修复推迟到持锁 append（见下面
    /// `append_repairs_missing_trailing_newline_under_lease`）。
    #[test]
    fn does_not_modify_an_unterminated_valid_record_on_load() {
        let (_temp, dir) = temp_path("session-test-");
        let content = "{\"type\":\"session\",\"id\":\"abc\",\"timestamp\":\"2025-01-01T00:00:00Z\",\"cwd\":\"/tmp\"}\n\
                       {\"type\":\"message\",\"id\":\"1\",\"parentId\":null,\"timestamp\":\"2025-01-01T00:00:01Z\",\"message\":{\"role\":\"user\",\"content\":\"hi\",\"timestamp\":1}}";
        let file = file_with(&dir, "unterminated.jsonl", content);

        assert_eq!(load_entries_from_file(&file).unwrap().len(), 2);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), content);
    }

    /// ADR-002：畸形尾部片段同样不在读取时修复。
    #[test]
    fn does_not_modify_an_unterminated_malformed_final_fragment_on_load() {
        let (_temp, dir) = temp_path("session-test-");
        let content = "{\"type\":\"session\",\"id\":\"abc\",\"timestamp\":\"2025-01-01T00:00:00Z\",\"cwd\":\"/tmp\"}\n\
                       {\"type\":\"message\"";
        let file = file_with(&dir, "malformed-tail.jsonl", content);

        assert_eq!(load_entries_from_file(&file).unwrap().len(), 1);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), content);
    }

    /// TS: "does not modify an unterminated non-session file"
    #[test]
    fn does_not_modify_an_unterminated_non_session_file() {
        let (_temp, dir) = temp_path("session-test-");
        let content = "{\"type\":\"message\",\"id\":\"1\"}";
        let file = file_with(&dir, "invalid.jsonl", content);

        assert!(load_entries_from_file(&file).unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), content);
    }

    // TS: `it.each([...])("reads cwd from a session with %s", ...)`。
    /// TS: "reads cwd from a session with leading blank lines"
    #[test]
    fn reads_cwd_from_a_session_with_leading_blank_lines() {
        let case = ("leading-blank", "\n  \n");
        let (_temp, dir) = temp_path("session-test-");
        let stored_cwd = format!("{dir}/stored-project");
        let file = format!("{dir}/header.jsonl");
        write_session_header(&file, &stored_cwd, case.0, case.1);

        let session = SessionManager::open(&file, Some(&dir), None).unwrap();
        assert_eq!(session.get_session_id(), case.0);
        assert_eq!(session.get_cwd(), stored_cwd);
    }

    /// TS: "reads cwd from a session with leading malformed lines"
    #[test]
    fn reads_cwd_from_a_session_with_leading_malformed_lines() {
        let case = ("leading-malformed", "not json\n{broken json\n");
        let (_temp, dir) = temp_path("session-test-");
        let stored_cwd = format!("{dir}/stored-project");
        let file = format!("{dir}/header.jsonl");
        write_session_header(&file, &stored_cwd, case.0, case.1);

        let session = SessionManager::open(&file, Some(&dir), None).unwrap();
        assert_eq!(session.get_session_id(), case.0);
        assert_eq!(session.get_cwd(), stored_cwd);
    }

    /// TS: "reads cwd from a session with a multi-buffer header"
    #[test]
    fn reads_cwd_from_a_session_with_a_multi_buffer_header() {
        let session_id = "a".repeat(8192);
        let (_temp, dir) = temp_path("session-test-");
        let stored_cwd = format!("{dir}/stored-project");
        let file = format!("{dir}/header.jsonl");
        write_session_header(&file, &stored_cwd, &session_id, "");

        let session = SessionManager::open(&file, Some(&dir), None).unwrap();
        assert_eq!(session.get_session_id(), session_id);
        assert_eq!(session.get_cwd(), stored_cwd);
    }

    /// TS: "opens compatible sessions beyond the discovery scan limit"
    #[test]
    fn opens_compatible_sessions_beyond_the_discovery_scan_limit() {
        let (_temp, dir) = temp_path("session-test-");
        let stored_cwd = format!("{dir}/stored-project");
        let override_cwd = format!("{dir}/override-project");
        let cases = [
            (
                "large-header",
                "a".repeat(HEADER_SCAN_LIMIT_BYTES + 1),
                String::new(),
            ),
            (
                "large-prefix",
                "large-prefix".to_string(),
                format!("{}\n", "x".repeat(HEADER_SCAN_LIMIT_BYTES + 1)),
            ),
        ];

        for (name, id, prefix) in cases {
            let file = format!("{dir}/{name}.jsonl");
            write_session_header(&file, &stored_cwd, &id, &prefix);
            for cwd_override in [None, Some(override_cwd.as_str())] {
                let session = SessionManager::open(&file, Some(&dir), cwd_override).unwrap();
                assert_eq!(session.get_session_id(), id);
                assert_eq!(session.get_cwd(), cwd_override.unwrap_or(&stored_cwd));
            }
        }
    }

    /// TS: "opens session files larger than Node's max string length"
    #[test]
    fn opens_session_files_larger_than_nodes_max_string_length() {
        let (_temp, dir) = temp_path("session-test-");
        let file = format!("{dir}/large.jsonl");
        std::fs::write(
            &file,
            "{\"type\":\"session\",\"version\":3,\"id\":\"abc\",\"timestamp\":\"2025-01-01T00:00:00Z\",\"cwd\":\"/tmp\"}\n",
        )
        .unwrap();

        {
            let mut handle = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&file)
                .unwrap();
            let stride = 16u64 * 1024 * 1024;
            let mut offset = stride;
            while offset <= NODE_MAX_STRING_LENGTH + stride {
                handle.seek(SeekFrom::Start(offset)).unwrap();
                handle.write_all(b"\n").unwrap();
                offset += stride;
            }
        }

        {
            let mut handle = std::fs::OpenOptions::new()
                .append(true)
                .open(&file)
                .unwrap();
            handle
                .write_all(
                    b"{\"type\":\"message\",\"id\":\"1\",\"parentId\":null,\"timestamp\":\"2025-01-01T00:00:01Z\",\"message\":{\"role\":\"user\",\"content\":\"hi\",\"timestamp\":1}}\n",
                )
                .unwrap();
        }

        let session = SessionManager::open(&file, Some(&dir), None).unwrap();
        assert_eq!(session.get_session_id(), "abc");
        assert_eq!(session.get_entries().len(), 1);
        let context = session.build_session_context();
        assert_eq!(context.messages.len(), 1);
        assert_eq!(context.messages[0].role(), "user");
        let value = message_json(&context.messages[0]);
        assert_eq!(
            value.get("content").and_then(serde_json::Value::as_str),
            Some("hi")
        );
        assert_eq!(
            value.get("timestamp").and_then(serde_json::Value::as_i64),
            Some(1)
        );
    }
}

mod find_most_recent_session {
    use super::*;

    /// TS: "returns null for empty directory"
    #[test]
    fn returns_null_for_empty_directory() {
        let (_temp, dir) = temp_path("session-test-");
        assert!(find_most_recent_session(&dir, None).is_none());
    }

    /// TS: "returns null for non-existent directory"
    #[test]
    fn returns_null_for_non_existent_directory() {
        let (_temp, dir) = temp_path("session-test-");
        assert!(find_most_recent_session(&format!("{dir}/nonexistent"), None).is_none());
    }

    /// TS: "ignores non-jsonl files"
    #[test]
    fn ignores_non_jsonl_files() {
        let (_temp, dir) = temp_path("session-test-");
        std::fs::write(format!("{dir}/file.txt"), "hello").unwrap();
        std::fs::write(format!("{dir}/file.json"), "{}").unwrap();
        assert!(find_most_recent_session(&dir, None).is_none());
    }

    /// TS: "ignores jsonl files without valid session header"
    #[test]
    fn ignores_jsonl_files_without_valid_session_header() {
        let (_temp, dir) = temp_path("session-test-");
        std::fs::write(format!("{dir}/invalid.jsonl"), "{\"type\":\"message\"}\n").unwrap();
        assert!(find_most_recent_session(&dir, None).is_none());
    }

    /// TS: "returns single valid session file"
    #[test]
    fn returns_single_valid_session_file() {
        let (_temp, dir) = temp_path("session-test-");
        let file = format!("{dir}/session.jsonl");
        write_session_header(&file, "/tmp", "abc", "");
        assert_eq!(find_most_recent_session(&dir, None), Some(file));
    }

    /// TS: "returns most recently modified session"
    #[test]
    fn returns_most_recently_modified_session() {
        let (_temp, dir) = temp_path("session-test-");
        let file1 = format!("{dir}/older.jsonl");
        let file2 = format!("{dir}/newer.jsonl");

        write_session_header(&file1, "/tmp", "old", "");
        wait_for_distinct_mtime();
        write_session_header(&file2, "/tmp", "new", "");

        assert_eq!(find_most_recent_session(&dir, None), Some(file2));
    }

    /// TS: "skips invalid files and returns valid one"
    #[test]
    fn skips_invalid_files_and_returns_valid_one() {
        let (_temp, dir) = temp_path("session-test-");
        let invalid = format!("{dir}/invalid.jsonl");
        let valid = format!("{dir}/valid.jsonl");

        std::fs::write(&invalid, "{\"type\":\"not-session\"}\n").unwrap();
        wait_for_distinct_mtime();
        write_session_header(&valid, "/tmp", "abc", "");

        assert_eq!(find_most_recent_session(&dir, None), Some(valid));
    }

    /// TS: "skips oversized corrupt files and returns a valid session"
    #[test]
    fn skips_oversized_corrupt_files_and_returns_a_valid_session() {
        let (_temp, dir) = temp_path("session-test-");
        let invalid = format!("{dir}/oversized.jsonl");
        let valid = format!("{dir}/valid.jsonl");
        std::fs::write(&invalid, "x".repeat(HEADER_SCAN_LIMIT_BYTES + 1)).unwrap();
        write_session_header(&valid, "/tmp", "abc", "");

        assert_eq!(find_most_recent_session(&dir, None), Some(valid));
    }

    /// TS: "filters most recent session by cwd"
    #[test]
    fn filters_most_recent_session_by_cwd() {
        let (_temp, dir) = temp_path("session-test-");
        let project_a = format!("{dir}/project-a");
        let project_b = format!("{dir}/project-b");
        let file_a = format!("{dir}/a.jsonl");
        let file_b = format!("{dir}/b.jsonl");

        write_session_header(&file_a, &project_a, "a", "");
        wait_for_distinct_mtime();
        write_session_header(&file_b, &project_b, "b", "");

        assert_eq!(
            find_most_recent_session(&dir, Some(&project_a)),
            Some(file_a)
        );
        assert_eq!(
            find_most_recent_session(&dir, Some(&project_b)),
            Some(file_b)
        );
    }
}

mod session_manager_custom_flat_session_directory {
    use super::*;

    struct FlatFixture {
        _temp: TempProject,
        dir: String,
        project_a: String,
        project_b: String,
    }

    fn setup() -> FlatFixture {
        let (_temp, dir) = temp_path("session-test-");
        let project_a = format!("{dir}/project-a");
        let project_b = format!("{dir}/project-b");
        std::fs::create_dir_all(&project_a).unwrap();
        std::fs::create_dir_all(&project_b).unwrap();
        FlatFixture {
            _temp,
            dir,
            project_a,
            project_b,
        }
    }

    fn create_persisted_session(dir: &str, cwd: &str, label: &str) -> String {
        let mut session = SessionManager::create(cwd, Some(dir), None).unwrap();
        session.append_message(user_message(label, 0)).unwrap();
        session
            .append_message(assistant_message(&format!("reply to {label}"), 0))
            .unwrap();
        session
            .get_session_file()
            .expect("expected persisted session file")
            .to_string()
    }

    /// TS: "scopes current-folder APIs by cwd while listing all flat sessions"
    #[tokio::test]
    async fn scopes_current_folder_apis_by_cwd_while_listing_all_flat_sessions() {
        let fixture = setup();
        let session_a = create_persisted_session(&fixture.dir, &fixture.project_a, "from A");
        wait_for_distinct_mtime();
        let session_b = create_persisted_session(&fixture.dir, &fixture.project_b, "from B");

        let current_a = SessionManager::list(&fixture.project_a, Some(&fixture.dir), None, None)
            .await
            .unwrap();
        assert_eq!(paths(&current_a), [session_a.as_str()]);

        let all = SessionManager::list_all_in(&fixture.dir, None, None)
            .await
            .unwrap();
        let mut all_paths = paths(&all);
        all_paths.sort();
        let mut expected = vec![session_a.clone(), session_b];
        expected.sort();
        assert_eq!(all_paths, expected);

        let continued_a =
            SessionManager::continue_recent(&fixture.project_a, Some(&fixture.dir)).unwrap();
        assert_eq!(continued_a.get_session_file(), Some(session_a.as_str()));
    }

    #[tokio::test]
    async fn continue_matches_list_despite_mtime_and_bad_candidates() {
        use std::fs::{File, FileTimes};
        use std::time::{Duration, UNIX_EPOCH};

        let fixture = setup();
        let make = |cwd: &str, timestamp: i64| {
            let mut session = SessionManager::create(cwd, Some(&fixture.dir), None).unwrap();
            session
                .append_message(user_message("message", timestamp))
                .unwrap();
            session.get_session_file().unwrap().to_owned()
        };
        let a = make(&fixture.project_a, 1_800_000_000_000);
        let b = make(&fixture.project_a, 1_700_000_000_000);
        let _other = make(&fixture.project_b, 1_900_000_000_000);
        std::fs::write(format!("{}/empty.jsonl", fixture.dir), "").unwrap();
        std::fs::write(format!("{}/broken.jsonl", fixture.dir), "not json").unwrap();
        for (a_time, b_time) in [(21, 11), (21, 30), (35, 30)] {
            for (path, seconds) in [(&a, a_time), (&b, b_time)] {
                File::options()
                    .write(true)
                    .open(path)
                    .unwrap()
                    .set_times(
                        FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(seconds)),
                    )
                    .unwrap();
            }
            let list = SessionManager::list(&fixture.project_a, Some(&fixture.dir), None, None)
                .await
                .unwrap();
            assert_eq!(paths(&list), [a.as_str(), b.as_str()]);
            let continued =
                SessionManager::continue_recent(&fixture.project_a, Some(&fixture.dir)).unwrap();
            assert_eq!(continued.get_session_file(), Some(a.as_str()));
        }
        std::fs::remove_file(&a).unwrap();
        let list = SessionManager::list(&fixture.project_a, Some(&fixture.dir), None, None)
            .await
            .unwrap();
        assert_eq!(list[0].path, b);
        assert!(SessionManager::open_existing(&a, Some(&fixture.dir), None).is_err());
        assert!(!std::path::Path::new(&a).exists());
        assert_eq!(
            SessionManager::continue_recent(&fixture.project_a, Some(&fixture.dir))
                .unwrap()
                .get_session_file(),
            Some(b.as_str())
        );
    }

    #[tokio::test]
    async fn continue_matches_list_for_equal_and_missing_activity() {
        let fixture = setup();
        let a = std::path::Path::new(&fixture.dir)
            .join("a.jsonl")
            .to_string_lossy()
            .into_owned();
        let b = std::path::Path::new(&fixture.dir)
            .join("b.jsonl")
            .to_string_lossy()
            .into_owned();
        write_session_header(&a, &fixture.project_a, "a", "");
        std::fs::copy(&a, &b).unwrap();
        for _ in 0..2 {
            let list = SessionManager::list(&fixture.project_a, Some(&fixture.dir), None, None)
                .await
                .unwrap();
            assert_eq!(paths(&list), [b.as_str(), a.as_str()]);
            assert_eq!(
                SessionManager::continue_recent(&fixture.project_a, Some(&fixture.dir))
                    .unwrap()
                    .get_session_file(),
                Some(b.as_str())
            );
        }
        std::fs::write(&b, "").unwrap();
        assert!(SessionManager::open_existing(&b, Some(&fixture.dir), None).is_err());
        assert_eq!(std::fs::read(&b).unwrap(), b"");
        std::fs::write(
            &b,
            "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"x\"}}\n",
        )
        .unwrap();
        let invalid = std::fs::read(&b).unwrap();
        assert!(SessionManager::open_existing(&b, Some(&fixture.dir), None).is_err());
        assert_eq!(std::fs::read(&b).unwrap(), invalid);
    }

    #[tokio::test]
    async fn invalid_header_time_uses_file_time_with_stable_tie() {
        use std::fs::{File, FileTimes};
        use std::time::UNIX_EPOCH;
        let fixture = setup();
        let a = std::path::Path::new(&fixture.dir)
            .join("a.jsonl")
            .to_string_lossy()
            .into_owned();
        let b = std::path::Path::new(&fixture.dir)
            .join("b.jsonl")
            .to_string_lossy()
            .into_owned();
        for path in [&a, &b] {
            let header = format!(
                "{}\n",
                kiana_json::stringify_native(&serde_json::json!({
                    "type": "session", "version": 4, "id": "same",
                    "timestamp": "invalid", "cwd": fixture.project_a
                }))
            );
            std::fs::write(path, header).unwrap();
            File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(42)))
                .unwrap();
        }
        let list = SessionManager::list(&fixture.project_a, Some(&fixture.dir), None, None)
            .await
            .unwrap();
        assert_eq!(paths(&list), [b.as_str(), a.as_str()]);
        assert_eq!(
            SessionManager::continue_recent(&fixture.project_a, Some(&fixture.dir))
                .unwrap()
                .get_session_file(),
            Some(b.as_str())
        );
    }

    #[tokio::test]
    async fn large_selection_does_not_claim_to_detect_unsampled_in_place_rewrite() {
        use std::fs::{File, FileTimes};
        let fixture = setup();
        let path = format!("{}/large.jsonl", fixture.dir);
        let header = format!(
            "{}\n",
            kiana_json::stringify_native(&serde_json::json!({
                "type": "session", "version": 4, "id": "large",
                "timestamp": "2025-01-01T00:00:00Z", "cwd": fixture.project_a
            }))
        );
        let body = format!(
            "{{\"type\":\"message\",\"id\":\"m\",\"message\":{{\"role\":\"user\",\"content\":\"{}\",\"timestamp\":1}}}}\n",
            "x".repeat(1_200_000)
        );
        std::fs::write(&path, format!("{header}{body}")).unwrap();
        let original_mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        let selected =
            SessionManager::list_selected(&fixture.project_a, Some(&fixture.dir), None, None)
                .await
                .unwrap();
        let mut file = File::options().write(true).open(&path).unwrap();
        file.seek(SeekFrom::Start(600_000)).unwrap();
        file.write_all(b"y").unwrap();
        file.set_times(FileTimes::new().set_modified(original_mtime))
            .unwrap();
        drop(file);
        assert!(SessionManager::open_selected(&selected[0], Some(&fixture.dir), true).is_ok());
    }

    #[tokio::test]
    async fn selected_session_rejects_replacement_before_open_and_takeover() {
        let fixture = setup();
        let path = format!("{}/selected.jsonl", fixture.dir);
        write_session_header(&path, &fixture.project_a, "selected", "");
        let list =
            SessionManager::list_selected(&fixture.project_a, Some(&fixture.dir), None, None)
                .await
                .unwrap();
        let selected = &list[0];
        let mut reader = SessionManager::open_selected(selected, Some(&fixture.dir), true).unwrap();
        std::fs::rename(&path, format!("{path}.bak")).unwrap();
        // Even a replacement claiming the same logical session must be rejected.
        write_session_header(&path, &fixture.project_a, "selected", "");
        let replacement = std::fs::read(&path).unwrap();
        assert!(SessionManager::open_selected(selected, Some(&fixture.dir), false).is_err());
        assert!(SessionManager::open_selected(selected, Some(&fixture.dir), true).is_err());
        assert!(reader.adopt_external_entries().is_err());
        assert!(reader.upgrade_to_writer(Duration::ZERO).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), replacement);
    }

    #[tokio::test]
    async fn selected_read_only_accepts_append_before_takeover_and_migrates_v3() {
        let fixture = setup();
        let path = format!("{}/selected.jsonl", fixture.dir);
        write_session_header(&path, &fixture.project_a, "selected", "");
        let before = std::fs::read(&path).unwrap();
        let list =
            SessionManager::list_selected(&fixture.project_a, Some(&fixture.dir), None, None)
                .await
                .unwrap();
        let mut reader = SessionManager::open_selected(&list[0], Some(&fixture.dir), true).unwrap();
        assert!(reader.needs_migration());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        // A cooperating old-version writer appends without changing the prefix.
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(file, "{{\"type\":\"custom\",\"id\":\"extra\",\"timestamp\":\"2025-01-01T00:00:01Z\",\"customType\":\"test\"}}").unwrap();
        drop(file);
        reader.upgrade_to_writer(Duration::ZERO).unwrap();
        assert!(!reader.is_read_only());
        assert_eq!(reader.get_header_json()["version"].as_f64(), Some(4.0));
        assert!(
            std::fs::read_dir(&fixture.dir)
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().contains(".bak-"))
        );
    }

    /// TS: "rejects a cancelled session listing"
    #[tokio::test]
    async fn rejects_a_cancelled_session_listing() {
        let fixture = setup();
        create_persisted_session(&fixture.dir, &fixture.project_a, "from A");
        create_persisted_session(&fixture.dir, &fixture.project_b, "from B");

        let controller = Arc::new(AbortScope::new());
        let abort_controller = Arc::clone(&controller);
        let progress: kiana_session_core::session_manager::SessionListProgress =
            Arc::new(move |_loaded, _total, partial_sessions| {
                if partial_sessions.is_some() {
                    abort_controller.abort();
                }
            });
        let listing =
            SessionManager::list_all_in(&fixture.dir, Some(progress), Some(&controller)).await;
        let error: SessionListError = listing.expect_err("cancelled listing must fail");
        assert_eq!(error.name, "AbortError");

        let second: Result<Vec<SessionInfo>, SessionListError> =
            SessionManager::list_all(None, Some(&controller)).await;
        assert_eq!(
            second.expect_err("aborted listing must fail").name,
            "AbortError"
        );
    }
}

mod session_manager_set_session_file_with_corrupted_files {
    use super::*;

    /// TS: "truncates and rewrites empty file with valid header"
    #[test]
    fn truncates_and_rewrites_empty_file_with_valid_header() {
        let (_temp, dir) = temp_path("session-test-");
        let empty_file = format!("{dir}/empty.jsonl");
        std::fs::write(&empty_file, "").unwrap();

        let session = SessionManager::open(&empty_file, Some(&dir), None).unwrap();

        // 应创建带有效 header 的新会话。
        assert!(!session.get_session_id().is_empty());
        let header = session.get_header().expect("header");
        assert_eq!(
            header.kind,
            kiana_session_core::session_manager::SessionTypeMarker::Marker
        );

        // 文件现在应只含一个有效 header。
        let content = std::fs::read_to_string(&empty_file).unwrap();
        let lines: Vec<&str> = content
            .trim()
            .split('\n')
            .filter(|line| !line.is_empty())
            .collect();
        assert_eq!(lines.len(), 1);
        let header: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(
            header.get("type").and_then(serde_json::Value::as_str),
            Some("session")
        );
        assert_eq!(
            header.get("id").and_then(serde_json::Value::as_str),
            Some(session.get_session_id())
        );
    }

    /// TS: "throws and preserves non-empty file without valid header"
    #[test]
    fn throws_and_preserves_non_empty_file_without_valid_header() {
        let (_temp, dir) = temp_path("session-test-");
        let no_header_file = format!("{dir}/no-header.jsonl");
        let original_content = "{\"type\":\"message\",\"id\":\"abc\",\"parentId\":\"orphaned\",\"timestamp\":\"2025-01-01T00:00:00Z\",\"message\":{\"role\":\"assistant\",\"content\":\"test\"}}\n";
        std::fs::write(&no_header_file, original_content).unwrap();

        let error = error_text(SessionManager::open(&no_header_file, Some(&dir), None));
        assert_eq!(
            error,
            format!("Session file is not a valid kiana session: {no_header_file}")
        );
        assert_eq!(
            std::fs::read_to_string(&no_header_file).unwrap(),
            original_content
        );
    }

    /// TS: "throws and preserves non-session JSONL files"
    #[test]
    fn throws_and_preserves_non_session_jsonl_files() {
        let (_temp, dir) = temp_path("session-test-");
        let non_session_file = format!("{dir}/not-a-session.log");
        let original_content = "{\"type\":\"event\",\"data\":\"not a session\"}\n";
        std::fs::write(&non_session_file, original_content).unwrap();

        let error = error_text(SessionManager::open(&non_session_file, Some(&dir), None));
        assert_eq!(
            error,
            format!("Session file is not a valid kiana session: {non_session_file}")
        );
        assert_eq!(
            std::fs::read_to_string(&non_session_file).unwrap(),
            original_content
        );
    }

    /// TS: "preserves explicit session file path when recovering from corrupted file"
    #[test]
    fn preserves_explicit_session_file_path_when_recovering_from_corrupted_file() {
        let (_temp, dir) = temp_path("session-test-");
        let explicit_path = format!("{dir}/my-session.jsonl");
        std::fs::write(&explicit_path, "").unwrap();

        let session = SessionManager::open(&explicit_path, Some(&dir), None).unwrap();

        assert_eq!(session.get_session_file(), Some(explicit_path.as_str()));
    }

    /// TS: "subsequent loads of initialized empty file work correctly"
    #[test]
    fn subsequent_loads_of_initialized_empty_file_work_correctly() {
        let (_temp, dir) = temp_path("session-test-");
        let empty_file = format!("{dir}/empty.jsonl");
        std::fs::write(&empty_file, "").unwrap();

        let session1 = SessionManager::open(&empty_file, Some(&dir), None).unwrap();
        let session_id = session1.get_session_id().to_string();

        let session2 = SessionManager::open(&empty_file, Some(&dir), None).unwrap();
        assert_eq!(session2.get_session_id(), session_id);
        assert!(session2.get_header().is_some());
    }
}

mod session_manager_session_file_creation {
    use super::*;

    /// TS: "does not create a file for a session with only setup entries"
    #[test]
    fn does_not_create_a_file_for_a_session_with_only_setup_entries() {
        let (temp, dir) = temp_path("kiana-session-persist-");
        let _keep = temp;
        let mut session = SessionManager::create(&dir, Some(&dir), None).unwrap();
        session
            .append_model_change("anthropic", "claude-sonnet-4-5")
            .unwrap();
        session.append_thinking_level_change("off").unwrap();

        assert!(!std::path::Path::new(session.get_session_file().unwrap()).exists());
    }

    #[test]
    fn failed_first_publication_preserves_the_previous_leaf() {
        let (_temp, dir) = temp_path("kiana-session-persist-");
        let mut session = SessionManager::create(&dir, Some(&dir), None).unwrap();
        let leaf = session.append_model_change("test", "model").unwrap();
        let path = session.get_session_file().unwrap().to_string();
        std::fs::create_dir(&path).unwrap();
        assert!(session.append_message(user_message("lost", 0)).is_err());
        assert_eq!(session.get_leaf_id(), Some(leaf.as_str()));
        std::fs::remove_dir(&path).unwrap();
        session.append_message(user_message("retry", 1)).unwrap();
        assert_eq!(
            read_session_file_roles(&path),
            ["session", "model_change", "user"]
        );
    }

    // TS #10000：首个 prompt 必须在首轮没有 assistant 消息时也能存活。
    /// TS: "creates the file when the first user message is appended"
    #[test]
    fn creates_the_file_when_the_first_user_message_is_appended() {
        let (_temp, dir) = temp_path("kiana-session-persist-");
        let mut session = SessionManager::create(&dir, Some(&dir), None).unwrap();
        session
            .append_model_change("anthropic", "claude-sonnet-4-5")
            .unwrap();
        session
            .append_message(user_message("first question", 0))
            .unwrap();

        let file = session.get_session_file().unwrap().to_string();
        assert_eq!(
            read_session_file_roles(&file),
            ["session", "model_change", "user"]
        );
        let reopened = SessionManager::open(&file, Some(&dir), None).unwrap();
        assert_eq!(reopened.build_session_context().messages.len(), 1);
    }

    /// ADR-002：读取不补末尾换行；持锁 append 在写入前补，避免两条记录粘行。
    #[test]
    fn append_repairs_missing_trailing_newline_under_lease() {
        let (_temp, dir) = temp_path("kiana-session-persist-");
        let file = format!("{dir}/unterminated.jsonl");
        let header = "{\"type\":\"session\",\"id\":\"abc\",\"timestamp\":\"2025-01-01T00:00:00Z\",\"cwd\":\"/tmp\"}";
        let first = "{\"type\":\"message\",\"id\":\"1\",\"parentId\":null,\"timestamp\":\"2025-01-01T00:00:01Z\",\"message\":{\"role\":\"user\",\"content\":\"hi\",\"timestamp\":1}}";
        std::fs::write(&file, format!("{header}\n{first}")).unwrap();

        let mut manager = SessionManager::open(&file, Some(&dir), None).unwrap();
        manager
            .append_message(user_message("second question", 2))
            .unwrap();

        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.ends_with('\n'));
        assert_eq!(
            text.lines().count(),
            3,
            "header + first + second must be separate lines: {text}"
        );
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].contains("\"type\":\"session\""));
        assert!(lines[1].contains("\"content\":\"hi\""));
        assert!(lines[2].contains("second question"));
    }

    /// TS: "appends later entries to the file without rewriting earlier ones"
    #[test]
    fn appends_later_entries_to_the_file_without_rewriting_earlier_ones() {
        let (_temp, dir) = temp_path("kiana-session-persist-");
        let mut session = SessionManager::create(&dir, Some(&dir), None).unwrap();
        session
            .append_message(user_message("first question", 0))
            .unwrap();
        session
            .append_custom_entry("preset-state", Some(serde_json::json!({"name": "plan"})))
            .unwrap();
        session
            .append_message(assistant_message("first answer", 0))
            .unwrap();

        assert_eq!(
            read_session_file_roles(session.get_session_file().unwrap()),
            ["session", "user", "custom", "assistant"]
        );
    }
}

mod session_manager_list_directory_errors {
    use super::*;
    use kiana_test_support::env::EnvGuard;

    /// 回归（评审 #8）：TS 在 try/catch 之外解析/创建 `sessionDir`；默认会话目录的
    /// `mkdirSync` 失败会让 `list()` 的 promise 拒绝，而不是返回空列表。
    #[tokio::test]
    async fn list_propagates_default_session_directory_creation_errors() {
        let temp = TempProject::with_prefix("kiana-session-list-error-");
        let blocker = format!("{}/blocker", temp.path().to_string_lossy());
        std::fs::write(&blocker, "not a directory").unwrap();
        let _agent_dir = EnvGuard::set_async(kiana_core::config::ENV_AGENT_DIR, &blocker).await;

        let result = SessionManager::list("/tmp", None, None, None).await;
        let error = result.expect_err("list must reject when the session dir cannot be created");
        // Node 的 fs 异常文案（TS 把 `mkdirSync` 的异常原样抛给调用方）。
        assert!(
            error
                .message
                .starts_with("ENOTDIR: not a directory, mkdir '"),
            "unexpected error: {}",
            error.message
        );
    }
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config { cases: 32, rng_seed: proptest::test_runner::RngSeed::Fixed(518), ..proptest::test_runner::Config::default() })]
    #[test]
    fn persisted_messages_round_trip_and_bad_line_is_isolated(
        messages in proptest::collection::vec("[a-zA-Z0-9 中🧪\\n]{1,30}", 2..5),
        insertion in 1usize..5,
        crlf in proptest::bool::ANY, truncated in proptest::bool::ANY,
    ) {
        let (_temp, dir) = temp_path("session-property-");
        let mut session = SessionManager::create(&dir, Some(&dir), None).expect("create session");
        for (i, message) in messages.iter().enumerate() {
            session.append_message(user_message(message, i as i64)).expect("append message");
        }
        let expected = session.get_entries_json();
        let file = session.get_session_file().expect("session file").to_owned();
        drop(session);
        let reopened = SessionManager::open(&file, Some(&dir), None).expect("reopen session");
        proptest::prop_assert_eq!(reopened.get_entries_json(), expected.clone());
        drop(reopened);
        let text = std::fs::read_to_string(&file).expect("read session");
        let mut lines: Vec<&str> = text.lines().collect();
        proptest::prop_assert_eq!(lines.len(), messages.len() + 1);
        let index = insertion.min(messages.len());
        lines.insert(index, "{broken");
        lines.insert(index + 1, r#"{"type":"message","id":"中"#);
        let newline = if crlf { "\r\n" } else { "\n" };
        let mut damaged = lines.join(newline);
        if truncated {
            damaged.push_str(newline);
            damaged.push_str(r#"{"type":"message","message":"#);
        }
        kiana_core::atomic_file::write_atomic(
            std::path::Path::new(&file), damaged.as_bytes(),
            kiana_core::atomic_file::AtomicWriteMode::PreserveOrPrivate,
        ).expect("write damaged fixture");
        let recovered = SessionManager::open(&file, Some(&dir), None).expect("open damaged session");
        proptest::prop_assert_eq!(recovered.get_entries_json(), expected);
        proptest::prop_assert_eq!(std::fs::read_to_string(&file).expect("read after recovery"), damaged);
    }
}
