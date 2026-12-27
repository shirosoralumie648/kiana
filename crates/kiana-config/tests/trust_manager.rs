//! `core/trust-manager.ts` 的测试移植（2 条），另加 trust.json 的字节格式断言。

use std::fs;
use std::path::Path;
use std::sync::Mutex;

use kiana_config::trust::manager::{
    PROJECT_INSTRUCTION_FILE_CANDIDATES, ProjectTrustStore, ProjectTrustUpdate,
    TRUST_REQUIRING_PROJECT_CONFIG_RESOURCES, get_project_trust_options,
    has_trust_requiring_project_resources, normalize_cwd, render_trust_store_json,
};
use tempfile::TempDir;

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// HOME 覆盖的 RAII guard（panic 时也恢复）。
struct HomeGuard {
    original: Option<String>,
}

impl HomeGuard {
    fn set(value: &str) -> Self {
        let original = std::env::var("HOME").ok();
        // SAFETY: 测试内串行持有 ENV_LOCK；integration test 二进制内没有其他 HOME 读者。
        unsafe { std::env::set_var("HOME", value) };
        Self { original }
    }
}

impl Drop for HomeGuard {
    fn drop(&mut self) {
        match &self.original {
            Some(value) => unsafe { std::env::set_var("HOME", value) },
            None => unsafe { std::env::remove_var("HOME") },
        }
    }
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// stores decisions and inherits from parent directories
#[test]
fn stores_decisions_and_inherits_from_parent_directories() {
    let temp_dir = TempDir::new().unwrap();
    let agent_dir = temp_dir.path().join("agent");
    let cwd = temp_dir.path().join("project");
    fs::create_dir_all(&agent_dir).unwrap();
    fs::create_dir_all(&cwd).unwrap();

    let store = ProjectTrustStore::new(&path_string(&agent_dir));
    let parent_dir = temp_dir.path().join("trusted-parent");
    let child_dir = parent_dir.join("project");
    fs::create_dir_all(&child_dir).unwrap();

    assert_eq!(store.get(&path_string(&child_dir)).unwrap(), None);
    store.set(&path_string(&parent_dir), Some(true)).unwrap();
    assert_eq!(store.get(&path_string(&child_dir)).unwrap(), Some(true));
    store.set(&path_string(&child_dir), Some(false)).unwrap();
    assert_eq!(store.get(&path_string(&child_dir)).unwrap(), Some(false));
    store.set(&path_string(&child_dir), None).unwrap();
    assert_eq!(store.get(&path_string(&child_dir)).unwrap(), Some(true));

    // getEntry 返回决定所在目录。
    let entry = store
        .get_entry(&path_string(&child_dir))
        .unwrap()
        .expect("inherited entry");
    assert_eq!(entry.path, normalize_cwd(&path_string(&parent_dir)));
    assert!(entry.decision);
}

/// trust.json 的字节格式：键按 JS UTF-16 码元排序、2 空格缩进、末尾换行。
#[test]
fn writes_trust_json_with_sorted_keys_and_trailing_newline() {
    let temp_dir = TempDir::new().unwrap();
    let agent_dir = temp_dir.path().join("agent");
    fs::create_dir_all(&agent_dir).unwrap();
    let store = ProjectTrustStore::new(&path_string(&agent_dir));

    let root = temp_dir.path().join("z-root");
    let other = temp_dir.path().join("a-other");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&other).unwrap();

    store
        .set_many(&[
            ProjectTrustUpdate {
                path: path_string(&root),
                decision: Some(true),
            },
            ProjectTrustUpdate {
                path: path_string(&other),
                decision: Some(false),
            },
        ])
        .unwrap();

    let written = fs::read_to_string(store.trust_path()).unwrap();
    assert!(written.ends_with('\n'));
    // 2 空格缩进 + 合法 JSON + 两个布尔值。
    let parsed: serde_json::Value = serde_json::from_str(&written).unwrap();
    let object = parsed.as_object().unwrap();
    assert_eq!(object.len(), 2);
    assert!(object.values().all(serde_json::Value::is_boolean));

