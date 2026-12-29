//! WP05-S2：覆盖 AC04、AC05、AC06 和 AC16 的 shell timeout 契约。
//!
//! 记录型 ops 包装真实的 `create_local_bash_operations(None)`，避开默认沙箱路径，
//! 直接观察 spawn 前收到的生效秒数。显式超限按策略上限执行并在结果里说明，直连 ops 仍只校验协议。

use crate::search_shell_test_support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions, ShellSettings};
use kiana_ext_api::BoxFuture;
use kiana_ext_api::tool_result::{BashExecOptions, BashExecResult, BashOperations};
use kiana_ext_api::tool_types::ToolDefinition;
use kiana_tools::bash::{
    BashToolOptions, TimeoutPolicy, create_bash_tool_definition, create_local_bash_operations,
    resolve_timeout_ms, resolve_timeout_ms_with_policy, with_managed_timeout,
};
use serde_json::{Value, json};
use tempfile::TempDir;

use search_shell_test_support::{TestContext, execute, text_output};

/// 临时项目目录及其生效设置、策略。
struct PolicyFixture {
    _temp: TempDir,
    cwd: PathBuf,
    settings: ShellSettings,
    policy: TimeoutPolicy,
}

impl PolicyFixture {
    /// 走与会话工具接线相同的 SettingsManager 解析路径。
    fn from_shell_json(shell: Value) -> Self {
        let temp = TempDir::new().expect("temp dir");
        let agent_dir = temp.path().join("agent");
        let cwd = temp.path().join("project");
        std::fs::create_dir_all(&agent_dir).expect("agent dir");
        std::fs::create_dir_all(cwd.join(".kiana")).expect("project settings dir");
        std::fs::write(
            cwd.join(".kiana/settings.json"),
            kiana_json::js_object::stringify(&json!({ "shell": shell })),
        )
        .expect("write project settings");
        let manager = SettingsManager::create_with_options(
            cwd.to_str().expect("utf-8 cwd"),
            agent_dir.to_str().expect("utf-8 agent dir"),
            SettingsManagerCreateOptions {
                project_trusted: Some(true),
            },
        );
        let settings = manager.get_shell_settings();
        let policy = TimeoutPolicy::from_shell_settings(&settings);
        Self {
            _temp: temp,
            cwd,
            settings,
            policy,
        }
    }
}

fn policy_fixture(default_ms: u64, max_ms: u64) -> PolicyFixture {
    PolicyFixture::from_shell_json(json!({
        "defaultTimeoutMs": default_ms,
        "maxTimeoutMs": max_ms,
    }))
}

/// 记录每次 exec 的超时值，再委托给真实本地操作。
struct RecordingOps {
    inner: Arc<dyn BashOperations>,
    timeouts: Mutex<Vec<Option<f64>>>,
    calls: AtomicUsize,
}

impl RecordingOps {
    fn new() -> Self {
        Self {
            inner: create_local_bash_operations(None),
            timeouts: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
        }
    }

    fn timeouts(&self) -> Vec<Option<f64>> {
        self.timeouts.lock().expect("timeouts").clone()
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl BashOperations for RecordingOps {
    fn exec<'a>(
        &'a self,
        command: &'a str,
        cwd: &'a str,
        options: BashExecOptions<'a>,
    ) -> BoxFuture<'a, Result<BashExecResult, Box<dyn std::error::Error + Send + Sync>>> {
        self.timeouts
            .lock()
            .expect("timeouts")
            .push(options.timeout);
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.exec(command, cwd, options)
    }
}

fn fixture_definition(
    fixture: &PolicyFixture,
    operations: Arc<dyn BashOperations>,
) -> ToolDefinition {
    create_bash_tool_definition(
        fixture.cwd.to_string_lossy().into_owned(),
        Some(BashToolOptions {
            operations: Some(operations),
            expose_session_environment: false,
            timeout_policy: Some(fixture.policy),
            ..BashToolOptions::default()
        }),
    )
}

