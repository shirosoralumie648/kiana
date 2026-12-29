//! 迁移前备份、备份轮转与 `sessions doctor` / `--repair` 库 API 的集成测试。
//!
//! 覆盖任务要求的两组行为：
//! - 自动迁移（v1/v2→v3）覆盖原文件前必须备份；备份失败则中止迁移且原文件不变；
//!   备份同名时追加序号，且只保留最近 5 个由本机制生成的备份；
//! - 体检报告逐文件给出 可加载 / 畸形行数 / `InvalidSessionFile`；修复支持空文件、
//!   无 header、损坏 header、部分行损坏四种形态，修复前先备份，不可修复时报错并保留备份，
//!   且修复是幂等的。
//!
//! 所有用例都在 `TempProject` 的临时目录中进行。

use crate::common;

use common::TempProject;
use kiana_session_core::session_manager::{
    SessionFileHealth, SessionManager, SessionManagerError, SessionRepairStrategy,
    diagnose_session_dir, diagnose_session_file, repair_session_file,
};
use std::path::Path;

/// 合法 v3 header（`id` 必填）。
const HEADER_V3: &str = r#"{"type":"session","id":"s1","timestamp":"2026-01-01T00:00:00.000Z","cwd":"/tmp","version":3}"#;

/// 合法 message 行（`id`/`parentId` 已具备，加载后可直接迁移）。
const MESSAGE_1: &str = r#"{"type":"message","id":"m1","parentId":null,"timestamp":"2026-01-01T00:00:01.000Z","message":{"role":"user","content":"hi","timestamp":1}}"#;

/// 第二条合法 message 行。
const MESSAGE_2: &str = r#"{"type":"message","id":"m2","parentId":"m1","timestamp":"2026-01-01T00:00:02.000Z","message":{"role":"user","content":"again","timestamp":2}}"#;

/// 需要迁移的 v2 会话（`hookMessage` → `custom`、header version → 3）。
const V2_SESSION: &str = concat!(
    r#"{"type":"session","id":"v2-session","timestamp":"2026-01-01T00:00:00.000Z","cwd":"/tmp/fixture","version":2}"#,
    "\n",
    r#"{"type":"message","id":"m1","parentId":null,"timestamp":"2026-01-01T00:00:01.000Z","message":{"role":"hookMessage","content":"hi","timestamp":1}}"#,
    "\n",
);

fn write_file(path: &Path, content: &str) {
    std::fs::write(path, content).unwrap();
}

/// 目录里以 `<session>.bak-` 开头的文件名（升序）。
fn backup_names(dir: &Path, session_name: &str) -> Vec<String> {
    let prefix = format!("{session_name}.bak-");
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(&prefix))
        .collect();
    names.sort();
    names
}

fn only_backup_path(dir: &Path, session_name: &str) -> std::path::PathBuf {
    let names = backup_names(dir, session_name);
    assert_eq!(names.len(), 1, "expected exactly one backup: {names:?}");
    dir.join(&names[0])
}