    // 键按 JS 默认字符串排序（UTF-16 码元）。
    let keys: Vec<String> = object.keys().cloned().collect();
    let mut sorted = keys.clone();
    sorted.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
    assert_eq!(keys, sorted, "keys must be JS-sorted");
}

#[test]
fn trust_file_reads_legacy_bytes_and_replaces_them_atomically() {
    use std::io::{Read, Write};

    let temp_dir = TempDir::new().unwrap();
    let store = ProjectTrustStore::new(&path_string(temp_dir.path()));
    let cwd = path_string(&temp_dir.path().join("project"));
    let key = kiana_json::stringify_native(&serde_json::json!(normalize_cwd(&cwd)));
    let original = format!("{{{key}:false}}");
    fs::File::create(store.trust_path())
        .unwrap()
        .write_all(original.as_bytes())
        .unwrap();
    assert_eq!(store.get(&cwd).unwrap(), Some(false));
    let mut old_file = fs::File::open(store.trust_path()).unwrap();

    store.set(&cwd, Some(true)).unwrap();

    let mut old_content = String::new();
    old_file.read_to_string(&mut old_content).unwrap();
    assert_eq!(old_content, original);
    assert_eq!(
        fs::read_to_string(store.trust_path()).unwrap(),
        render_trust_store_json(&[(normalize_cwd(&cwd), Some(true))])
    );
    assert_eq!(store.get(&cwd).unwrap(), Some(true));
    let mut files: Vec<_> = fs::read_dir(temp_dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    files.sort();
    assert_eq!(files, ["trust.json", "trust.json.lockfile"]);
}

#[test]
fn trust_file_keeps_all_ten_concurrent_updates_without_temporary_files() {
    use std::sync::Barrier;
    use std::thread;

    const WRITERS: usize = 10;
    let temp_dir = TempDir::new().unwrap();
    let agent = path_string(temp_dir.path());
    let projects: Vec<_> = (0..WRITERS)
        .map(|id| path_string(&temp_dir.path().join(format!("project-{id}"))))
        .collect();
    let start = Barrier::new(WRITERS);
    thread::scope(|scope| {
        for cwd in &projects {
            let store = ProjectTrustStore::new(&agent);
            let start = &start;
            scope.spawn(move || {
                start.wait();
                store.set(cwd, Some(true)).unwrap();
            });
        }
    });

    let text = fs::read_to_string(temp_dir.path().join("trust.json")).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
    let entries = parsed.as_object().unwrap();
    assert_eq!(entries.len(), WRITERS);
    for cwd in &projects {
        assert_eq!(entries[&normalize_cwd(cwd)], true);
    }
    let mut files: Vec<_> = fs::read_dir(temp_dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    files.sort();
    assert_eq!(files, ["trust.json", "trust.json.lockfile"]);
}

#[cfg(unix)]
#[test]
fn trust_file_refuses_symbolic_links() {
    use std::os::unix::fs::symlink;

    let temp_dir = TempDir::new().unwrap();
    let store = ProjectTrustStore::new(&path_string(temp_dir.path()));
    let cwd = path_string(&temp_dir.path().join("project"));
    let referent = temp_dir.path().join("outside.json");
    fs::write(&referent, b"{}").unwrap();
    symlink(&referent, store.trust_path()).unwrap();

    assert!(store.get(&cwd).is_err());
    assert!(store.set(&cwd, Some(true)).is_err());
    assert_eq!(fs::read(&referent).unwrap(), b"{}");
    assert_eq!(fs::read_link(store.trust_path()).unwrap(), referent);
    assert!(temp_dir.path().join("trust.json.lockfile").is_file());
    assert_eq!(fs::read_dir(temp_dir.path()).unwrap().count(), 3);
}

/// detects trust-requiring project resources
#[test]
fn detects_trust_requiring_project_resources() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp_dir = TempDir::new().unwrap();
    let cwd = temp_dir.path().join("project");
    fs::create_dir_all(&cwd).unwrap();
    let _home = HomeGuard::set(&path_string(temp_dir.path()));

    fs::create_dir_all(temp_dir.path().join(".kiana").join("agent")).unwrap();
    fs::create_dir_all(temp_dir.path().join(".agents").join("skills")).unwrap();
    assert!(!has_trust_requiring_project_resources(&path_string(
        temp_dir.path()
    )));
    assert!(!has_trust_requiring_project_resources(&path_string(&cwd)));

    fs::write(temp_dir.path().join(".kiana").join("settings.json"), "{}").unwrap();
    assert!(has_trust_requiring_project_resources(&path_string(
        temp_dir.path()
    )));
    fs::remove_file(temp_dir.path().join(".kiana").join("settings.json")).unwrap();

    fs::create_dir_all(cwd.join(".kiana")).unwrap();
    fs::write(cwd.join(".kiana").join("settings.json"), "{}").unwrap();
    assert!(has_trust_requiring_project_resources(&path_string(&cwd)));

    fs::remove_dir_all(cwd.join(".kiana")).unwrap();
    fs::create_dir_all(cwd.join(".agents").join("skills")).unwrap();
    assert!(has_trust_requiring_project_resources(&path_string(&cwd)));

    fs::remove_dir_all(cwd.join(".agents")).unwrap();
    assert!(!has_trust_requiring_project_resources(&path_string(&cwd)));

    let agents = cwd.join(".kiana").join("agents");
    fs::create_dir_all(&agents).unwrap();
    assert!(has_trust_requiring_project_resources(&path_string(&cwd)));

    fs::write(agents.join("x.md"), "# 模拟项目代理").unwrap();
    assert!(has_trust_requiring_project_resources(&path_string(&cwd)));
    assert_eq!(TRUST_REQUIRING_PROJECT_CONFIG_RESOURCES.len(), 12);
    assert!(TRUST_REQUIRING_PROJECT_CONFIG_RESOURCES.contains(&"agents"));
}

/// 主目录里的个人记忆是 Kiana 自己建的，不能拿它来问“信任这个项目吗”。
#[test]
fn personal_memory_in_the_home_directory_is_not_a_project_resource() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp_dir = TempDir::new().unwrap();
    let home = path_string(temp_dir.path());
    let _home = HomeGuard::set(&home);
    let config = temp_dir.path().join(".kiana");

    fs::create_dir_all(config.join("memory")).unwrap();
    assert!(!has_trust_requiring_project_resources(&home));
    // 其它会影响行为的东西照旧要问，别的目录里的 memory 也照旧。
    fs::create_dir(config.join("commands")).unwrap();
    assert!(has_trust_requiring_project_resources(&home));
    let project = temp_dir.path().join("project");
    fs::create_dir_all(project.join(".kiana/memory")).unwrap();
    assert!(has_trust_requiring_project_resources(&path_string(
        &project
    )));
}

