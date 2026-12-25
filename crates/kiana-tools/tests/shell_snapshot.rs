//! WP05-S3：通过真实 Bash 验证快照生成、复用与重建。

use crate::search_shell_test_support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use kiana_config::settings::ShellSnapshotSettings;
use kiana_core::shell::{ComposeShellScriptOptions, compose_shell_script};
use kiana_ext_api::tool_types::ToolDefinition;
#[cfg(unix)]
use kiana_sandbox::{SandboxManager, SandboxPolicy};
use kiana_tools::bash::{
    BashToolOptions, create_bash_tool_definition, create_local_bash_operations_with_snapshot,
};
use kiana_tools::shell_snapshot::ShellSnapshot;
use serde_json::{Value, json};
use tempfile::TempDir;

use search_shell_test_support::{TestContext, execute, text_output};

const MINIMAL_SNAPSHOT: &str = "# Kiana shell snapshot\n# version=1\n";
const RECREATING: &str = "shell snapshot file missing, recreating";
const LOGIN_CHECK: &str = "shopt -q login_shell && echo LOGIN || echo NOLOGIN";

struct Fixture {
    _temp: TempDir,
    cwd: PathBuf,
    home: PathBuf,
    snapshots: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = TempDir::new().expect("temp dir");
        let cwd = temp.path().join("project");
        let home = temp.path().join("home");
        let snapshots = temp.path().join("snapshots");
        std::fs::create_dir(&cwd).expect("project dir");
        std::fs::create_dir(&home).expect("home dir");
        Self {
            _temp: temp,
            cwd,
            home,
            snapshots,
        }
    }

    fn write_rc(&self, text: &str) -> PathBuf {
        let path = self.home.join(".bashrc");
        std::fs::write(&path, text).expect("write bashrc");
        path
    }

    fn settings(&self, enabled: bool, timeout_ms: u64) -> ShellSnapshotSettings {
        ShellSnapshotSettings {
            enabled,
            dir: self.snapshots.clone(),
            timeout_ms,
        }
    }

    fn provider(&self) -> ShellSnapshot {
        ShellSnapshot::from_settings(&self.settings(true, 10_000)).expect("enabled")
    }

    fn definition(&self, snapshot: Option<ShellSnapshot>, login: bool) -> ToolDefinition {
        create_bash_tool_definition(
            self.cwd.to_str().expect("utf-8 cwd"),
            Some(BashToolOptions {
                operations: Some(create_local_bash_operations_with_snapshot(
                    None,
                    snapshot.map(Arc::new),
                )),
                login,
                settings_env: IndexMap::from([("LC_ALL".into(), "C".into())]),
                spawn_hook: Some(Self::home_override(self.home.clone())),
                expose_session_environment: false,
                ..BashToolOptions::default()
            }),
        )
    }

    fn home_override(home: PathBuf) -> kiana_tools::bash::BashSpawnHook {
        Arc::new(move |mut context| {
            context
                .env
                .insert("HOME".into(), home.to_str().expect("utf-8 HOME").to_owned());
            context
        })
    }

    fn only_snapshot(&self) -> PathBuf {
        let paths = snapshot_files(&self.snapshots);
        assert_eq!(paths.len(), 1, "{paths:?}");
        paths.into_iter().next().expect("snapshot file")
    }
}

fn snapshot_files(dir: &Path) -> Vec<PathBuf> {
    if !dir.exists() {
        return Vec::new();
    }
    std::fs::read_dir(dir)
        .expect("snapshot dir")
        .map(|entry| entry.expect("dir entry"))
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("snapshot-bash-") && name.ends_with(".sh"))
        })
        .map(|entry| entry.path())
        .collect()
}

fn assert_warning(details: &Value, message: &str) {
    let diagnostics = details["shellDiagnostics"].as_array().expect("diagnostics");
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0]["type"], "warning");
    assert!(
        diagnostics[0]["message"]
            .as_str()
            .expect("diagnostic message")
            .contains(message),
        "{diagnostics:?}"
    );
}

