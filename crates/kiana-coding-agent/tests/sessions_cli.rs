use crate::ops_support;

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::time::Duration;

use filetime::{FileTime, set_file_mtime};
use kiana_core::file_lock::FileLock;
use kiana_session_core::session_writer_lease::SessionWriterLease;
use ops_support::{Workspace, code, json_output, session, session_for_cwd};

const DATE: &str = "2026-01-01T00:00:00.000Z";

#[test]
fn sessions_list_uses_the_configured_directory_and_environment_override() {
    let w = Workspace::new();
    let configured = w.root().join("configured");
    let env_dir = w.root().join("environment");
    session(&configured.join("config.jsonl"), "configured", DATE, 1);
    session(&env_dir.join("env.jsonl"), "environment", DATE, 1);
    fs::write(
        w.agent.join("settings.json"),
        kiana_json::stringify(&serde_json::json!({"sessionDir": configured})),
    )
    .unwrap();
    let args = ["sessions", "list", "--all", "--json"];
    let from_config = json_output(&w.run(&args));
    assert_eq!(
        from_config[0]["path"],
        configured.join("config.jsonl").to_str().unwrap()
    );
    let from_env = json_output(&ops_support::run(
        w.command()
            .env("KIANA_CODING_AGENT_SESSION_DIR", &env_dir)
            .args(args),
    ));
    assert_eq!(
        from_env[0]["path"],
        env_dir.join("env.jsonl").to_str().unwrap()
    );
}

#[test]
fn sessions_list_preserves_unicode_and_escapes_only_control_characters() {
    let w = Workspace::new();
    let path = w.project_sessions().join("session.jsonl");
    session_for_cwd(&path, "s1", DATE, 3, &w.cwd);
    let name = "你好 👋\t测试 'quotes'\n\u{1b}[31mX";
    let entry = serde_json::json!({
        "type": "session_info", "id": "title", "parentId": "m2",
        "timestamp": DATE, "name": name
    });
    writeln!(
        OpenOptions::new().append(true).open(&path).unwrap(),
        "{}",
        kiana_json::js_object::stringify(&entry)
    )
    .unwrap();
    let output = w.run(&["sessions", "list"]);
    code(&output, 0);
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert_eq!(text.lines().nth(1).unwrap().split('\t').count(), 6);
    assert!(
        text.contains(r"你好 👋\t测试 'quotes'\n\u{1b}[31mX"),
        "{text}"
    );
    assert_eq!(
        json_output(&w.run(&["sessions", "list", "--json"]))[0]["title"],
        name
    );
}

#[test]
fn sessions_list_json_is_stable() {
    let workspace = Workspace::new();
    let path = workspace.project_sessions().join("session.jsonl");
    session_for_cwd(&path, "s1", DATE, 1, &workspace.cwd);
    set_file_mtime(&path, FileTime::from_unix_time(1_767_225_600, 0)).unwrap();
    let first = workspace.run(&["sessions", "list", "--json"]);
    let second = workspace.run(&["sessions", "list", "--json"]);
    code(&first, 0);
    assert_eq!(first.stdout, second.stdout);
    let mut report = json_output(&first);
    report[0]["path"] = "$PROJECT/session.jsonl".into();
    assert_eq!(report[0]["sizeBytes"], fs::metadata(&path).unwrap().len());
    // Normalize only the per-run temp directory in the snapshot byte count.
    let encoded = kiana_json::stringify(&serde_json::json!(&workspace.cwd));
    report[0]["sizeBytes"] =
        (fs::metadata(&path).unwrap().len() - encoded.len() as u64 + 16).into();
    insta::assert_snapshot!("list_json", kiana_json::js_object::stringify(&report));
}

#[test]
fn sessions_list_all_isolates_corrupt_and_unreadable_files() {
    let w = Workspace::new();
    let dir = w.project_sessions();
    session_for_cwd(&dir.join("ok.jsonl"), "s1", DATE, 3, &w.cwd);
    let second = w.agent.join("sessions/--secondary--");
    fs::create_dir_all(&second).unwrap();
    fs::write(second.join("bad.jsonl"), b"junk").unwrap();
    fs::write(second.join("empty.jsonl"), b"").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(second.join("missing"), second.join("unreadable.jsonl")).unwrap();
    assert_eq!(
        json_output(&w.run(&["sessions", "list", "--json"]))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let all = json_output(&w.run(&["sessions", "list", "--all", "--json"]));
    let health: Vec<_> = all
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["health"].as_str().unwrap())
        .collect();
    for expected in ["ok", "fail", "empty"] {
        assert!(health.contains(&expected));
    }
    #[cfg(unix)]
    assert!(health.contains(&"unreadable"));
}