#[test]
fn trust_gate_detects_each_local_settings_memory_and_legacy_commands_resource() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp_dir = TempDir::new().unwrap();
    let _home = HomeGuard::set(&path_string(temp_dir.path()));

    for resource in ["settings.local.json", "memory", "commands"] {
        let cwd = temp_dir.path().join(resource);
        let config = cwd.join(".kiana");
        fs::create_dir_all(&config).unwrap();
        let cwd = path_string(&cwd);
        assert!(!has_trust_requiring_project_resources(&cwd));
        if resource == "settings.local.json" {
            fs::write(config.join(resource), "{}").unwrap();
        } else {
            fs::create_dir(config.join(resource)).unwrap();
        }
        assert!(has_trust_requiring_project_resources(&cwd), "{resource}");
    }
}

#[test]
fn detects_claude_agents_in_the_project_directory() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp_dir = TempDir::new().unwrap();
    let _home = HomeGuard::set(&path_string(temp_dir.path()));
    let project = temp_dir.path().join("project");
    let agents = project.join(".claude/agents");
    let child = project.join("child");
    fs::create_dir_all(&child).unwrap();
    assert!(!has_trust_requiring_project_resources(&path_string(
        &project
    )));

    fs::create_dir_all(&agents).unwrap();
    fs::write(agents.join("example.md"), "# Example agent").unwrap();

    assert!(has_trust_requiring_project_resources(&path_string(
        &project
    )));
    assert!(!has_trust_requiring_project_resources(&path_string(&child)));
}