#[cfg(unix)]
#[test]
fn repair_preserves_restrictive_permissions_and_serializes_with_an_active_manager() {
    use std::os::unix::fs::PermissionsExt;

    let temp = TempProject::with_prefix("kiana-session-repair-lock-");
    let path = temp.scratch_dir().join("session.jsonl");
    let header_v4 = HEADER_V3.replace("\"version\":3", "\"version\":4");
    write_file(&path, &format!("{header_v4}\n{MESSAGE_1}\nnot-json\n"));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut manager = SessionManager::open(path.to_str().unwrap(), None, None).unwrap();
    manager.acquire_existing_writer_lease().unwrap();

    // 同进程 append 与 repair 共享 lease；`lease.lock()` 只覆盖各自的写入事务，
    // repair 不会因为 manager “持有 lease” 而阻塞。两种交错顺序都合法，因此这里
    // 不断言中间状态，只验证串行化的结果：repair 的 rename 不能覆盖 append，最终
    // 文件同时保留修复结果与 append 的条目。
    let repair_path = path.clone();
    let repair =
        std::thread::spawn(move || repair_session_file(repair_path.to_str().unwrap()).unwrap());
    manager
        .append_custom_entry("committed-before-repair", None)
        .unwrap();
    let outcome = repair.join().unwrap();
    assert_eq!(
        outcome.strategy,
        SessionRepairStrategy::RemovedMalformedLines
    );

    let repaired = std::fs::read_to_string(&path).unwrap();
    assert!(
        repaired.contains("committed-before-repair"),
        "repair 覆盖了 manager 的 append: {repaired}"
    );
    assert!(
        !repaired.contains("not-json"),
        "repair 必须丢弃畸形行: {repaired}"
    );
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600,
        "rename 不能把 0600 会话改成 umask 默认的 0644"
    );

    // 原 manager 仍能继续增量追加：refresh 必须采纳 repair 写入的新文件身份。
    manager.append_custom_entry("after-repair", None).unwrap();
    let final_text = std::fs::read_to_string(&path).unwrap();
    assert!(
        final_text.contains("committed-before-repair"),
        "{final_text}"
    );
    assert!(final_text.contains("after-repair"), "{final_text}");
}