#[cfg(unix)]
fn assert_permissions(snapshot: &Path, dir: &Path) {
    use std::os::unix::fs::PermissionsExt;

    let mode = |path| {
        std::fs::metadata(path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode(snapshot), 0o600);
    assert_eq!(mode(dir), 0o700);
}

#[tokio::test]
async fn snapshot_contents() {
    let fixture = Fixture::new();
    let bashrc = fixture.write_rc("alias kk='echo snapshot-alias'\n");
    let definition = fixture.definition(Some(fixture.provider()), false);
    let ctx = TestContext::with_trust(&fixture.cwd, true);

    let result = execute(&definition, json!({"command": "echo hi"}), &ctx)
        .await
        .expect("echo succeeds");
    assert_eq!(text_output(&result).trim_end(), "hi");

    let path = fixture.only_snapshot();
    let contents = std::fs::read_to_string(&path).expect("read snapshot");
    let mut lines = contents.lines();
    assert_eq!(lines.next(), Some("# Kiana shell snapshot"));
    assert!(lines.next().expect("version line").contains("version=1"));
    for fragment in [
        "unalias -a",
        "shopt -s expand_aliases",
        "shopt -p",
        "set -o",
        "declare -f",
        "alias --",
    ] {
        assert!(contents.contains(fragment), "missing {fragment:?}");
    }
    assert!(!contents.contains(bashrc.to_str().expect("bashrc path")));
    assert!(!contents.contains("export -p"));
    #[cfg(unix)]
    assert_permissions(&path, &fixture.snapshots);
}

#[cfg(unix)]
#[tokio::test]
async fn sandbox_execution_never_prepares_a_host_snapshot() {
    let fixture = Fixture::new();
    fixture.write_rc("printf ran > snapshot-startup-marker\n");
    let attempts = Arc::new(AtomicUsize::new(0));
    let snapshot = fixture.provider().with_command_runner({
        let attempts = Arc::clone(&attempts);
        move |request| {
            attempts.fetch_add(1, Ordering::SeqCst);
            kiana_tools::shell_snapshot::default_command_runner(request)
        }
    });
    let sandbox = SandboxManager::new(SandboxPolicy::workspace_write(&fixture.cwd), &fixture.cwd);
    let definition = create_bash_tool_definition(
        fixture.cwd.to_str().expect("utf-8 cwd"),
        Some(BashToolOptions {
            sandbox: Some(Arc::new(sandbox)),
            snapshot: Some(Arc::new(snapshot)),
            spawn_hook: Some(Fixture::home_override(fixture.home.clone())),
            ..Default::default()
        }),
    );
    let ctx = TestContext::with_trust(&fixture.cwd, true);
    match execute(&definition, json!({"command": "printf sandbox"}), &ctx).await {
        Ok(result) => {
            assert_eq!(text_output(&result), "sandbox");
            assert_warning(
                &result.details,
                "shell snapshot disabled because sandbox execution is configured",
            );
        }
        Err(error) => assert!(
            error.message.contains("BackendUnavailable"),
            "{}",
            error.message
        ),
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 0);
    assert!(!fixture.cwd.join("snapshot-startup-marker").exists());
    assert!(!fixture.snapshots.exists());
}

#[tokio::test]
async fn untrusted_project_disables_login_and_snapshot_startup() {
    let fixture = Fixture::new();
    let bashrc = fixture.write_rc("printf ran > snapshot-startup-marker\n");
    let home_override = Fixture::home_override(fixture.home.clone());
    let definition = create_bash_tool_definition(
        fixture.cwd.to_str().expect("utf-8 cwd"),
        Some(BashToolOptions {
            operations: Some(create_local_bash_operations_with_snapshot(
                None,
                Some(Arc::new(fixture.provider())),
            )),
            login: true,
            spawn_hook: Some(Arc::new(move |context| {
                let mut context = home_override(context);
                context.env.insert(
                    "BASH_ENV".into(),
                    bashrc.to_str().expect("utf-8 bashrc").to_owned(),
                );
                context
            })),
            ..Default::default()
        }),
    );
    let result = execute(
        &definition,
        json!({"command": LOGIN_CHECK}),
        &TestContext::new(&fixture.cwd),
    )
    .await
    .expect("ordinary Bash command succeeds");
    assert_eq!(text_output(&result).trim_end(), "NOLOGIN");
    let diagnostics = result.details["shellDiagnostics"]
        .as_array()
        .expect("startup diagnostics");
    for affected in ["shell login", "shell snapshot"] {
        let expected = format!("{affected} disabled because the project is untrusted");
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic["message"] == expected)
        );
    }
    assert!(!fixture.cwd.join("snapshot-startup-marker").exists());
    assert!(!fixture.snapshots.exists());
}