#[test]
fn sessions_doctor_and_repair_respect_read_only_and_backup_contracts() {
    let w = Workspace::new();
    let path = w.project_sessions().join("s.jsonl");
    session(&path, "s1", DATE, 3);
    writeln!(OpenOptions::new().append(true).open(&path).unwrap(), "{{").unwrap();
    let original = fs::read(&path).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let path_arg = path.to_str().unwrap();
    let doctor = w.run(&["sessions", "doctor", path_arg]);
    code(&doctor, 0);
    assert!(String::from_utf8_lossy(&doctor.stdout).contains("WARN"));
    let dry = w.run(&["sessions", "repair", path_arg]);
    code(&dry, 0);
    assert!(String::from_utf8_lossy(&dry.stdout).contains("RemovedMalformedLines"));
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    let backups = || {
        fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .path()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .contains(".bak-")
            })
            .map(|entry| entry.path())
            .collect::<Vec<_>>()
    };
    assert!(backups().is_empty());
    code(
        &w.run(&["sessions", "repair", path_arg, "--apply", "--dry-run"]),
        1,
    );
    code(&w.run(&["sessions", "repair", path_arg, "--apply"]), 0);
    let backup = backups();
    assert_eq!(backup.len(), 1);
    assert_eq!(fs::read(&backup[0]).unwrap(), original);
    let repaired = fs::read(&path).unwrap();
    code(&w.run(&["sessions", "repair", path_arg, "--apply"]), 0);
    assert_eq!(backups(), backup);
    assert_eq!(fs::read(&path).unwrap(), repaired);
}

#[test]
fn sessions_doctor_fails_on_bad_file_or_missing_path() {
    let w = Workspace::new();
    let bad = w.cwd.join("bad.jsonl");
    fs::write(&bad, [0xff, 0xfe]).unwrap();
    for path in [bad, w.cwd.join("missing")] {
        code(&w.run(&["sessions", "doctor", path.to_str().unwrap()]), 1);
    }
}

