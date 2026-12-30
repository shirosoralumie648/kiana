//! 用隔离的真实 CLI 进程验收单键设置命令、分层诊断、schema 导出和原子写入。

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use kiana_config::settings::PROJECT_NOT_TRUSTED_WRITE_MESSAGE;
use kiana_config::settings::layers::ConfigLayerSource;
use kiana_config::settings::schema_meta::{
    generate_settings_schema, settings_schema_fields, settings_schema_json,
};
use kiana_config::trust::manager::ProjectTrustStore;
use serde_json::{Value, json};

const LIGHT: &str = r#"{"theme":"light"}"#;
const LIGHT_SHA: &str = "sha256:db4a4b6a9f8a6b562294371d4315bb2179f3a13f36c2db630aa6268bc8ecf58c";
const DARK: &str = r#"{"theme":"dark"}"#;
const DARK_SHA: &str = "sha256:0f4f87db4567232a7f1756aa1534ec1314777b39c3bf5209f87cf9739321cddc";
const STAMPED_DARK: &[u8] = include_bytes!("golden/config_cli__set_theme.golden");
const STAMPED_DARK_SHA: &str =
    "sha256:816d064dbb1e12db51adb7fd8cf8cdb39c59afa85ad94323c38759708e8956ff";

struct Workspace {
    _temp: tempfile::TempDir,
    root: PathBuf,
    cwd: PathBuf,
    agent: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let agent = root.join("agent");
        let cwd = root.join("project");
        fs::create_dir_all(cwd.join(".kiana")).unwrap();
        fs::create_dir(&agent).unwrap();
        Self {
            _temp: temp,
            root,
            cwd,
            agent,
        }
    }

    fn user(&self) -> PathBuf {
        self.agent.join("settings.json")
    }

    fn project(&self) -> PathBuf {
        self.cwd.join(".kiana/settings.json")
    }

    fn local(&self) -> PathBuf {
        self.cwd.join(".kiana/settings.local.json")
    }

    fn trust_store(&self) -> ProjectTrustStore {
        ProjectTrustStore::new(self.agent.to_str().unwrap())
    }

    fn trust_project(&self) {
        self.trust_store()
            .set(self.cwd.to_str().unwrap(), Some(true))
            .unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
        command
            .arg("config")
            .args(args)
            .current_dir(&self.cwd)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &self.root)
            .env("XDG_CONFIG_HOME", self.root.join("xdg-config"))
            .env("XDG_DATA_HOME", self.root.join("xdg-data"))
            .env("XDG_CACHE_HOME", self.root.join("xdg-cache"))
            .env("XDG_STATE_HOME", self.root.join("xdg-state"))
            .env("KIANA_CODING_AGENT_DIR", &self.agent)
            .env(
                "KIANA_PACKAGE_DIR",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
            )
            .env("KIANA_OFFLINE", "1")
            .env("KIANA_SKIP_VERSION_CHECK", "1")
            .env("FORCE_COLOR", "0")
            .env("TERM", "dumb")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, args: &[&str], code: i32) -> Output {
        let output = self.command(args).output().unwrap();
        assert_exit(&output, code, args);
        output
    }
}