#[tokio::test]
async fn snapshot_does_not_source_relative_or_settings_home() {
    for home_from_settings in [false, true] {
        let fixture = Fixture::new();
        fixture.write_rc("printf ran > snapshot-startup-marker\n");
        let mut options = BashToolOptions {
            operations: Some(create_local_bash_operations_with_snapshot(
                None,
                Some(Arc::new(fixture.provider())),
            )),
            ..Default::default()
        };
        let reason = if home_from_settings {
            options
                .settings_env
                .insert("HOME".into(), fixture.home.to_str().unwrap().to_owned());
            "HOME comes from shell settings"
        } else {
            options.spawn_hook = Some(Fixture::home_override("../home".into()));
            "HOME is not absolute"
        };
        let definition = create_bash_tool_definition(fixture.cwd.to_str().unwrap(), Some(options));
        let ctx = TestContext::with_trust(&fixture.cwd, true);
        let result = execute(&definition, json!({"command": LOGIN_CHECK}), &ctx)
            .await
            .expect("ordinary Bash command succeeds");
        assert_eq!(text_output(&result).trim_end(), "NOLOGIN");
        assert_warning(&result.details, reason);
        assert!(!fixture.cwd.join("snapshot-startup-marker").exists());
        assert!(!fixture.snapshots.exists());
    }
}

#[tokio::test]
async fn snapshot_omits_sensitive_exports_and_runs_bashrc_only_once() {
    let fixture = Fixture::new();
    fixture.write_rc(
        r#"printf x >> "${BASH_SOURCE[0]%/*}/rc-runs"
export UPPER_KEY=fixture-secret lower_token=fixture-secret
export APP_SECRET_SUFFIX=fixture-secret APP_PASSWORD=fixture-secret APP_CREDENTIAL=fixture-secret
export DATABASE_URL=fixture-secret REDIS_URL=fixture-secret MONGODB_URI=fixture-secret
export DOCKER_AUTH_CONFIG=fixture-secret
export PATH=/snapshot-test-bin:$PATH
snapshot_function() { printf '%s\n' 'snapshot-function'; }
alias snapshot_alias='echo snapshot-alias'
"#,
    );
    let definition = fixture.definition(Some(fixture.provider()), false);
    let ctx = TestContext::with_trust(&fixture.cwd, true);
    let command = r#"snapshot_function
snapshot_alias
printf '%s\n' "${PATH%%:*}"
for name in UPPER_KEY lower_token APP_SECRET_SUFFIX APP_PASSWORD APP_CREDENTIAL DATABASE_URL REDIS_URL MONGODB_URI DOCKER_AUTH_CONFIG; do
    if [[ -v $name ]]; then printf 'present: %s\n' "$name"; fi
done"#;
    for _ in 0..2 {
        let result = execute(&definition, json!({"command": command}), &ctx)
            .await
            .expect("execute with snapshot");
        assert_eq!(
            text_output(&result),
            "snapshot-function\nsnapshot-alias\n/snapshot-test-bin\n"
        );
    }
    assert_eq!(
        std::fs::read_to_string(fixture.home.join("rc-runs")).unwrap(),
        "x"
    );
    assert!(
        !std::fs::read_to_string(fixture.only_snapshot())
            .unwrap()
            .contains("fixture-secret")
    );
}

#[tokio::test]
async fn snapshot_alias_from_rc() {
    let fixture = Fixture::new();
    fixture.write_rc("alias kk='echo snapshot-alias'\n");
    let definition = fixture.definition(Some(fixture.provider()), false);
    let ctx = TestContext::with_trust(&fixture.cwd, true);
    let command =
        "unset kiana_snapshot_test_missing\nkk\nprintf '[%s]\\n' \"$kiana_snapshot_test_missing\"";

    let result = execute(&definition, json!({"command": command}), &ctx)
        .await
        .expect("alias and unset expansion succeed");
    assert_eq!(text_output(&result).trim_end(), "snapshot-alias\n[]");
}

#[tokio::test]
async fn snapshot_permissions() {
    let fixture = Fixture::new();
    let definition = fixture.definition(Some(fixture.provider()), false);
    let ctx = TestContext::with_trust(&fixture.cwd, true);

    execute(&definition, json!({"command": "true"}), &ctx)
        .await
        .expect("command succeeds");
    #[cfg(unix)]
    assert_permissions(&fixture.only_snapshot(), &fixture.snapshots);
}