/// 迁移前创建备份：备份内容逐字节等于原文件，迁移后原文件被重写。
#[test]
fn migration_creates_a_backup_of_the_original_file() {
    let temp = TempProject::with_prefix("kiana-session-backup-");
    let dir = temp.scratch_dir();
    let session_file = dir.join("v2.jsonl");
    write_file(&session_file, V2_SESSION);

    let manager = SessionManager::open(session_file.to_str().unwrap(), None, None).unwrap();
    assert_eq!(manager.get_session_id(), "v2-session");

    let rewritten = std::fs::read_to_string(&session_file).unwrap();
    assert!(rewritten.contains(r#""version":4"#), "{rewritten}");
    assert!(rewritten.contains(r#""role":"custom""#), "{rewritten}");

    let backup = only_backup_path(dir, "v2.jsonl");
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), V2_SESSION);

    // 备份时间戳是文件名安全形式（`:/.` → `-`），固定宽度 24。
    let name = backup.file_name().unwrap().to_string_lossy();
    let timestamp = name.strip_prefix("v2.jsonl.bak-").unwrap();
    assert_eq!(timestamp.len(), 24, "{name}");

    // 体检只扫描 `*.jsonl`，备份不会被当成会话文件。
    let report = diagnose_session_dir(dir.to_str().unwrap()).unwrap();
    assert_eq!(report.files.len(), 1);
    assert_eq!(report.files[0].path, session_file.to_str().unwrap());
}

/// 每次迁移都会新建一个备份（同名时由序号后缀区分），不会覆盖旧备份。
#[test]
fn each_migration_run_creates_its_own_backup() {
    let temp = TempProject::with_prefix("kiana-session-backup-seq-");
    let dir = temp.scratch_dir();
    let session_file = dir.join("v2.jsonl");
    write_file(&session_file, V2_SESSION);

    SessionManager::open(session_file.to_str().unwrap(), None, None).unwrap();
    // 把原文件恢复成 v2 再打开一次；新备份与上一个同名时序号必须递增。
    write_file(&session_file, V2_SESSION);
    SessionManager::open(session_file.to_str().unwrap(), None, None).unwrap();

    let names = backup_names(dir, "v2.jsonl");
    assert_eq!(names.len(), 2, "{names:?}");
    for name in &names {
        let backup = std::fs::read_to_string(dir.join(name)).unwrap();
        assert_eq!(backup, V2_SESSION, "{name}");
    }
}

/// 备份轮转：新建备份后只保留最近 5 个 `.bak-*`，不碰其它文件/目录。
#[test]
fn backup_rotation_keeps_only_the_five_most_recent_backups() {
    let temp = TempProject::with_prefix("kiana-session-backup-rotate-");
    let dir = temp.scratch_dir();
    let session_file = dir.join("v2.jsonl");
    write_file(&session_file, V2_SESSION);

    // 预置 7 个更旧的备份（2020 年），远早于真实时钟生成的备份。
    let mut seeded = Vec::new();
    for index in 1..=7 {
        let name = format!("v2.jsonl.bak-2020-01-01T00-00-0{index}Z");
        write_file(&dir.join(&name), "old backup\n");
        seeded.push(name);
    }
    // 干扰项：不同前缀、缺少分隔符、同名目录，都不属于本机制生成的文件。
    write_file(&dir.join("other.jsonl.bak-2020-01-01T00-00-00Z"), "keep\n");
    write_file(&dir.join("v2.jsonl.bakkeep"), "keep\n");
    std::fs::create_dir(dir.join("v2.jsonl.bak-dir")).unwrap();

    SessionManager::open(session_file.to_str().unwrap(), None, None).unwrap();

    let names = backup_names(dir, "v2.jsonl");
    // 7 个旧备份 + 1 个新备份 → 保留最新 5 个：旧 04..07 与新备份。
    assert_eq!(names.len(), 5, "{names:?}");
    for removed in &seeded[..3] {
        assert!(!dir.join(removed).exists(), "{removed} should be pruned");
    }
    for kept in &seeded[3..] {
        assert!(dir.join(kept).exists(), "{kept} should be kept");
    }
    assert!(
        names.iter().any(|name| !seeded.contains(name)),
        "new backup missing: {names:?}"
    );
    assert!(dir.join("other.jsonl.bak-2020-01-01T00-00-00Z").exists());
    assert!(dir.join("v2.jsonl.bakkeep").exists());
    assert!(dir.join("v2.jsonl.bak-dir").is_dir());
}

/// 备份失败必须中止迁移：返回错误且原文件逐字节不变。
#[cfg(any(unix, windows))]
#[test]
fn backup_failure_aborts_migration_and_preserves_the_original() {
    let temp = TempProject::with_prefix("kiana-session-backup-fail-");
    let dir = temp.scratch_dir();
    // 原子备份拒绝符号链接父目录，而 writer lease 使用规范化后的真实路径。
    // 因此可先取得锁，再确定地在备份阶段失败，不依赖权限或文件名长度。
    let linked_dir = temp.root().join("linked-scratch");
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir, &linked_dir).unwrap();
    #[cfg(windows)]
    {
        // Junction 不需要创建符号链接的特权；失败时明确报错，不跳过用例。
        let command = format!(
            "mklink /J \"{}\" \"{}\"",
            linked_dir.display(),
            dir.display()
        );
        let status = std::process::Command::new("cmd")
            .args(["/C", &command])
            .status()
            .unwrap();
        assert!(
            status.success(),
            "failed to create directory junction: {status}"
        );
    }
    let session_file = linked_dir.join("v2.jsonl");
    write_file(&session_file, V2_SESSION);

    let error = SessionManager::open(session_file.to_str().unwrap(), None, None).unwrap_err();
    match &error {
        SessionManagerError::SessionBackupFailed { path, .. } => {
            assert_eq!(path.as_str(), session_file.to_str().unwrap());
        }
        other => panic!("expected SessionBackupFailed, got {other:?}"),
    }
    assert!(
        error
            .to_string()
            .starts_with("Cannot back up session file before migration: "),
        "{error}"
    );

    // 原文件逐字节不变。只允许目录共享协调锁，迁移不能留下会话锁、备份或临时文件。
    assert_eq!(std::fs::read_to_string(&session_file).unwrap(), V2_SESSION);
    let session_name = session_file
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name != &session_name && name != ".session-writer-coordination.lock")
        .collect();
    assert!(names.is_empty(), "unexpected files: {names:?}");
}