fn assert_exit(output: &Output, code: i32, args: &[&str]) {
    assert_eq!(
        output.status.code(),
        Some(code),
        "{args:?}: stdout={:?}, stderr={:?}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn json_line(output: &Output) -> Value {
    let stdout = std::str::from_utf8(&output.stdout).unwrap();
    assert!(stdout.ends_with('\n'), "{stdout:?}");
    assert_eq!(stdout.lines().count(), 1, "{stdout:?}");
    let value = serde_json::from_str(stdout).unwrap();
    assert_eq!(stdout, format!("{}\n", kiana_json::stringify(&value)));
    value
}

fn assert_fingerprint(value: &Value) {
    let hex = value.as_str().unwrap().strip_prefix("sha256:").unwrap();
    assert_eq!(hex.len(), 64, "{value}");
    assert!(hex.bytes().all(|c| c.is_ascii_hexdigit()), "{value}");
}

fn assert_fields(value: &Value, expected: &[&str]) {
    let mut fields = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    fields.sort_unstable();
    let mut expected = expected.to_vec();
    expected.sort_unstable();
    assert_eq!(fields, expected);
}

fn assert_no_temporary_files(path: &Path) {
    for entry in fs::read_dir(path.parent().unwrap()).unwrap() {
        let name = entry.unwrap().file_name();
        let name = name.to_string_lossy();
        assert!(!name.contains(".tmp") && !name.contains(".bak"), "{name}");
    }
}

/// 不一致的设置名（点分），失败时直接指出该看哪里。
fn changed_settings(saved: &Value, current: &Value, prefix: &str) -> Vec<String> {
    let keys: BTreeSet<_> = [saved, current]
        .into_iter()
        .filter_map(|schema| schema["properties"].as_object())
        .flat_map(|properties| properties.keys())
        .collect();
    let mut changed = Vec::new();
    for key in keys {
        let (old, new) = (&saved["properties"][key], &current["properties"][key]);
        if old != new {
            let name = format!("{prefix}{key}");
            let nested = changed_settings(old, new, &format!("{name}."));
            changed.extend(if nested.is_empty() {
                vec![name]
            } else {
                nested
            });
        }
    }
    changed
}

#[test]
fn get_reports_value_origin_and_fingerprint() {
    let workspace = Workspace::new();
    fs::write(workspace.user(), LIGHT).unwrap();
    fs::write(workspace.project(), DARK).unwrap();
    workspace.trust_project();

    let merged = workspace.run(&["get", "theme", "--json"], 0);
    assert!(merged.stderr.is_empty());
    assert_eq!(
        json_line(&merged),
        json!({
            "key": "theme", "value": "dark", "origin": "project", "scope": null,
            "file": workspace.project(), "fingerprint": DARK_SHA,
        })
    );
    for scope in ["global", "user"] {
        let user = workspace.run(&["get", "theme", "--json", "--scope", scope], 0);
        assert_eq!(
            json_line(&user),
            json!({
                "key": "theme", "value": "light", "origin": "user", "scope": "global",
                "file": workspace.user(), "fingerprint": LIGHT_SHA,
            })
        );
    }
    let absent = workspace.run(&["get", "nope", "--json"], 0);
    assert_eq!(
        json_line(&absent),
        json!({
            "key": "nope", "value": null, "origin": null, "scope": null,
            "file": null, "fingerprint": null,
        })
    );
    let managed = workspace.run(&["get", "nope", "--scope", "managed", "--json"], 0);
    assert_eq!(
        json_line(&managed),
        json!({
            "key": "nope", "value": null, "origin": null, "scope": "managed",
            "file": null, "fingerprint": null,
        })
    );
    assert_eq!(workspace.run(&["get", "nope"], 0).stdout, b"null\n");
    assert_eq!(workspace.run(&["get", "theme"], 0).stdout, b"dark\n");
}

#[test]
fn set_writes_atomic_bytes_and_returns_fingerprint() {
    let workspace = Workspace::new();
    let path = workspace.project();
    let args = [
        "set",
        "theme",
        "dark",
        "--scope",
        "project",
        "--approve",
        "--json",
    ];
    let done = json_line(&workspace.run(&args, 0));
    assert_eq!(
        done,
        json!({
            "key": "theme", "value": "dark", "scope": "project",
            "fingerprint": STAMPED_DARK_SHA, "modified": true,
        })
    );
    assert_eq!(fs::read(&path).unwrap(), STAMPED_DARK);
    assert_no_temporary_files(&path);
    let earlier = filetime::FileTime::from_unix_time(1_700_000_000, 0);
    filetime::set_file_mtime(&path, earlier).unwrap();
    let done = json_line(&workspace.run(&args, 0));
    assert_eq!(
        done,
        json!({
            "key": "theme", "value": "dark", "scope": "project",
            "fingerprint": STAMPED_DARK_SHA, "modified": false,
        })
    );
    assert_eq!(
        filetime::FileTime::from_last_modification_time(&fs::metadata(&path).unwrap()),
        earlier
    );
    assert_eq!(fs::read(&path).unwrap(), STAMPED_DARK);
    assert_no_temporary_files(&path);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        workspace.run(
            &["set", "theme", "light", "--scope", "project", "--approve"],
            0,
        );
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
}

#[test]
fn set_refuses_read_only_file() {
    let workspace = Workspace::new();
    let path = workspace.project();
    fs::write(&path, LIGHT).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
    }
    #[cfg(not(unix))]
    {
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
    }
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let output = workspace.run(
        &[
            "set",
            "theme",
            "dark",
            "--scope",
            "project",
            "--approve",
            "--json",
        ],
        1,
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("read-only or not a regular file"));
    assert_eq!(json_line(&output)["ok"], false);
    assert_eq!(fs::read_to_string(&path).unwrap(), LIGHT);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
}

#[test]
fn set_rejects_invalid_values_without_writing() {
    let workspace = Workspace::new();
    let path = workspace.user();
    fs::write(&path, LIGHT).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    for (key, value, code, expected) in [
        ("theme", "123", "invalid-type", "字符串"),
        (
            "transport",
            "carrier-pigeon",
            "invalid-value",
            "websocket-cached",
        ),
        ("permissons.allow", "[]", "unknown-field", "permissions"),
    ] {
        let output = workspace.run(&["set", key, value, "--json"], 1);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(code), "{stderr}");
        assert!(stderr.contains(expected), "{stderr}");
        let error = json_line(&output);
        assert_eq!(error["ok"], false);
        assert_eq!(error["code"], code);
        assert_eq!(fs::read_to_string(&path).unwrap(), LIGHT);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    }
    let current = workspace.run(&["get", "theme", "--scope", "global", "--json"], 0);
    assert_eq!(json_line(&current)["fingerprint"], LIGHT_SHA);

    let string = workspace.run(&["set", "trackingId", "123", "--string", "--json"], 0);
    assert_eq!(json_line(&string)["value"], "123");
    let explicit = workspace.run(
        &[
            "set",
            "trackingId",
            "123",
            "--json-value",
            r#""123""#,
            "--json",
        ],
        0,
    );
    assert_eq!(json_line(&explicit)["value"], "123");
    let explicit = workspace.run(
        &["set", "trackingId", "--json-value", r#""456""#, "--json"],
        0,
    );
    assert_eq!(json_line(&explicit)["value"], "456");
}