#[tokio::test]
async fn snapshot_creation_timeout_falls_back() {
    let fixture = Fixture::new();
    let runner_calls = Arc::new(AtomicUsize::new(0));
    let snapshot = ShellSnapshot::from_settings(&fixture.settings(true, 200))
        .expect("enabled")
        .with_command_runner({
            let runner_calls = Arc::clone(&runner_calls);
            move |request| {
                runner_calls.fetch_add(1, Ordering::SeqCst);
                std::fs::write(request.path, "incomplete").expect("write partial snapshot");
                Box::pin(async {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    Ok(())
                })
            }
        });
    let definition = fixture.definition(Some(snapshot), false);
    let ctx = TestContext::with_trust(&fixture.cwd, true);
    let start = Instant::now();

    let result = execute(&definition, json!({"command": "echo hi"}), &ctx)
        .await
        .expect("first command succeeds");
    let elapsed = start.elapsed();
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    assert_eq!(snapshot_files(&fixture.snapshots).len(), 0);
    assert_eq!(runner_calls.load(Ordering::SeqCst), 1);
    let diagnostic = "shell snapshot creation timed out after 200ms";
    assert_warning(&result.details, diagnostic);
    let content = text_output(&result);
    assert_eq!(content.trim_end(), "hi");
    assert!(!content.contains(diagnostic));
}

#[tokio::test]
async fn snapshot_disabled_writes_nothing() {
    let fixture = Fixture::new();
    let snapshot = ShellSnapshot::from_settings(&fixture.settings(false, 10_000));
    assert!(snapshot.is_none());
    let definition = fixture.definition(snapshot, false);
    let ctx = TestContext::with_trust(&fixture.cwd, true);

    let result = execute(&definition, json!({"command": "echo hi"}), &ctx)
        .await
        .expect("echo succeeds");
    assert_eq!(text_output(&result).trim_end(), "hi");
    if fixture.snapshots.exists() {
        assert_eq!(
            std::fs::read_dir(&fixture.snapshots).expect("dir").count(),
            0
        );
    }

    let script = compose_shell_script(
        "echo hi",
        &ComposeShellScriptOptions {
            snapshot_path: None,
            extglob_guard: true,
        },
    );
    assert!(!script.contains("source"));
}