#[tokio::test]
async fn missing_timeout_uses_default() {
    let fixture = policy_fixture(1_000, 600_000);
    let recorded = Arc::new(RecordingOps::new());
    let definition = fixture_definition(&fixture, recorded.clone());
    let ctx = TestContext::new(&fixture.cwd);
    // 记录本次 detached shell 的会话 ID，避免匹配并发测试中同名的 sleep 进程。
    #[cfg(unix)]
    let command = "printf '%s' \"$$\" > shell.pid; sleep 2";
    #[cfg(not(unix))]
    let command = "sleep 2";
    let start = Instant::now();
    let error = execute(&definition, json!({ "command": command }), &ctx)
        .await
        .expect_err("must time out");
    // AC04 的 `timeout:1` 是 ops 协议串，工具层把它映射成用户可见的文案。
    assert_eq!(
        error.message,
        "Command timed out after 1 seconds\n\nIncrease the timeout parameter or run the command in the background (background=true) if it needs more time."
    );
    assert!(!error.message.contains("timeout:0"));
    assert_eq!(recorded.timeouts(), vec![Some(1.0)]);
    assert_eq!(recorded.calls(), 1);
    assert!(start.elapsed() < Duration::from_secs(5));

    #[cfg(unix)]
    {
        let session = std::fs::read_to_string(fixture.cwd.join("shell.pid")).expect("shell PID");
        // 最多重试八次，每次间隔 50ms，确认超时已终止 shell 会话里的 sleep。
        for attempt in 0..=8 {
            let status = tokio::process::Command::new("pgrep")
                .args(["-f", "-s", &session, "sleep 2"])
                .stdout(std::process::Stdio::null())
                .status()
                .await
                .expect("pgrep");
            if status.code() == Some(1) {
                return;
            }
            assert!(status.success(), "pgrep failed: {status}");
            assert!(attempt < 8, "sleep 2 still running in session {session}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

#[tokio::test]
async fn effective_seconds_passed_to_operations() {
    let fixture = policy_fixture(1_000, 600_000);
    let recorded = Arc::new(RecordingOps::new());
    let definition = fixture_definition(&fixture, recorded.clone());
    let result = execute(
        &definition,
        json!({ "command": "echo hi" }),
        &TestContext::new(&fixture.cwd),
    )
    .await
    .expect("echo succeeds");
    assert_eq!(recorded.timeouts(), vec![Some(1.0)]);
    assert!(text_output(&result).contains("hi"));
}

#[test]
fn resolve_uses_builtin_default() {
    let policy = TimeoutPolicy::default();
    assert_eq!(policy.default_ms, 120_000);
    assert_eq!(policy.max_ms, 600_000);
    assert_eq!(
        resolve_timeout_ms_with_policy(None, &policy).expect("builtin timeout"),
        120_000.0
    );
}

#[test]
fn invalid_default_falls_back_to_builtin() {
    let fixture = PolicyFixture::from_shell_json(json!({ "defaultTimeoutMs": 0 }));
    assert_eq!(fixture.settings.default_timeout_ms, 120_000);
    assert_eq!(fixture.settings.max_timeout_ms, 600_000);
    assert_eq!(fixture.policy, TimeoutPolicy::builtin());

    let mut settings = ShellSettings::defaults(Path::new(""));
    for default_ms in [0, 900_000] {
        settings.default_timeout_ms = default_ms;
        assert_eq!(
            TimeoutPolicy::from_shell_settings(&settings),
            TimeoutPolicy::builtin()
        );
    }
    settings.max_timeout_ms = 0;
    assert_eq!(
        TimeoutPolicy::from_shell_settings(&settings),
        TimeoutPolicy::builtin()
    );
}

#[tokio::test]
async fn fast_command_not_killed() {
    let fixture = policy_fixture(1_000, 600_000);
    let recorded = Arc::new(RecordingOps::new());
    let definition = fixture_definition(&fixture, recorded.clone());
    let result = execute(
        &definition,
        json!({ "command": "true" }),
        &TestContext::new(&fixture.cwd),
    )
    .await
    .expect("true succeeds");
    assert_ne!(result.is_error, Some(true));
    assert_eq!(
        result
            .structured_content
            .as_ref()
            .expect("structured result")["exit_code"],
        0
    );
    assert_eq!(recorded.timeouts(), vec![Some(1.0)]);
    assert!(!text_output(&result).contains("timed out"));
}

#[tokio::test]
async fn direct_exec_keeps_no_default() {
    assert_eq!(resolve_timeout_ms(None).expect("protocol timeout"), None);
    let temp = TempDir::new().expect("temp dir");
    let cwd = temp.path().to_str().expect("utf-8 cwd");
    let operations = create_local_bash_operations(None);
    let on_data = |_: &[u8]| {};
    let exec = operations.exec(
        "sleep 0.8",
        cwd,
        BashExecOptions {
            on_data: &on_data,
            signal: None,
            timeout: None,
            env: None,
            login: false,
        },
    );
    tokio::pin!(exec);
    assert!(
        tokio::time::timeout(Duration::from_millis(200), exec.as_mut())
            .await
            .is_err()
    );
    // 保留同一 exec future，等子进程自然退出后回收并清除 PID 跟踪。
    tokio::time::sleep(Duration::from_millis(900)).await;
    let result = exec.await.expect("direct command exits naturally");
    assert_eq!(result.exit_code, Some(0));
}

#[tokio::test]
async fn explicit_timeout_over_max_is_clamped_and_reported() {
    let fixture = policy_fixture(120_000, 600_000);
    let recorded = Arc::new(RecordingOps::new());
    let definition = fixture_definition(&fixture, recorded.clone());
    let ctx = TestContext::new(&fixture.cwd);
    let marker = fixture.cwd.join("marker");
    let result = execute(
        &definition,
        json!({ "command": "sh -c 'touch marker'", "timeout": 900 }),
        &ctx,
    )
    .await
    .expect("over maximum is clamped instead of rejected");
    assert_ne!(result.is_error, Some(true));
    assert_eq!(recorded.calls(), 1);
    assert_eq!(recorded.timeouts(), vec![Some(600.0)]);
    assert!(marker.exists());
    assert!(text_output(&result).contains(
        "Requested timeout 900 seconds exceeds maximum 600 seconds; using 600 seconds instead."
    ));

    // `true` 立即结束，即使传入的真实 ops 超时是 600 秒。
    let result = execute(
        &definition,
        json!({ "command": "true", "timeout": 600 }),
        &ctx,
    )
    .await
    .expect("maximum is inclusive");
    assert_ne!(result.is_error, Some(true));
    assert!(!text_output(&result).contains("exceeds maximum"));
    let result = execute(
        &definition,
        json!({ "command": "true", "timeout": 600.0001 }),
        &ctx,
    )
    .await
    .expect("fractional excess is clamped");
    assert_ne!(result.is_error, Some(true));
    assert!(text_output(&result).contains(
        "Requested timeout 600.0001 seconds exceeds maximum 600 seconds; using 600 seconds instead."
    ));
    assert_eq!(
        recorded.timeouts(),
        vec![Some(600.0), Some(600.0), Some(600.0)]
    );
}

/// #420：把毫秒数当秒传（`timeout: 5000`）时按上限 600 秒执行并说明，不再直接失败。
#[tokio::test]
async fn timeout_5000_is_clamped_to_maximum_and_reported() {
    let fixture = policy_fixture(120_000, 600_000);
    let recorded = Arc::new(RecordingOps::new());
    let definition = fixture_definition(&fixture, recorded.clone());
    let result = execute(
        &definition,
        json!({ "command": "true", "timeout": 5000 }),
        &TestContext::new(&fixture.cwd),
    )
    .await
    .expect("5000 seconds is clamped to the maximum");
    assert_ne!(result.is_error, Some(true));
    assert_eq!(recorded.timeouts(), vec![Some(600.0)]);
    assert!(text_output(&result).contains(
        "Requested timeout 5000 seconds exceeds maximum 600 seconds; using 600 seconds instead."
    ));
}

#[tokio::test]
async fn max_timeout_from_settings() {
    let fixture = policy_fixture(120_000, 1_800_000);
    let recorded = Arc::new(RecordingOps::new());
    let definition = fixture_definition(&fixture, recorded.clone());
    let ctx = TestContext::new(&fixture.cwd);
    // `true` 同样不会等待 900 秒才返回。
    let result = execute(
        &definition,
        json!({ "command": "true", "timeout": 900 }),
        &ctx,
    )
    .await
    .expect("custom maximum admits 900 seconds");
    assert_ne!(result.is_error, Some(true));
    assert_eq!(recorded.timeouts(), vec![Some(900.0)]);
    let result = execute(
        &definition,
        json!({ "command": "true", "timeout": 1801 }),
        &ctx,
    )
    .await
    .expect("above custom maximum is clamped");
    assert_ne!(result.is_error, Some(true));
    assert!(text_output(&result).contains(
        "Requested timeout 1801 seconds exceeds maximum 1800 seconds; using 1800 seconds instead."
    ));
    assert_eq!(recorded.timeouts(), vec![Some(900.0), Some(1800.0)]);
}

#[test]
fn timeout_unit_conversion() {
    let policy = TimeoutPolicy {
        default_ms: 120_000,
        max_ms: 1_800_000,
    };
    let value =
        resolve_timeout_ms_with_policy(Some(900.0), &policy).expect("valid explicit timeout");
    assert!(899_999.999 < value && value < 900_000.001);
    assert_eq!(value, 900_000.0);

    let fractional_maximum = TimeoutPolicy {
        default_ms: 1_000,
        max_ms: 2_007,
    };
    // 乘回毫秒时可能舍入到 2007 以上，schema 展示的边界值仍应通过校验。
    assert_eq!(
        resolve_timeout_ms_with_policy(Some(2.007), &fractional_maximum)
            .expect("inclusive maximum"),
        2.007 * 1000.0
    );
    assert_eq!(
        resolve_timeout_ms_with_policy(Some(2.007_000_1), &fractional_maximum)
            .expect_err("must reject above the fractional maximum")
            .message,
        "Invalid timeout: maximum is 2.007 seconds"
    );
}

#[tokio::test]
async fn managed_timeout_scope_skips_tool_timeout_but_keeps_validation() {
    let fixture = policy_fixture(1_000, 600_000);
    let recorded = Arc::new(RecordingOps::new());
    let definition = fixture_definition(&fixture, recorded.clone());
    let ctx = TestContext::new(&fixture.cwd);
    // 默认 1 秒；宿主管理超时时运行 1.3 秒仍成功，ops 收到 None。
    let result = with_managed_timeout(execute(
        &definition,
        json!({ "command": "sleep 1.3; echo finished" }),
        &ctx,
    ))
    .await
    .expect("scope disables tool timeout");
    assert_ne!(result.is_error, Some(true));
    assert!(text_output(&result).contains("finished"));
    assert_eq!(recorded.timeouts(), vec![None]);

    // 模型参数中的旧标记不能接管超时。
    let error = execute(
        &definition,
        json!({ "command": "sleep 2", "_kiana_no_timeout": true }),
        &ctx,
    )
    .await
    .expect_err("tool arguments cannot disable the default timeout");
    assert!(error.message.contains("Command timed out after 1 seconds"));
    assert_eq!(recorded.timeouts(), vec![None, Some(1.0)]);

    // 宿主管理超时仍会验证 timeout 参数，且不会调用 ops 执行无效请求。
    for timeout in [json!(0), Value::Null, json!("5")] {
        let error = with_managed_timeout(execute(
            &definition,
            json!({ "command": "true", "timeout": timeout }),
            &ctx,
        ))
        .await
        .expect_err("invalid timeout still rejected");
        assert_eq!(
            error.message,
            "Invalid timeout: must be a finite number of seconds"
        );
    }
    assert_eq!(recorded.calls(), 2);
}

#[tokio::test]
async fn invalid_timeout_text_unchanged() {
    let fixture = policy_fixture(1_000, 600_000);
    let recorded = Arc::new(RecordingOps::new());
    let definition = fixture_definition(&fixture, recorded.clone());
    let ctx = TestContext::new(&fixture.cwd);
    for timeout in [json!(0), json!(-1), Value::Null, json!("5")] {
        let error = execute(
            &definition,
            json!({ "command": "true", "timeout": timeout }),
            &ctx,
        )
        .await
        .expect_err("must reject invalid timeout");
        assert_eq!(
            error.message,
            "Invalid timeout: must be a finite number of seconds"
        );
    }
    assert_eq!(recorded.calls(), 0);
}

#[test]
fn timeout_unit_compat() {
    assert_eq!(
        resolve_timeout_ms_with_policy(Some(30.0), &TimeoutPolicy::default())
            .expect("legacy transcript timeout"),
        30_000.0
    );
}