#[test]
fn set_with_stale_fingerprint_fails_with_conflict() {
    let workspace = Workspace::new();
    let path = workspace.project();
    workspace.trust_project();
    fs::write(&path, LIGHT).unwrap();
    let get = ["get", "theme", "--scope", "project", "--json"];
    let first = json_line(&workspace.run(&get, 0));
    assert_eq!(first["fingerprint"], LIGHT_SHA);
    fs::write(&path, DARK).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let set = |value, fingerprint, code| {
        json_line(&workspace.run(
            &[
                "set",
                "theme",
                value,
                "--scope",
                "project",
                "--json",
                "--expected-fingerprint",
                fingerprint,
            ],
            code,
        ))
    };
    assert_eq!(
        set("other", first["fingerprint"].as_str().unwrap(), 3),
        json!({"ok": false, "code": "config_conflict", "expected": LIGHT_SHA, "actual": DARK_SHA})
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), DARK);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    let matched = set("light", DARK_SHA.strip_prefix("sha256:").unwrap(), 0);
    assert_eq!(matched["modified"], true);
    assert_eq!(matched["value"], "light");
    let actual = matched["fingerprint"].as_str().unwrap();
    assert_eq!(
        set("dark", "none", 3),
        json!({"ok": false, "code": "config_conflict", "expected": null, "actual": actual})
    );

    fs::remove_file(&path).unwrap();
    assert!(json_line(&workspace.run(&get, 0))["fingerprint"].is_null());
    assert_eq!(
        set("dark", DARK_SHA, 3),
        json!({"ok": false, "code": "config_conflict", "expected": DARK_SHA, "actual": null})
    );
    assert!(!path.exists());
    assert_eq!(set("dark", "none", 0)["fingerprint"], STAMPED_DARK_SHA);
}