#[tokio::test]
async fn snapshot_cached_across_commands() {
    let fixture = Fixture::new();
    std::fs::create_dir(&fixture.snapshots).expect("snapshot dir");
    let retained = fixture.snapshots.join("keep.txt");
    std::fs::write(&retained, "keep").expect("unrelated file");
    let runner_calls = Arc::new(AtomicUsize::new(0));
    let snapshot = fixture.provider().with_command_runner({
        let runner_calls = Arc::clone(&runner_calls);
        move |request| {
            runner_calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                tokio::fs::write(request.path, MINIMAL_SNAPSHOT)
                    .await
                    .map_err(|error| error.to_string())
            })
        }
    });
    let definition = fixture.definition(Some(snapshot), false);
    let ctx = TestContext::with_trust(&fixture.cwd, true);

    for _ in 0..3 {
        execute(&definition, json!({"command": "true"}), &ctx)
            .await
            .expect("command succeeds");
    }
    assert_eq!(runner_calls.load(Ordering::SeqCst), 1);
    let first = fixture.only_snapshot();
    assert!(retained.exists());

    let second_definition = fixture.definition(Some(fixture.provider()), false);
    execute(&second_definition, json!({"command": "true"}), &ctx)
        .await
        .expect("other session command succeeds");
    assert_eq!(snapshot_files(&fixture.snapshots).len(), 2);
    assert!(first.is_file());
    execute(&definition, json!({"command": "true"}), &ctx)
        .await
        .expect("original session command succeeds");
    assert_eq!(runner_calls.load(Ordering::SeqCst), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn snapshot_cleanup_keeps_live_foreign_pid_and_removes_stale_dead_pid() {
    let fixture = Fixture::new();
    std::fs::create_dir(&fixture.snapshots).expect("snapshot dir");
    let mut child = tokio::process::Command::new("sleep")
        .arg("60")
        .kill_on_drop(true)
        .spawn()
        .expect("start foreign process");
    let pid = child.id().expect("foreign PID");
    let live = fixture
        .snapshots
        .join(format!("snapshot-bash-0-{pid}-0.sh"));
    std::fs::write(&live, MINIMAL_SNAPSHOT).expect("live foreign snapshot");
    let definition = fixture.definition(Some(fixture.provider()), false);
    let ctx = TestContext::with_trust(&fixture.cwd, true);
    execute(&definition, json!({"command": "true"}), &ctx)
        .await
        .expect("first cleanup");
    assert!(live.is_file());

    child.kill().await.expect("end foreign process");
    assert!(
        child
            .wait()
            .await
            .expect("reap foreign process")
            .code()
            .is_none()
    );
    let definition = fixture.definition(Some(fixture.provider()), false);
    execute(&definition, json!({"command": "true"}), &ctx)
        .await
        .expect("second cleanup");
    assert!(!live.exists());
}

#[tokio::test]
async fn missing_snapshot_recreates_once() {
    let fixture = Fixture::new();
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let snapshot = fixture.provider().with_command_runner({
        let attempts = Arc::clone(&attempts);
        move |request| {
            let mut attempts = attempts.lock().expect("attempts");
            attempts.push(request.path.clone());
            let succeeds = attempts.len() <= 2;
            Box::pin(async move {
                if !succeeds {
                    return Err("snapshot runner failed".into());
                }
                tokio::fs::write(request.path, MINIMAL_SNAPSHOT)
                    .await
                    .map_err(|error| error.to_string())
            })
        }
    });
    let definition = fixture.definition(Some(snapshot), false);
    let ctx = TestContext::with_trust(&fixture.cwd, true);

    execute(&definition, json!({"command": "true"}), &ctx)
        .await
        .expect("first command succeeds");
    let first = fixture.only_snapshot();
    assert_eq!(
        attempts.lock().expect("attempts").as_slice(),
        std::slice::from_ref(&first)
    );
    std::fs::remove_file(&first).expect("remove cached snapshot");

    let result = execute(&definition, json!({"command": "echo hi"}), &ctx)
        .await
        .expect("command succeeds after rebuild");
    assert_warning(&result.details, RECREATING);
    let content = text_output(&result);
    assert_eq!(content.trim_end(), "hi");
    assert!(!content.contains(RECREATING));
    let second = fixture.only_snapshot();
    assert_ne!(first, second);
    {
        let attempts = attempts.lock().expect("attempts");
        assert_eq!(attempts.len(), 2);
        assert_eq!(attempts[0], first);
        assert_eq!(attempts[1], second);
    }

    std::fs::remove_file(&second).expect("remove rebuilt snapshot");
    let failed = execute(&definition, json!({"command": LOGIN_CHECK}), &ctx)
        .await
        .expect("command succeeds after rebuild failure");
    assert_warning(&failed.details, RECREATING);
    let content = text_output(&failed);
    assert_eq!(content.trim_end(), "LOGIN");
    assert!(!content.contains(RECREATING));
    assert_eq!(attempts.lock().expect("attempts").len(), 3);
    assert_eq!(snapshot_files(&fixture.snapshots).len(), 0);
}

#[tokio::test]
async fn snapshot_alias_visible() {
    let fixture = Fixture::new();
    fixture.write_rc("alias ll='ls -l'\n");
    let definition = fixture.definition(Some(fixture.provider()), false);
    let ctx = TestContext::with_trust(&fixture.cwd, true);

    let result = execute(&definition, json!({"command": "type ll"}), &ctx)
        .await
        .expect("alias is visible");
    assert!(text_output(&result).contains("ll is aliased"));
}

#[tokio::test]
async fn snapshot_is_loaded_for_login_shell() {
    let fixture = Fixture::new();
    fixture.write_rc("alias ll='ls -l'\n");
    let definition = fixture.definition(Some(fixture.provider()), true);
    let ctx = TestContext::with_trust(&fixture.cwd, true);

    let result = execute(
        &definition,
        json!({"command": "shopt -q login_shell && echo LOGIN; type ll"}),
        &ctx,
    )
    .await
    .expect("login and loaded snapshot are both active");
    let content = text_output(&result);
    assert_eq!(content.lines().next(), Some("LOGIN"));
    assert!(content.contains("ll is aliased"));
    fixture.only_snapshot();
}