/// 体检报告：逐文件报告 可加载 / 畸形行数 / InvalidSessionFile / 空文件。
#[test]
fn doctor_reports_per_file_health() {
    let temp = TempProject::with_prefix("kiana-session-doctor-");
    let dir = temp.scratch_dir();
    write_file(&dir.join("empty.jsonl"), "");
    write_file(
        &dir.join("good.jsonl"),
        &format!("{HEADER_V3}\n{MESSAGE_1}\n"),
    );
    write_file(
        &dir.join("no-header.jsonl"),
        &format!("{MESSAGE_1}\n{MESSAGE_2}\n"),
    );
    write_file(
        &dir.join("partial.jsonl"),
        &format!("{HEADER_V3}\nnot json\n{MESSAGE_1}\n"),
    );
    // 非 `.jsonl` 文件不参与体检。
    write_file(&dir.join("notes.txt"), "ignore me\n");

    let report = diagnose_session_dir(dir.to_str().unwrap()).unwrap();
    let names: Vec<String> = report
        .files
        .iter()
        .map(|file| {
            Path::new(&file.path)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(
        names,
        vec![
            "empty.jsonl",
            "good.jsonl",
            "no-header.jsonl",
            "partial.jsonl"
        ]
    );

    let health = |name: &str| {
        report
            .files
            .iter()
            .find(|file| file.path.ends_with(name))
            .unwrap()
            .health
            .clone()
    };
    assert_eq!(health("empty.jsonl"), SessionFileHealth::Empty);
    assert_eq!(
        health("good.jsonl"),
        SessionFileHealth::Loadable {
            entry_count: 1,
            malformed_lines: 0,
        }
    );
    assert_eq!(
        health("no-header.jsonl"),
        SessionFileHealth::InvalidSessionFile { malformed_lines: 0 }
    );
    assert_eq!(
        health("partial.jsonl"),
        SessionFileHealth::Loadable {
            entry_count: 1,
            malformed_lines: 1,
        }
    );

    assert_eq!(report.loadable_count(), 2);
    assert_eq!(report.invalid_count(), 1);
    assert_eq!(report.empty_count(), 1);
    assert_eq!(report.malformed_file_count(), 1);
}

/// 空文件（或只有空白行）：写一个新 header，不需要备份。
#[test]
fn repair_writes_a_header_for_an_empty_file() {
    let temp = TempProject::with_prefix("kiana-session-repair-empty-");
    let dir = temp.scratch_dir();
    let session_file = dir.join("empty.jsonl");
    write_file(&session_file, "");

    let outcome = repair_session_file(session_file.to_str().unwrap()).unwrap();
    assert_eq!(outcome.strategy, SessionRepairStrategy::EmptyFileHeader);
    assert_eq!(outcome.backup_path, None);
    assert_eq!(outcome.dropped_lines, 0);
    assert_eq!(outcome.kept_entries, 0);

    let repaired = std::fs::read_to_string(&session_file).unwrap();
    let header: serde_json::Value = serde_json::from_str(repaired.trim()).unwrap();
    assert_eq!(header["type"], "session");
    assert!(header["id"].as_str().is_some_and(|id| !id.is_empty()));

    let manager = SessionManager::open(session_file.to_str().unwrap(), None, None).unwrap();
    assert_eq!(
        manager.get_session_id(),
        header["id"].as_str().unwrap(),
        "repaired file must open"
    );
    assert!(backup_names(dir, "empty.jsonl").is_empty());

    // 只有空白行的文件等价于空文件。
    let blank_file = dir.join("blank.jsonl");
    write_file(&blank_file, "\n  \n\t\n");
    let outcome = repair_session_file(blank_file.to_str().unwrap()).unwrap();
    assert_eq!(outcome.strategy, SessionRepairStrategy::EmptyFileHeader);
    assert_eq!(outcome.backup_path, None);
    SessionManager::open(blank_file.to_str().unwrap(), None, None).unwrap();
}

/// 没有 header：先备份，再在现有记录前补写合法 header，消息一条不少。
#[test]
fn repair_prepends_a_header_and_preserves_messages() {
    let temp = TempProject::with_prefix("kiana-session-repair-prepend-");
    let dir = temp.scratch_dir();
    let session_file = dir.join("no-header.jsonl");
    let original = format!("{MESSAGE_1}\n{MESSAGE_2}\n");
    write_file(&session_file, &original);

    let diagnosis = diagnose_session_file(session_file.to_str().unwrap()).unwrap();
    assert_eq!(
        diagnosis.health,
        SessionFileHealth::InvalidSessionFile { malformed_lines: 0 }
    );

    let outcome = repair_session_file(session_file.to_str().unwrap()).unwrap();
    assert_eq!(outcome.strategy, SessionRepairStrategy::PrependedHeader);
    assert_eq!(outcome.dropped_lines, 0);
    assert_eq!(outcome.kept_entries, 2);
    let backup = outcome.backup_path.clone().expect("backup path");
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), original);

    let repaired = std::fs::read_to_string(&session_file).unwrap();
    let lines: Vec<&str> = repaired.trim_end().split('\n').collect();
    assert_eq!(lines.len(), 3, "{repaired}");
    let header: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(header["type"], "session");
    assert!(header["id"].as_str().is_some_and(|id| !id.is_empty()));
    assert_eq!(lines[1], MESSAGE_1);
    assert_eq!(lines[2], MESSAGE_2);

    let manager = SessionManager::open(session_file.to_str().unwrap(), None, None).unwrap();
    assert_eq!(manager.get_entries().len(), 2);

    // 幂等：再修一次不再备份、不再改写。
    let backups_before = backup_names(dir, "no-header.jsonl");
    let bytes_before = std::fs::read(&session_file).unwrap();
    let outcome = repair_session_file(session_file.to_str().unwrap()).unwrap();
    assert_eq!(outcome.strategy, SessionRepairStrategy::NotNeeded);
    assert_eq!(outcome.backup_path, None);
    assert_eq!(std::fs::read(&session_file).unwrap(), bytes_before);
    assert_eq!(backup_names(dir, "no-header.jsonl"), backups_before);
}