#[test]
fn sessions_repair_refuses_active_writer() {
    let w = Workspace::new();
    let path = w.project_sessions().join("active.jsonl");
    let mut original = session(&path, "s1", DATE, 3);
    original.extend(b"{\n");
    fs::write(&path, &original).unwrap();
    let lease =
        kiana_session_core::session_writer_lease::SessionWriterLease::acquire(&path).unwrap();
    code(
        &w.run(&["sessions", "repair", path.to_str().unwrap(), "--apply"]),
        1,
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    drop(lease);
}

#[test]
fn sessions_commands_skip_invalid_settings_and_migration() {
    let w = Workspace::new();
    let path = w.project_sessions().join("legacy.jsonl");
    let original = session_for_cwd(&path, "old", DATE, 1, &w.cwd);
    fs::write(w.agent.join("settings.json"), "{").unwrap();
    code(&w.run(&["sessions", "list"]), 0);
    code(&w.run(&["sessions", "doctor"]), 0);
    code(&w.run(&["sessions", "repair"]), 0);
    code(&w.run(&["sessions", "purge", "--apply"]), 1);
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(!w.agent.join("logs").exists());
}

#[test]
fn session_commands_ignore_paths_and_retention_from_untrusted_projects() {
    use kiana_config::trust::manager::ProjectTrustStore;

    let workspace = Workspace::new();
    let local = workspace.project_sessions().join("local.jsonl");
    let old = old_session(&workspace, "old");
    let old_bytes = fs::read(&old).unwrap();
    let victim = workspace.root().join("victim").join("victim.jsonl");
    for (path, id) in [(&local, "local"), (&victim, "victim")] {
        let mut bytes = session_for_cwd(path, id, DATE, 3, &workspace.cwd);
        bytes.extend(b"{\n");
        fs::write(path, bytes).unwrap();
    }
    let victim_bytes = fs::read(&victim).unwrap();
    let project_config = workspace.cwd.join(".kiana/settings.json");
    fs::create_dir(project_config.parent().unwrap()).unwrap();
    fs::write(
        project_config,
        kiana_json::stringify(&serde_json::json!({
            "sessionDir": victim.parent().unwrap(),
            "sessionRetention": {"cleanupPeriodDays": 0, "trashFirst": false},
        })),
    )
    .unwrap();

    let list = || json_output(&workspace.run(&["sessions", "list", "--json"]));
    assert_eq!(list().as_array().unwrap().len(), 2);
    let store = ProjectTrustStore::new(workspace.agent.to_str().unwrap());
    store
        .set(workspace.cwd.to_str().unwrap(), Some(true))
        .unwrap();
    assert_eq!(list()[0]["path"], victim.to_str().unwrap());
    fs::write(store.trust_path(), "invalid trust record").unwrap();

    assert_eq!(list().as_array().unwrap().len(), 2);
    let doctor = workspace.run(&["sessions", "doctor"]);
    code(&doctor, 0);
    let doctor_output = String::from_utf8(doctor.stdout).unwrap();
    assert!(doctor_output.contains(local.to_str().unwrap()));
    assert!(!doctor_output.contains(victim.to_str().unwrap()));
    let repair = workspace.run(&["sessions", "repair", "--apply"]);
    code(&repair, 0);
    assert!(
        String::from_utf8(repair.stdout)
            .unwrap()
            .contains(local.to_str().unwrap())
    );
    assert!(!fs::read(&local).unwrap().ends_with(b"{\n"));
    let stats = workspace.run(&["stats", "--no-cache", "--json"]);
    code(&stats, 0);
    assert_eq!(json_output(&stats)["sessions"], 2);
    let purge = workspace.run(&["sessions", "purge", "--apply"]);
    code(&purge, 0);
    let root = workspace.agent.join("sessions");
    let archive = fs::read_dir(root.join(".trash"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(!old.exists());
    assert_eq!(
        fs::read(archive.join(old.strip_prefix(root).unwrap())).unwrap(),
        old_bytes
    );
    assert_eq!(fs::read(victim).unwrap(), victim_bytes);
}

#[test]
fn sessions_subcommand_help() {
    let w = Workspace::new();
    let output = w.run(&["sessions", "--help"]);
    code(&output, 0);
    assert_eq!(output.stdout, include_bytes!("golden/sessions_help.txt"));
    code(&w.run(&["sessions", "wrong"]), 1);
    assert_eq!(w.run(&["sessions", "list"]).stdout, b"No sessions\n");
}

fn old_session(workspace: &Workspace, name: &str) -> std::path::PathBuf {
    let path = workspace.project_sessions().join(format!("{name}.jsonl"));
    session_for_cwd(&path, name, DATE, 3, &workspace.cwd);
    set_file_mtime(&path, FileTime::from_unix_time(1_000, 0)).unwrap();
    path
}

#[test]
fn sessions_purge_applies_retention_and_keeps_named_sessions() {
    let w = Workspace::new();
    let old = old_session(&w, "old");
    let keep = old_session(&w, "keep");
    let original = fs::read(&old).unwrap();
    fs::write(
        w.agent.join("settings.json"),
        r#"{"sessionRetention":{"cleanupPeriodDays":1,"keepNamed":["keep"]}}"#,
    )
    .unwrap();
    let dry = w.run(&["sessions", "purge"]);
    code(&dry, 0);
    assert!(String::from_utf8_lossy(&dry.stdout).contains("Would purge"));
    assert_eq!(fs::read(&old).unwrap(), original);
    let applied = w.run(&["sessions", "purge", "--apply"]);
    code(&applied, 0);
    assert_eq!(
        String::from_utf8_lossy(&applied.stdout)
            .lines()
            .filter(|line| line.starts_with("Moved "))
            .count(),
        1
    );
    assert!(!old.exists());
    assert!(keep.exists());
    let root = w.agent.join("sessions");
    let archived = fs::read_dir(root.join(".trash"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(
        fs::read(archived.join(old.strip_prefix(root).unwrap())).unwrap(),
        original
    );
    let list = json_output(&w.run(&["sessions", "list", "--all", "--json"]));
    assert_eq!(list.as_array().unwrap().len(), 1);
    code(&w.run(&["sessions", "purge", "--apply"]), 0);
}

#[test]
fn sessions_purge_cleans_old_output_files_and_skips_in_use_files() {
    let w = Workspace::new();
    let outputs = w.agent.join("outputs");
    fs::create_dir_all(&outputs).unwrap();

    let mut old = kiana_core::output_files::create_bounded_output_file_in(
        &outputs,
        "kiana-bash",
        ".log",
        1024,
    )
    .unwrap();
    old.write_all(b"old").unwrap();
    old.finish().unwrap();
    let old_path = old.path().to_path_buf();
    drop(old);
    set_file_mtime(&old_path, FileTime::from_unix_time(1_000, 0)).unwrap();

    let mut locked = kiana_core::output_files::create_bounded_output_file_in(
        &outputs,
        "kiana-bash",
        ".log",
        1024,
    )
    .unwrap();
    locked.write_all(b"live").unwrap();
    locked.finish().unwrap();
    let locked_path = locked.path().to_path_buf();
    set_file_mtime(&locked_path, FileTime::from_unix_time(1_000, 0)).unwrap();

    let recent = kiana_core::output_files::create_bounded_output_file_in(
        &outputs,
        "kiana-bash",
        ".log",
        1024,
    )
    .unwrap();
    let recent_path = recent.path().to_path_buf();
    drop(recent);

    fs::write(
        w.agent.join("settings.json"),
        r#"{"sessionRetention":{"cleanupPeriodDays":1}}"#,
    )
    .unwrap();

    let purge = w.run(&["sessions", "purge", "--apply"]);
    code(&purge, 0);
    assert!(!old_path.exists());
    assert!(locked_path.exists());
    assert!(recent_path.exists());

    drop(locked);
    let purge = w.run(&["sessions", "purge", "--apply"]);
    code(&purge, 0);
    assert!(!locked_path.exists());
    assert!(recent_path.exists());
    let _ = fs::remove_file(recent_path);
}

#[test]
fn stats_and_purge_share_the_session_directory_override() {
    let workspace = Workspace::new();
    let configured = workspace.root().join("configured");
    let overridden = workspace.root().join("overridden");
    let configured_session = configured.join("configured.jsonl");
    let overridden_session = overridden.join("overridden.jsonl");
    session(&configured_session, "configured", DATE, 1);
    session(&overridden_session, "overridden", DATE, 1);
    set_file_mtime(&overridden_session, FileTime::from_unix_time(1_000, 0)).unwrap();
    fs::write(
        workspace.agent.join("settings.json"),
        kiana_json::stringify(&serde_json::json!({
            "sessionDir": configured,
            "sessionRetention": {"cleanupPeriodDays": 1},
        })),
    )
    .unwrap();

    let from_config = workspace.run(&["stats", "--no-cache", "--json"]);
    code(&from_config, 0);
    assert_eq!(json_output(&from_config)["sessions"], 1);
    let output = ops_support::run(
        workspace
            .command()
            .env("KIANA_CODING_AGENT_SESSION_DIR", &overridden)
            .args(["sessions", "purge", "--apply"]),
    );
    code(&output, 0);
    assert!(!overridden_session.exists());
    assert!(configured_session.exists());
}

#[test]
fn sessions_purge_locked_returns_quickly() {
    let w = Workspace::new();
    let old = old_session(&w, "old");
    let _lock = FileLock::try_acquire_exclusive(w.agent.join("sessions/.maintenance.lock"))
        .unwrap()
        .unwrap();
    let start = std::time::Instant::now();
    let skipped = w.run(&["sessions", "purge", "--apply"]);
    code(&skipped, 0);
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(String::from_utf8_lossy(&skipped.stdout).contains("skipped"));
    assert!(old.exists());
}

#[cfg(unix)]
#[test]
fn sessions_purge_crash_preserves_every_session() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    let w = Workspace::new();
    let initial: Vec<_> = (0..100)
        .map(|index| {
            let path = old_session(&w, &format!("s-{index:03}"));
            let bytes = fs::read(&path).unwrap();
            (path, bytes)
        })
        .collect();
    let mut child = w
        .command()
        .args(["sessions", "purge", "--apply"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let (send, receive) = std::sync::mpsc::channel();
    let reader_thread = std::thread::spawn(move || {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        send.send(line).unwrap();
    });
    let line = receive.recv_timeout(Duration::from_secs(10));
    let _ = child.kill();
    child.wait().unwrap();
    reader_thread.join().unwrap();
    assert!(line.unwrap().starts_with("Moved "));
    let root = w.agent.join("sessions");
    let archive = fs::read_dir(root.join(".trash"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    for (path, bytes) in initial {
        let archived = archive.join(path.strip_prefix(&root).unwrap());
        assert_ne!(path.exists(), archived.exists());
        assert_eq!(
            fs::read(if path.exists() { path } else { archived }).unwrap(),
            bytes
        );
    }
    code(&w.run(&["sessions", "purge", "--apply"]), 0);
}

#[test]
fn headless_does_not_enable_checkpoints() {
    let w = Workspace::new();
    code(&w.run(&["--mode", "rpc", "--no-session"]), 0);
    assert!(!w.agent.join("continuity/checkpoints").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn interactive_and_serve_default_to_checkpoints_and_work_receipts() {
    use kiana_coding_agent::app::default_interactive_continuity;
    use kiana_config::trust::project_trust::AppMode;
    use std::process::Stdio;

    let w = Workspace::new();
    let interactive =
        default_interactive_continuity(AppMode::Interactive, false, false, false, &w.agent)
            .expect("interactive mode must default to continuity");
    assert!(interactive.checkpoints);
    assert!(!interactive.execution);
    assert!(interactive.background);
    assert!(interactive.work);
    assert!(interactive.acceptance);
    assert_eq!(interactive.state_dir, w.agent.join("continuity"));
    assert!(default_interactive_continuity(AppMode::Rpc, false, false, false, &w.agent).is_none());
    assert!(
        default_interactive_continuity(AppMode::Print, false, false, false, &w.agent).is_none()
    );
    assert!(default_interactive_continuity(AppMode::Json, false, false, false, &w.agent).is_none());
    let serve = default_interactive_continuity(AppMode::Rpc, true, false, false, &w.agent)
        .expect("serve mode must default to continuity");
    assert!(serve.work && serve.acceptance && serve.background);
    let pm =
        default_interactive_continuity(AppMode::Interactive, true, false, false, &w.agent).unwrap();
    assert!(pm.work && pm.acceptance && pm.background && !pm.execution);

    let kiana = w.command();
    let mut pty = std::process::Command::new("script");
    pty.args(["-q", "-e", "-c"])
        .arg(format!(
            "'{}' --no-session --trust-project",
            env!("CARGO_BIN_EXE_kiana").replace('\'', "'\\''")
        ))
        .arg("/dev/null")
        .current_dir(&w.cwd)
        .env_clear()
        .envs(
            kiana
                .get_envs()
                .filter_map(|(key, value)| value.map(|value| (key, value))),
        )
        .env("KIANA_STARTUP_BENCHMARK", "1")
        .stdin(Stdio::null());
    let output = ops_support::run(&mut pty);
    code(&output, 0);
    let continuity = w.agent.join("continuity");
    for dir in ["executions", "background", "work", "acceptance"] {
        assert!(!continuity.join(dir).exists());
    }
}

#[test]
fn project_list_and_repairs_check_the_header_even_when_default_directories_collide() {
    let w = Workspace::new();
    let local = w.root().join("a-b");
    let other = w.root().join("a/b");
    fs::create_dir_all(&local).unwrap();
    fs::create_dir_all(&other).unwrap();
    let sessions = kiana_session_core::session_manager::get_default_session_dir_path(
        local.to_str().unwrap(),
        w.agent.to_str().unwrap(),
    );
    let local_file = std::path::Path::new(&sessions).join("local.jsonl");
    let foreign_file = std::path::Path::new(&sessions).join("foreign.jsonl");
    session_for_cwd(&local_file, "local", DATE, 3, &local);
    let mut foreign = session_for_cwd(&foreign_file, "foreign", DATE, 3, &other);
    foreign.extend(b"{\n");
    fs::write(&foreign_file, &foreign).unwrap();
    let invoke = |args: &[&str]| ops_support::run(w.command().current_dir(&local).args(args));
    let list = json_output(&invoke(&["sessions", "list", "--json"]));
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["id"], "local");
    let all = json_output(&invoke(&["sessions", "list", "--all", "--json"]));
    assert_eq!(all.as_array().unwrap().len(), 2);
    let diagnosis = invoke(&["sessions", "doctor"]);
    code(&diagnosis, 0);
    assert!(!String::from_utf8_lossy(&diagnosis.stdout).contains("foreign.jsonl"));
    code(&invoke(&["sessions", "repair", "--apply"]), 0);
    assert_eq!(fs::read(foreign_file).unwrap(), foreign);
}

#[test]
fn second_window_gets_chinese_handoff_error_without_path_or_english_busy() {
    let w = Workspace::new();
    let path = w.project_sessions().join("shared.jsonl");
    session_for_cwd(&path, "shared", DATE, 3, &w.cwd);
    let _lease = SessionWriterLease::acquire(&path).unwrap();
    let path_arg = path.to_str().unwrap();
    let cwd_arg = w.cwd.to_string_lossy().to_string();
    for args in [
        vec!["--session", path_arg],
        vec!["--session-id", "shared"],
        vec!["--continue"],
    ] {
        let output = w.run(&args);
        code(&output, 1);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("正在另一个窗口使用"), "{args:?}: {stderr}");
        assert!(stderr.contains("当前不是交互终端"), "{args:?}: {stderr}");
        assert!(
            !stderr.contains("Session file is busy"),
            "{args:?}: {stderr}"
        );
        assert!(!stderr.contains(path_arg), "{args:?}: {stderr}");
        assert!(!stderr.contains(&cwd_arg), "{args:?}: {stderr}");
    }
}

#[test]
fn legacy_print_entry_migrates_and_preserves_backup_without_claiming_another_window() {
    let w = Workspace::new();
    let path = w.project_sessions().join("legacy-print.jsonl");
    let original = session_for_cwd(&path, "legacy-print", DATE, 3, &w.cwd);
    let output = w.run(&["--session", path.to_str().unwrap(), "-p", "/cost"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("正在另一个窗口使用"), "{stderr}");
    let migrated = fs::read_to_string(&path).unwrap();
    assert!(migrated.contains("\"version\":4"), "{migrated}");
    assert!(migrated.contains("fixture"));
    let backup = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .flatten()
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("legacy-print.jsonl.bak-")
        })
        .unwrap();
    assert_eq!(fs::read(backup.path()).unwrap(), original);
}

#[cfg(target_os = "linux")]
#[test]
fn legacy_terminal_entry_migrates_without_handoff_prompt() {
    use std::process::Stdio;
    let w = Workspace::new();
    let path = w.project_sessions().join("legacy-terminal.jsonl");
    let original = session_for_cwd(&path, "legacy-terminal", DATE, 3, &w.cwd);
    let command = w.command();
    let quote = |text: &str| format!("'{}'", text.replace('\'', "'\\''"));
    let mut pty = std::process::Command::new("script");
    pty.args(["-q", "-e", "-c"])
        .arg(format!(
            "{} --session {} --trust-project",
            quote(env!("CARGO_BIN_EXE_kiana")),
            quote(path.to_str().unwrap())
        ))
        .arg("/dev/null")
        .current_dir(&w.cwd)
        .env_clear()
        .envs(
            command
                .get_envs()
                .filter_map(|(key, value)| value.map(|value| (key, value))),
        )
        .env("KIANA_STARTUP_BENCHMARK", "1")
        .stdin(Stdio::null());
    let output = ops_support::run(&mut pty);
    let shown = String::from_utf8_lossy(&output.stdout);
    assert!(!shown.contains("正在另一个窗口使用"), "{shown}");
    let migrated = fs::read_to_string(&path).unwrap();
    assert!(migrated.contains("\"version\":4"));
    assert!(migrated.contains("fixture"));
    let backup = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .flatten()
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("legacy-terminal.jsonl.bak-")
        })
        .unwrap();
    assert_eq!(fs::read(backup.path()).unwrap(), original);
}