#[test]
fn concurrent_sets_preserve_both_keys() {
    let workspace = Workspace::new();
    let path = workspace.project();
    workspace.trust_project();
    let args = |key, value| ["set", key, value, "--scope", "project", "--json"];
    for attempt in 0..20 {
        let mut writes = [args("theme", "dark"), args("hideThinkingBlock", "true")];
        if attempt % 2 != 0 {
            writes.swap(0, 1);
        }
        let left = workspace.command(&writes[0]).spawn().unwrap();
        let right = workspace.command(&writes[1]).spawn().unwrap();
        let mut results = Vec::new();
        for (child, args) in [(left, &writes[0]), (right, &writes[1])] {
            let output = child.wait_with_output().unwrap();
            assert_exit(&output, 0, args);
            let info = json_line(&output);
            if args[1] == "hideThinkingBlock" {
                assert_eq!(
                    output.stderr,
                    "这项现在没有作用：`hideThinkingBlock`。请改用 `ui.thinking`。\n".as_bytes()
                );
                assert_eq!(info["warnings"][0]["replacement"], "ui.thinking");
            } else {
                assert!(output.stderr.is_empty());
                assert!(info.get("warnings").is_none());
            }
            assert_eq!(info["modified"], true);
            results.push(info);
            let _: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        }
        let final_value =
            json_line(&workspace.run(&["get", "theme", "--scope", "project", "--json"], 0));
        let (last, first) = if final_value["fingerprint"] == results[0]["fingerprint"] {
            (&results[0], &results[1])
        } else {
            assert_eq!(final_value["fingerprint"], results[1]["fingerprint"]);
            (&results[1], &results[0])
        };
        let persisted: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(persisted["theme"], "dark");
        assert_eq!(persisted["hideThinkingBlock"], true);
        assert_eq!(
            persisted.as_object().unwrap().keys().collect::<Vec<_>>(),
            [
                "settingsVersion",
                first["key"].as_str().unwrap(),
                last["key"].as_str().unwrap()
            ]
        );
        assert_no_temporary_files(&path);
        fs::remove_file(&path).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn sigkill_during_set_never_corrupts_file() {
    use std::fs::TryLockError;
    use std::hash::{BuildHasher, RandomState};
    use std::os::unix::process::ExitStatusExt;
    use std::time::{Duration, Instant};

    let args = ["set", "theme", "dark", "--scope", "local", "--approve"];
    // 拉长锁内处理时间，避免快速机器上的命令在信号送达前就退出。
    let extension = "x".repeat(1024 * 1024);
    let expected = |theme| {
        kiana_json::stringify_pretty(
            &json!({"settingsVersion": 1, "theme": theme, "extensionSetting": extension}),
            2,
        )
    };
    let old = expected("light");
    let new = expected("dark");
    let timing = RandomState::new();
    let mut delays: Vec<_> = (1..=20).collect();
    delays.sort_by_cached_key(|delay| timing.hash_one(delay));
    for (attempt, delay) in delays.into_iter().enumerate() {
        let workspace = Workspace::new();
        let path = workspace.local();
        let lock = path.with_extension("json.lockfile");
        fs::write(&path, &old).unwrap();
        let mut child = workspace.command(&args).spawn().unwrap();
        // Loading Local settings does not lock. Start the delay once the writer holds its file lock.
        let write_locked = || match fs::File::open(&lock) {
            Ok(file) => match file.try_lock() {
                Ok(()) => false,
                Err(TryLockError::WouldBlock) => true,
                Err(error) => panic!("check settings lock: {error}"),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => panic!("open settings lock: {error}"),
        };
        let start = Instant::now();
        while !write_locked() {
            if child.try_wait().unwrap().is_some() {
                let output = child.wait_with_output().unwrap();
                panic!("第 {attempt} 轮在观察到写锁前退出：{output:?}");
            }
            if start.elapsed() >= Duration::from_secs(30) {
                child.kill().unwrap();
                let output = child.wait_with_output().unwrap();
                panic!("第 {attempt} 轮未观察到写锁：{output:?}");
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        std::thread::sleep(Duration::from_millis(delay));
        child.kill().unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(
            output.status.signal(),
            Some(libc::SIGKILL),
            "{delay} ms: {output:?}"
        );
        let bytes = fs::read(&path).unwrap();
        let _: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(
            bytes == old.as_bytes() || bytes == new.as_bytes(),
            "第 {attempt} 轮"
        );

        if attempt == 19 {
            // The kernel releases the lock when the child dies. Reuse the same stable lock file.
            assert!(lock.is_file());
            workspace.run(&args, 0);
            assert_eq!(fs::read(&path).unwrap(), new.as_bytes());
        }
    }
}

#[test]
fn explain_reports_schema_effective_value_and_layers() {
    let workspace = Workspace::new();
    workspace.trust_project();
    let hooks = json!([{"hooks": [{"type": "command", "command": "true"}]}]);
    fs::write(
        workspace.project(),
        kiana_json::stringify(&json!({
            "permissions": {"mode": "accept-edits"},
            "hooks": {"PostToolUse": hooks},
            "profiles": {"ci": {"defaultModel": "test-model"}},
        })),
    )
    .unwrap();
    let explanation = json_line(&workspace.run(&["explain", "permissions.mode", "--json"], 0));
    assert_fields(
        &explanation,
        &[
            "key",
            "type",
            "allowed",
            "value",
            "origin",
            "layers",
            "fingerprint",
            "docLink",
        ],
    );
    assert_eq!(explanation["key"], "permissions.mode");
    assert_eq!(explanation["type"], "enum");
    assert_eq!(
        explanation["allowed"],
        json!([
            "read-only",
            "workspace",
            "default",
            "accept-edits",
            "bypass"
        ])
    );
    assert_eq!(explanation["value"], "accept-edits");
    assert_eq!(explanation["origin"], "project");
    assert_fingerprint(&explanation["fingerprint"]);
    assert!(!explanation["docLink"].as_str().unwrap().is_empty());
    let layers = explanation["layers"].as_array().unwrap();
    let sources = [
        "builtin",
        "system",
        "managed",
        "enterprise",
        "user",
        "project",
        "local",
        "cli-flag",
        "session",
    ];
    assert_eq!(layers.len(), sources.len());
    for (layer, source) in layers.iter().zip(sources) {
        assert_fields(layer, &["source", "hasValue", "path", "value"]);
        assert_eq!(layer["source"], source);
    }
    for index in [0, 7, 8] {
        assert!(layers[index]["path"].is_null());
    }
    let managed_path = ConfigLayerSource::Managed.standard_path(&workspace.cwd);
    assert_eq!(layers[2]["path"], json!(managed_path));
    assert_eq!(layers[4]["path"], json!(workspace.user()));
    assert_eq!(
        layers[5],
        json!({
            "source": "project", "path": workspace.project(),
            "hasValue": true, "value": "accept-edits",
        })
    );
    assert_eq!(layers[6]["path"], json!(workspace.local()));
    let user = json_line(&workspace.run(
        &["explain", "permissions.mode", "--scope", "user", "--json"],
        0,
    ));
    assert!(user["value"].is_null());
    assert_eq!(user["layers"], explanation["layers"]);
    let unknown = json_line(&workspace.run(&["explain", "theem", "--json"], 1));
    assert_eq!(unknown["ok"], false);
    assert_eq!(unknown["suggestion"], "theme");
    for (key, kind, value) in [
        ("hooks.PostToolUse", "array", hooks),
        ("profiles.ci.defaultModel", "string", json!("test-model")),
    ] {
        let dynamic = json_line(&workspace.run(&["explain", key, "--json"], 0));
        assert_eq!(dynamic["type"], kind);
        assert_eq!(dynamic["value"], value);
        assert_eq!(dynamic["origin"], "project");
    }
}

#[test]
fn unset_removes_key_and_is_idempotent() {
    let workspace = Workspace::new();
    let path = workspace.project();
    fs::write(
        &path,
        r#"{"settingsVersion":1,"theme":"dark","hideThinkingBlock":true,"quietStartup":false}"#,
    )
    .unwrap();
    let args = [
        "unset",
        "theme",
        "--json",
        "--scope",
        "project",
        "--approve",
    ];
    let removed = json_line(&workspace.run(&args, 0));
    assert_fingerprint(&removed["fingerprint"]);
    assert_eq!(
        removed,
        json!({
            "key": "theme", "value": null, "scope": "project",
            "fingerprint": removed["fingerprint"], "modified": true,
        })
    );
    let written = fs::read_to_string(&path).unwrap();
    assert_eq!(
        written,
        "{\n  \"settingsVersion\": 1,\n  \"hideThinkingBlock\": true,\n  \"quietStartup\": false\n}"
    );
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let repeated = json_line(&workspace.run(&args, 0));
    assert_eq!(repeated["fingerprint"], removed["fingerprint"]);
    assert_eq!(repeated["modified"], false);
    assert_eq!(fs::read_to_string(&path).unwrap(), written);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    fs::remove_file(&path).unwrap();
    let missing = json_line(&workspace.run(&args, 0));
    assert_eq!(missing["modified"], false);
    assert!(missing["fingerprint"].is_null());
    assert!(!path.exists());
}

#[test]
fn read_only_scope_is_rejected() {
    let workspace = Workspace::new();
    for scope in [
        "system",
        "managed",
        "enterprise",
        "builtin",
        "cli-flag",
        "session",
    ] {
        let output = workspace.run(&["set", "theme", "dark", "--scope", scope, "--json"], 2);
        assert!(String::from_utf8_lossy(&output.stderr).contains("read-only"));
        let error = json_line(&output);
        assert_eq!(error["ok"], false);
        assert_eq!(error["code"], "read-only");
    }
    let output = workspace.run(&["unset", "theme", "--scope", "managed"], 2);
    assert!(String::from_utf8_lossy(&output.stderr).contains("read-only"));
    assert!(!workspace.user().exists());
    assert!(!workspace.project().exists());
    assert!(!workspace.local().exists());
}

#[test]
fn usage_errors_exit_two() {
    let workspace = Workspace::new();
    let cases: &[&[&str]] = &[
        &["get"],
        &["get", "theme", "--scope", "bogus"],
        &["get", "theme", "--unknown"],
        &["set", "theme"],
        &["set", "theme", "dark", "--string", "--json-value", "null"],
        &["set", "theme", "--json-value", "{broken"],
        &[
            "set",
            "theme",
            "dark",
            "--expected-fingerprint",
            "sha256:short",
        ],
        &["unset", "theme", "--scope"],
        &["explain", "theme", "extra"],
        &["validate", "extra"],
        &["schema", "extra"],
        &["schema", "--out"],
        &["schema", "--out", "--pretty"],
        &["schema", "--out", "first.json", "--out", "second.json"],
        &["schema", "--scope", "global"],
        &["bogus"],
    ];
    for case in cases {
        let error = workspace.run(case, 2);
        let stderr = String::from_utf8_lossy(&error.stderr);
        assert!(stderr.contains("kiana config"), "{case:?}: {stderr}");
    }
    for subcommand in ["get", "set", "unset", "explain", "validate", "schema"] {
        let help = workspace.run(&[subcommand, "--help"], 0);
        assert!(help.stderr.is_empty());
        let stdout = std::str::from_utf8(&help.stdout).unwrap();
        assert_eq!(stdout.lines().count(), 1, "{stdout}");
        assert!(stdout.contains("用法"), "{stdout}");
        assert!(
            stdout.contains(&format!("kiana config {subcommand}")),
            "{stdout}"
        );
    }
    let config_help = workspace.run(&["--help"], 0);
    assert_eq!(
        config_help.stdout,
        include_bytes!("golden/package_help/config.txt")
    );
    assert!(config_help.stderr.is_empty());
}

#[test]
fn schema_json_is_deterministic_and_complete() {
    let workspace = Workspace::new();
    fs::write(workspace.user(), "{").unwrap();
    fs::write(workspace.project(), "{").unwrap();
    fs::create_dir(workspace.trust_store().trust_path()).unwrap();

    let compact = workspace.run(&["schema", "--json"], 0);
    assert!(compact.stderr.is_empty());
    assert_eq!(
        compact.stdout,
        workspace.run(&["schema", "--json"], 0).stdout
    );
    assert_eq!(compact.stdout, workspace.run(&["schema"], 0).stdout);
    let expected = kiana_json::stringify(&kiana_json::sort_js_keys(&generate_settings_schema()));
    assert_eq!(compact.stdout, format!("{expected}\n").as_bytes());
    let schema = json_line(&compact);
    assert_eq!(schema["type"], "object");
    assert!(schema["$schema"].as_str().unwrap().contains("2020-12"));
    assert_eq!(schema["additionalProperties"], true);

    let metadata_keys: BTreeSet<_> = settings_schema_fields()
        .iter()
        .map(|field| field.key)
        .collect();
    let properties = schema["properties"].as_object().unwrap();
    assert_eq!(properties.len(), metadata_keys.len());
    assert!(
        metadata_keys
            .iter()
            .all(|key| properties.contains_key(*key))
    );
    let permissions = &properties["permissions"]["properties"];
    let modes = json!([
        "read-only",
        "workspace",
        "default",
        "accept-edits",
        "bypass"
    ]);
    assert_eq!(permissions["mode"]["enum"], modes);
    assert_eq!(permissions["defaultMode"]["enum"], modes);
    assert_eq!(
        properties["transport"]["enum"],
        json!(["auto", "sse", "websocket", "websocket-cached"])
    );

    let golden = include_bytes!("golden/config_schema.json");
    let pretty = workspace.run(&["schema", "--pretty"], 0);
    let current: Value = serde_json::from_slice(&pretty.stdout).unwrap();
    let saved: Value = serde_json::from_slice(golden).unwrap();
    let changed = changed_settings(&saved, &current, "");
    assert!(
        pretty.stdout == golden,
        "settings schema changed for {changed:?}. Refresh both copies:\n\
         cargo run --locked -p kiana-config --bin kiana-settings-schema -- --out schemas/settings.schema.json\n\
         cp schemas/settings.schema.json crates/kiana-coding-agent/tests/golden/config_schema.json"
    );
    assert_eq!(pretty.stdout, settings_schema_json().as_bytes());
    assert!(pretty.stderr.is_empty());

    let path = workspace.cwd.join("schema.json");
    for _ in 0..2 {
        let written = workspace.run(&["schema", "--pretty", "--out", "schema.json"], 0);
        assert!(written.stdout.is_empty());
        assert!(written.stderr.is_empty());
        assert_eq!(fs::read(&path).unwrap(), golden);
    }

    let missing = "missing/schema.json";
    let error = workspace.run(&["schema", "--json", "--out", missing], 1);
    assert_eq!(json_line(&error)["code"], "io");
    assert!(String::from_utf8_lossy(&error.stderr).contains("无法写入设置 schema"));
    assert!(!workspace.cwd.join(missing).exists());

    let directory = workspace.cwd.join("schema-directory");
    fs::create_dir(&directory).unwrap();
    let before = fs::read_dir(&workspace.cwd).unwrap().count();
    let error = workspace.run(&["schema", "--out", "schema-directory"], 1);
    assert!(error.stdout.is_empty());
    assert!(String::from_utf8_lossy(&error.stderr).contains("无法写入设置 schema"));
    assert!(directory.is_dir());
    assert_eq!(fs::read_dir(&workspace.cwd).unwrap().count(), before);
}

#[test]
fn changed_settings_names_nested_settings() {
    let saved = json!({"properties": {
        "theme": {"default": "light"},
        "ui": {"properties": {
            "resumeInterrupted": {"type": "boolean", "default": false},
            "locale": {"type": "string"},
        }},
    }});
    let current = json!({"properties": {
        "theme": {"default": "dark"},
        "ui": {"properties": {
            "resumeInterrupted": {"type": "boolean", "default": true},
            "locale": {"type": "string"},
        }},
    }});
    assert_eq!(
        changed_settings(&saved, &current, ""),
        ["theme".to_string(), "ui.resumeInterrupted".to_string()]
    );
}

#[test]
fn untrusted_project_write_is_rejected() {
    let workspace = Workspace::new();
    let path = workspace.project();
    let local = workspace.local();
    let project_before = r#"{"theme":"dark","theem":"invalid"}"#;
    fs::write(&path, project_before).unwrap();
    fs::write(&local, DARK).unwrap();
    fs::write(workspace.user(), LIGHT).unwrap();
    for scope in ["project", "local"] {
        for args in [&["set", "theme", "other"][..], &["unset", "theme"]] {
            let mut command = args.to_vec();
            command.extend_from_slice(&["--scope", scope]);
            let refused = workspace.run(&command, 1);
            assert!(
                String::from_utf8_lossy(&refused.stderr)
                    .contains(PROJECT_NOT_TRUSTED_WRITE_MESSAGE)
            );
        }
        let scoped = json_line(&workspace.run(&["get", "theme", "--scope", scope, "--json"], 0));
        assert_eq!(scoped["scope"], scope);
        for null_field in ["value", "origin", "file", "fingerprint"] {
            assert!(scoped[null_field].is_null(), "{scoped}");
        }
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), project_before);
    assert_eq!(fs::read_to_string(&local).unwrap(), DARK);
    let merged = json_line(&workspace.run(&["get", "theme", "--json"], 0));
    assert_eq!(merged["value"], "light");
    assert_eq!(merged["origin"], "user");
    let explained = json_line(&workspace.run(&["explain", "theme", "--json"], 0));
    assert_eq!(explained["value"], "light");
    for index in [5, 6] {
        assert_eq!(explained["layers"][index]["hasValue"], false);
    }
    let validation = json_line(&workspace.run(&["validate", "--scope", "project", "--json"], 0));
    assert_eq!(validation["ok"], true);
    assert_eq!(validation["diagnostics"], json!([]));

    workspace.run(
        &["set", "theme", "other", "--scope", "project", "--approve"],
        0,
    );
    assert!(!Path::new(workspace.trust_store().trust_path()).exists());
    let refused = workspace.run(&["unset", "theme", "--scope", "project"], 1);
    assert!(String::from_utf8_lossy(&refused.stderr).contains(PROJECT_NOT_TRUSTED_WRITE_MESSAGE));
    workspace.trust_project();
    workspace.run(&["unset", "theme", "--scope", "project"], 0);
    let local =
        json_line(&workspace.run(&["set", "theme", "other", "--scope", "local", "--json"], 0));
    assert_eq!(local["scope"], "local");
    assert_eq!(local["modified"], true);
    let effective = json_line(&workspace.run(&["get", "theme", "--json"], 0));
    assert_eq!(effective["value"], "other");
    assert_eq!(effective["origin"], "local");
}

#[test]
fn validate_accepts_empty_user_settings() {
    let workspace = Workspace::new();
    let path = workspace.user();
    let args = ["validate", "--scope", "global", "--json"];
    let [empty, whitespace, bom] = ["", "  \n\t\n", "\u{feff}"].map(|contents| {
        fs::write(&path, contents).unwrap();
        let result = json_line(&workspace.run(&args, 0));
        assert_eq!(result["ok"], true, "{contents:?}");
        assert_eq!(result["diagnostics"], json!([]), "{contents:?}");

        let theme = json_line(&workspace.run(&["get", "theme", "--json"], 0));
        assert_eq!(theme.get("value"), Some(&Value::Null), "{contents:?}");
        assert_eq!(workspace.run(&["get", "theme"], 0).stdout, b"null\n");

        result["fingerprint"].clone()
    });
    assert_fingerprint(&empty);
    assert_eq!(whitespace, empty);
    assert_eq!(bom, empty);
    let empty = empty.as_str().unwrap();
    assert_eq!(empty, empty.to_ascii_lowercase());
    assert_ne!(
        empty,
        "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

#[test]
fn validate_json_reports_diagnostics_and_exit_code() {
    let workspace = Workspace::new();
    workspace.trust_project();
    fs::write(workspace.user(), LIGHT).unwrap();
    let path = workspace.project();
    let fixture = "{\n  \"theme\": 123,\n  \"theem\": \"dark\"\n}";
    fs::write(&path, fixture).unwrap();
    let args = ["validate", "--json"];
    let output = workspace.run(&args, 1);
    let invalid = json_line(&output);
    assert_fields(&invalid, &["ok", "diagnostics", "fingerprint"]);
    assert_eq!(invalid["ok"], false);
    assert_fingerprint(&invalid["fingerprint"]);
    let diagnostics = invalid["diagnostics"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 2);
    for diagnostic in diagnostics {
        assert_fields(
            diagnostic,
            &[
                "file",
                "scope",
                "line",
                "column",
                "keyPath",
                "severity",
                "code",
                "message",
                "suggestion",
                "docLink",
            ],
        );
        assert_eq!(diagnostic["file"], json!(path));
        assert_eq!(diagnostic["scope"], "project");
        assert_eq!(diagnostic["severity"], "warning");
    }
    let invalid_type = diagnostics
        .iter()
        .find(|d| d["code"] == "invalid-type")
        .unwrap();
    assert_eq!(invalid_type["line"], 2);
    assert_eq!(invalid_type["column"], 12);
    assert_eq!(invalid_type["keyPath"], "theme");
    let unknown = diagnostics
        .iter()
        .find(|d| d["code"] == "unknown-field")
        .unwrap();
    assert_eq!(unknown["keyPath"], "theem");
    assert_eq!(unknown["suggestion"], "theme");
    let normalized = std::str::from_utf8(&output.stdout).unwrap().replace(
        &kiana_json::stringify(&json!(path)),
        r#""[TMP]/project/.kiana/settings.json""#,
    );
    insta::with_settings!({ prepend_module_to_snapshot => false }, {
        insta::assert_snapshot!("config_cli__validate_json", normalized);
    });
    assert_eq!(fs::read_to_string(&path).unwrap(), fixture);

    fs::write(&path, r#"{"theem":"dark","theme":123}"#).unwrap();
    let reordered = json_line(&workspace.run(&args, 1));
    assert_eq!(reordered["fingerprint"], invalid["fingerprint"]);
    fs::write(workspace.local(), "{").unwrap();
    let parse_error = json_line(&workspace.run(&args, 1));
    assert_eq!(parse_error["fingerprint"], invalid["fingerprint"]);
    assert!(
        parse_error["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| { item["scope"] == "local" && item["file"] == json!(workspace.local()) })
    );

    let scoped = workspace.run(&["validate", "--scope", "user", "--json"], 0);
    assert_eq!(json_line(&scoped)["diagnostics"], json!([]));
    fs::remove_file(workspace.local()).unwrap();
    fs::write(&path, DARK).unwrap();
    let clean = json_line(&workspace.run(&args, 0));
    assert_eq!(clean["ok"], true);
    assert_eq!(clean["diagnostics"], json!([]));
    assert_fingerprint(&clean["fingerprint"]);
    assert_ne!(clean["fingerprint"], invalid["fingerprint"]);
}

#[test]
fn legacy_config_validation_warns_without_blocking_get() {
    let workspace = Workspace::new();
    workspace.trust_project();
    fs::write(workspace.user(), LIGHT).unwrap();
    let path = workspace.project();
    let dirty = include_bytes!("../../kiana-config/tests/fixtures/legacy_dirty_settings.json");
    let array = include_bytes!("../../kiana-config/tests/fixtures/legacy_array_root.json");
    let cases = [
        (
            dirty.as_slice(),
            "sha256:066e7f321d67e303180968d0007d8d9f1887e063327037939de29271c2f41069",
        ),
        (
            array.as_slice(),
            "sha256:4b2f519dc90ed1b98a08dca29895d20220be986320167a3628b8175c84680834",
        ),
    ];
    for (fixture, fingerprint) in cases {
        fs::write(&path, fixture).unwrap();
        let result = json_line(&workspace.run(&["validate", "--scope", "project", "--json"], 1));
        assert_eq!(result["fingerprint"], fingerprint);
        assert_eq!(result["ok"], false);
        let diagnostics = result["diagnostics"].as_array().unwrap();
        assert!(!diagnostics.is_empty());
        assert!(diagnostics.iter().all(|item| item["severity"] == "warning"));
        if fixture == array {
            assert_eq!(diagnostics.len(), 1);
            assert_eq!(diagnostics[0]["code"], "invalid-type");
        } else {
            assert_eq!(
                diagnostics
                    .iter()
                    .filter(|item| item["code"] == "deprecated-key")
                    .count(),
                3
            );
            assert!(diagnostics.iter().any(|item| {
                item["code"] == "unknown-field" && item["keyPath"] == "extensionSetting"
            }));
            let migrated = workspace.run(&["get", "steeringMode"], 0);
            assert_eq!(migrated.stdout, b"all\n");
        }
        assert_eq!(workspace.run(&["get", "theme"], 0).stdout, b"light\n");
        assert_eq!(fs::read(&path).unwrap(), fixture);
    }
}

#[test]
fn set_warns_for_inactive_keys_only_after_successful_write() {
    let workspace = Workspace::new();
    let output = workspace.run(&["set", "statusLine.type", "items"], 0);
    assert!(String::from_utf8_lossy(&output.stdout).contains("已设置 `statusLine.type`"));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("这项现在没有作用：`statusLine.type`")
    );
    let repeated = workspace.run(&["set", "statusLine.type", "items", "--json"], 0);
    assert_eq!(repeated.stderr, output.stderr);
    assert_eq!(json_line(&repeated)["modified"], false);
    assert_eq!(json_line(&repeated)["value"], "items");
    let failed = workspace.run(&["set", "statusLine.type", "invalid", "--json"], 1);
    assert!(!String::from_utf8_lossy(&failed.stderr).contains("这项现在没有作用"));
    assert!(json_line(&failed).get("warnings").is_none());

    let output = workspace.run(&["set", "notifications.enabled", "true", "--json"], 0);
    assert!(String::from_utf8_lossy(&output.stderr).contains("请改用 `ui.notify`"));
    assert_eq!(json_line(&output)["value"], true);
    assert_eq!(
        json_line(&output)["warnings"],
        json!([{
            "code":"inactive-setting", "key":"notifications.enabled", "replacement":"ui.notify"
        }])
    );
    let saved = kiana_json::parse(&fs::read_to_string(workspace.user()).unwrap()).unwrap();
    assert_eq!(saved["statusLine"]["type"], "items");
    assert_eq!(saved["notifications"]["enabled"], true);
    assert!(saved.get("ui").is_none());

    let output = workspace.run(&["unset", "statusLine.type", "--json"], 0);
    assert!(output.stderr.is_empty());
    assert!(json_line(&output).get("warnings").is_none());
}

#[test]
fn setting_an_object_warns_only_for_supplied_inactive_leaves_and_hides_values() {
    let workspace = Workspace::new();
    let output = workspace.run(
        &[
            "set",
            "terminalTitle",
            "--json-value",
            r#"{"enabled":true}"#,
            "--json",
        ],
        0,
    );
    assert!(output.stderr.is_empty());
    assert!(json_line(&output).get("warnings").is_none());
    let output = workspace.run(
        &[
            "set",
            "statusLine",
            "--json-value",
            r#"{"type":"command","command":"private-marker"}"#,
            "--json",
        ],
        0,
    );
    for bytes in [&output.stdout, &output.stderr] {
        let text = String::from_utf8_lossy(bytes);
        assert!(!text.contains("private-marker"));
        assert!(!text.contains("statusLine.items"));
        assert!(text.contains("statusLine.command"));
        assert!(text.contains("statusLine.type"));
    }
    let response = json_line(&output);
    assert_eq!(response["value"], Value::Null);
    assert_eq!(response["warnings"].as_array().unwrap().len(), 2);
    let saved = kiana_json::parse(&fs::read_to_string(workspace.user()).unwrap()).unwrap();
    assert_eq!(saved["statusLine"]["command"], "private-marker");
    assert_eq!(saved["terminalTitle"]["enabled"], true);
}

#[test]
fn inactive_warnings_keep_numeric_and_enum_values_but_redact_freeform_inputs() {
    let workspace = Workspace::new();
    for (key, text, expected) in [
        ("diff.contextLines", "7", json!(7)),
        ("quietStartup", "header", json!("header")),
        ("enableSkillCommands", "false", json!(false)),
        ("statusLine.command", "private-marker", Value::Null),
        ("statusLine.items", r#"["private-marker"]"#, Value::Null),
        (
            "web.fetch.proxy",
            "https://private-marker.example",
            Value::Null,
        ),
        ("terminalTitle.template", "private-marker", Value::Null),
    ] {
        let output = workspace.run(&["set", key, text, "--json"], 0);
        assert!(!String::from_utf8_lossy(&output.stdout).contains("private-marker"));
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private-marker"));
        let response = json_line(&output);
        assert_eq!(response.get("value"), Some(&expected), "{key}");
        assert_eq!(response["warnings"][0]["key"], key);
    }
}