/// 损坏 header：保留其后的合法记录，把损坏 header 截掉并换上可加载的 header。
#[test]
fn repair_truncates_a_corrupted_header_prefix() {
    let temp = TempProject::with_prefix("kiana-session-repair-truncate-");
    let dir = temp.scratch_dir();
    let session_file = dir.join("corrupt.jsonl");
    let original =
        format!("garbage line\n{{\"type\":\"event\",\"data\":1}}\n{HEADER_V3}\n{MESSAGE_1}\n");
    write_file(&session_file, &original);

    let outcome = repair_session_file(session_file.to_str().unwrap()).unwrap();
    assert_eq!(outcome.strategy, SessionRepairStrategy::TruncatedToHeader);
    // 两个损坏前缀行被丢弃，但完整原文件在备份里。
    assert_eq!(outcome.dropped_lines, 2);
    assert_eq!(outcome.kept_entries, 1);
    let backup = outcome.backup_path.expect("backup path");
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), original);

    let repaired = std::fs::read_to_string(&session_file).unwrap();
    let lines: Vec<&str> = repaired.trim_end().split('\n').collect();
    assert_eq!(lines, vec![HEADER_V3, MESSAGE_1]);
    let manager = SessionManager::open(session_file.to_str().unwrap(), None, None).unwrap();
    assert_eq!(manager.get_session_id(), "s1");
    assert_eq!(manager.get_entries().len(), 1);
}