#[test]
fn detects_project_instruction_files_as_trust_requiring() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp_dir = TempDir::new().unwrap();
    let _home = HomeGuard::set(&path_string(temp_dir.path()));
    assert!(
        !has_trust_requiring_project_resources(&path_string(temp_dir.path())),
        "测试前提：临时目录及其真实祖先（含 TMPDIR）必须没有指令候选文件或其他信任触发资源"
    );

    let parent = temp_dir.path().join("root").join("parent");
    let cwd = parent.join("child");
    fs::create_dir_all(&cwd).unwrap();
    let cwd_string = path_string(&cwd);

    for name in PROJECT_INSTRUCTION_FILE_CANDIDATES {
        let file = cwd.join(name);
        fs::write(&file, "# 模拟项目指令").unwrap();
        assert!(has_trust_requiring_project_resources(&cwd_string), "{name}");
        fs::remove_file(file).unwrap();
    }

    let parent_instruction = parent.join("AGENTS.md");
    fs::write(&parent_instruction, "# 模拟父目录指令").unwrap();
    assert!(has_trust_requiring_project_resources(&cwd_string));
    fs::remove_file(parent_instruction).unwrap();

    let same_name_dir = cwd.join("AGENTS.md");
    fs::create_dir(&same_name_dir).unwrap();
    assert!(!has_trust_requiring_project_resources(&cwd_string));
    fs::remove_dir(same_name_dir).unwrap();

    let readme = cwd.join("README.md");
    fs::write(&readme, "# 项目说明").unwrap();
    assert!(!has_trust_requiring_project_resources(&cwd_string));
    fs::remove_file(readme).unwrap();

    fs::write(temp_dir.path().join("AGENTS.md"), "# 模拟用户主目录指令").unwrap();
    assert!(has_trust_requiring_project_resources(&cwd_string));
}

#[test]
fn project_instruction_candidates_are_frozen() {
    assert_eq!(
        PROJECT_INSTRUCTION_FILE_CANDIDATES,
        [
            "AGENTS.override.md",
            "AGENTS.md",
            "AGENTS.MD",
            "CLAUDE.md",
            "CLAUDE.MD",
        ]
    );
}

/// trust.json 的渲染字节与 TS `writeTrustFile` 一致（黄金测试；含 UTF-16 排序）。
///
/// fixture 由 `/home/ctyun/kiana-work/scratch/kiana-config__auth-trust/gen-fixtures.mjs` 生成。
#[test]
fn renders_trust_json_matching_ts_golden_fixtures() {
    let cases: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("fixtures/trust/trust-json-cases.json")).unwrap();
    for case in cases {
        let entries: Vec<(String, Option<bool>)> = case["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                let key = entry[0].as_str().unwrap().to_string();
                let decision = match &entry[1] {
                    serde_json::Value::Bool(value) => Some(*value),
                    serde_json::Value::Null => None,
                    other => panic!("unexpected decision {other:?}"),
                };
                (key, decision)
            })
            .collect();
        assert_eq!(
            render_trust_store_json(&entries),
            case["expected"].as_str().unwrap(),
            "case: {}",
            case["name"]
        );
    }
}

/// trust.json 的解析错误文案：V8 JSON.parse + `JSON.stringify(key)` 转义。
#[test]
fn reports_v8_json_parse_errors_for_trust_store() {
    let temp_dir = TempDir::new().unwrap();
    let agent_dir = temp_dir.path().join("agent");
    fs::create_dir_all(&agent_dir).unwrap();
    let store = ProjectTrustStore::new(&path_string(&agent_dir));
    let cwd = temp_dir.path().join("project");
    fs::create_dir_all(&cwd).unwrap();
    store.set(&path_string(&cwd), Some(true)).unwrap();
    let trust_path = store.trust_path().to_string();

    for (content, expected) in [
        (
            "{oops",
            "Expected property name or '}' in JSON at position 1 (line 1 column 2)",
        ),
        ("", "Unexpected end of JSON input"),
        (
            "{} x",
            "Unexpected non-whitespace character after JSON at position 3 (line 1 column 4)",
        ),
    ] {
        fs::write(&trust_path, content).unwrap();
        let error = store.get(&path_string(&cwd)).unwrap_err();
        assert_eq!(
            error.message,
            format!("Failed to read trust store {trust_path}: {expected}"),
            "content: {content:?}"
        );
    }

    // 非法值：键按 JSON.stringify 加引号并转义。
    fs::write(&trust_path, r#"{"a\"b":5}"#).unwrap();
    let error = store.get(&path_string(&cwd)).unwrap_err();
    assert_eq!(
        error.message,
        format!(
            "Invalid trust store {trust_path}: value for \"a\\\"b\" must be true, false, or null"
        )
    );

    // trust.json 是目录：EISDIR 的 read 阶段文案不带 path。
    fs::remove_file(&trust_path).unwrap();
    fs::create_dir(&trust_path).unwrap();
    let error = store.get(&path_string(&cwd)).unwrap_err();
    assert_eq!(
        error.message,
        format!(
            "Failed to read trust store {trust_path}: EISDIR: illegal operation on a directory, read"
        )
    );
    fs::remove_dir(&trust_path).unwrap();
}

/// trust.json 的 I/O 错误文案是 Node 风格（`CODE: message, syscall 'path'`）。
#[cfg(unix)]
#[test]
fn reports_node_style_trust_store_io_errors() {
    use std::os::unix::fs::PermissionsExt;

    let temp_dir = TempDir::new().unwrap();
    let agent_dir = temp_dir.path().join("agent");
    fs::create_dir_all(&agent_dir).unwrap();
    let store = ProjectTrustStore::new(&path_string(&agent_dir));
    let cwd = temp_dir.path().join("project");
    fs::create_dir_all(&cwd).unwrap();
    store.set(&path_string(&cwd), Some(true)).unwrap();
    let trust_path = store.trust_path().to_string();

    // 读 EACCES：包裹 `Failed to read trust store {path}: ...`。
    fs::set_permissions(&trust_path, fs::Permissions::from_mode(0o000)).unwrap();
    let error = store.get(&path_string(&cwd)).unwrap_err();
    assert_eq!(
        error.message,
        format!(
            "Failed to read trust store {trust_path}: EACCES: permission denied, open '{trust_path}'"
        )
    );

    // 写 EACCES：原始 Node 文案（不包裹）。
    fs::set_permissions(&trust_path, fs::Permissions::from_mode(0o444)).unwrap();
    let error = store.set(&path_string(&cwd), Some(false)).unwrap_err();
    assert_eq!(
        error.message,
        format!("EACCES: permission denied, open '{trust_path}'")
    );
    fs::set_permissions(&trust_path, fs::Permissions::from_mode(0o644)).unwrap();

    // 父路径是文件：`ENOTDIR: not a directory, mkdir '<dir>'`。
    let blocked = temp_dir.path().join("blocked");
    fs::write(&blocked, "x").unwrap();
    let blocked_agent = blocked.join("agent");
    let store = ProjectTrustStore::new(&path_string(&blocked_agent));
    let error = store.get(&path_string(&cwd)).unwrap_err();
    assert_eq!(
        error.message,
        format!(
            "Failed to read trust store {path}: ENOTDIR: not a directory, open '{path}'",
            path = store.trust_path()
        )
    );
}

/// getProjectTrustOptions 的标签/顺序与 parent 逻辑
#[test]
fn builds_project_trust_options_in_order() {
    let temp_dir = TempDir::new().unwrap();
    let cwd = temp_dir.path().join("a").join("b");
    fs::create_dir_all(&cwd).unwrap();
    let cwd_string = path_string(&cwd);
    let normalized = normalize_cwd(&cwd_string);
    let parent = normalize_cwd(&path_string(cwd.parent().unwrap()));

    let options = get_project_trust_options(&cwd_string, true);
    let labels: Vec<String> = options.iter().map(|option| option.label.clone()).collect();
    assert_eq!(
        labels,
        vec![
            "Trust".to_string(),
            format!("Trust parent folder ({parent})"),
            "Trust (this session only)".to_string(),
            "Do not trust".to_string(),
            "Do not trust (this session only)".to_string(),
        ]
    );
    assert_eq!(options[0].saved_path.as_deref(), Some(normalized.as_str()));
    assert_eq!(options[1].saved_path.as_deref(), Some(parent.as_str()));
    assert_eq!(options[1].updates.len(), 2);
    assert_eq!(options[1].updates[1].decision, None);
    assert_eq!(options[2].updates.len(), 0);
    assert!(!options[3].trusted);
    assert!(!options[4].trusted);

    let without_session = get_project_trust_options(&cwd_string, false);
    assert_eq!(without_session.len(), 3);
    assert_eq!(without_session[2].label, "Do not trust");
}

#[test]
fn reads_the_atomic_snapshot_while_writes_wait_for_the_lock() {
    let temp_dir = TempDir::new().unwrap();
    let agent = temp_dir.path().join("agent");
    let store = ProjectTrustStore::new(&path_string(&agent));
    let cwd = path_string(&temp_dir.path().join("project"));

    assert_eq!(store.get(&cwd).unwrap(), None);
    assert!(!agent.exists());
    store.set(&cwd, Some(false)).unwrap();
    let guard =
        kiana_config::auth::lock::acquire_lock_sync_with_retry(Path::new(store.trust_path()))
            .unwrap();

    assert_eq!(store.get(&cwd).unwrap(), Some(false));
    let error = store.set(&cwd, Some(true)).unwrap_err();
    assert_eq!(error.message, "Lock file is already being held");
    drop(guard);
    store.set(&cwd, Some(true)).unwrap();
    assert_eq!(store.get(&cwd).unwrap(), Some(true));
}

#[test]
fn writes_despite_an_abandoned_nonempty_legacy_lock_directory() {
    let temp_dir = TempDir::new().unwrap();
    let store = ProjectTrustStore::new(&path_string(&temp_dir.path().join("agent")));
    let cwd = path_string(&temp_dir.path().join("project"));

    let legacy_dir = std::path::PathBuf::from(format!("{}.lock", store.trust_path()));
    fs::create_dir_all(&legacy_dir).unwrap();
    let marker = legacy_dir.join(".kiana-lock-touch");
    fs::write(&marker, b"legacy marker").unwrap();

    store.set(&cwd, Some(true)).unwrap();
    assert_eq!(store.get(&cwd).unwrap(), Some(true));
    assert_eq!(fs::read(marker).unwrap(), b"legacy marker");
}

#[test]
fn project_runtime_markers_require_the_existing_trust_decision() {
    let temp = TempDir::new().unwrap();
    let cwd = path_string(temp.path());
    assert!(!has_trust_requiring_project_resources(&cwd));
    let venv = temp.path().join(".venv");
    fs::create_dir(&venv).unwrap();
    assert!(has_trust_requiring_project_resources(&cwd));
    fs::remove_dir(&venv).unwrap();
    fs::write(temp.path().join(".nvmrc"), "22").unwrap();
    assert!(has_trust_requiring_project_resources(&cwd));
    fs::remove_file(temp.path().join(".nvmrc")).unwrap();
    assert!(!has_trust_requiring_project_resources(&cwd));
    for name in [
        ".python-version",
        "pyproject.toml",
        "package.json",
        "rust-toolchain.toml",
        "go.mod",
        ".java-version",
        ".envrc",
    ] {
        let path = temp.path().join(name);
        fs::write(&path, "{}").unwrap();
        assert!(has_trust_requiring_project_resources(&cwd), "{name}");
        fs::remove_file(path).unwrap();
    }
}