/// header 是 `type:"session"` 但缺 `id`（非法）：补写新 header，保留其后的消息。
#[test]
fn repair_replaces_an_invalid_session_header() {
    let temp = TempProject::with_prefix("kiana-session-repair-bad-header-");
    let dir = temp.scratch_dir();
    let session_file = dir.join("bad-header.jsonl");
    let original =
        format!("{{\"type\":\"session\",\"cwd\":\"/tmp/old\"}}\n{MESSAGE_1}\n{MESSAGE_2}\n");
    write_file(&session_file, &original);

    let outcome = repair_session_file(session_file.to_str().unwrap()).unwrap();
    assert_eq!(outcome.strategy, SessionRepairStrategy::PrependedHeader);
    assert_eq!(outcome.dropped_lines, 1);
    assert_eq!(outcome.kept_entries, 2);
    let backup = outcome.backup_path.expect("backup path");
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), original);

    let repaired = std::fs::read_to_string(&session_file).unwrap();
    let lines: Vec<&str> = repaired.trim_end().split('\n').collect();
    assert_eq!(lines.len(), 3);
    let header: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(header["type"], "session");
    assert_eq!(header["cwd"], "/tmp/old", "salvage cwd from broken header");
    assert_eq!(lines[1], MESSAGE_1);
    assert_eq!(lines[2], MESSAGE_2);
    assert_eq!(
        SessionManager::open(session_file.to_str().unwrap(), None, None)
            .unwrap()
            .get_entries()
            .len(),
        2
    );
}

/// 可加载但有畸形行：体检报告行数；修复先备份，再丢弃畸形行。
#[test]
fn repair_drops_malformed_lines_from_a_loadable_file() {
    let temp = TempProject::with_prefix("kiana-session-repair-malformed-");
    let dir = temp.scratch_dir();
    let session_file = dir.join("partial.jsonl");
    let original = format!("{HEADER_V3}\nnot json\n{MESSAGE_1}\n");
    write_file(&session_file, &original);

    let diagnosis = diagnose_session_file(session_file.to_str().unwrap()).unwrap();
    assert_eq!(
        diagnosis.health,
        SessionFileHealth::Loadable {
            entry_count: 1,
            malformed_lines: 1,
        }
    );

    let outcome = repair_session_file(session_file.to_str().unwrap()).unwrap();
    assert_eq!(
        outcome.strategy,
        SessionRepairStrategy::RemovedMalformedLines
    );
    assert_eq!(outcome.dropped_lines, 1);
    assert_eq!(outcome.kept_entries, 1);
    let backup = outcome.backup_path.expect("backup path");
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), original);

    let repaired = std::fs::read_to_string(&session_file).unwrap();
    assert_eq!(repaired, format!("{HEADER_V3}\n{MESSAGE_1}\n"));
    let manager = SessionManager::open(session_file.to_str().unwrap(), None, None).unwrap();
    assert_eq!(manager.get_entries().len(), 1);
}

/// 无法修复：报明确错误、保留备份、原文件不变。
#[test]
fn repair_reports_unrepairable_files_and_keeps_the_backup() {
    let temp = TempProject::with_prefix("kiana-session-repair-unrepairable-");
    let dir = temp.scratch_dir();
    let session_file = dir.join("garbage.jsonl");
    let original = "garbage\nmore garbage\n";
    write_file(&session_file, original);

    let error = repair_session_file(session_file.to_str().unwrap()).unwrap_err();
    match &error {
        SessionManagerError::SessionRepairFailed {
            path,
            backup_path: Some(backup_path),
            ..
        } => {
            assert_eq!(path.as_str(), session_file.to_str().unwrap());
            assert_eq!(std::fs::read_to_string(backup_path).unwrap(), original);
        }
        other => panic!("expected SessionRepairFailed with backup, got {other:?}"),
    }
    let text = error.to_string();
    assert!(text.contains("Cannot repair session file"), "{text}");
    assert!(text.contains("backup kept at"), "{text}");
    assert_eq!(std::fs::read_to_string(&session_file).unwrap(), original);
}
