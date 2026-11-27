//! WP03-S7c：interactive 侧配置热加载的主题刷新与提示（AC23a）

#![allow(
    clippy::await_holding_lock,
    reason = "主题初始化是进程级状态，同文件的用例必须串行"
)]

mod common;

use std::fs;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use kiana_ai::providers::faux::FauxCore;
use kiana_config::settings::TuiMode;
use kiana_config::settings::watch::POLL_INTERVAL_MS;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_session::agent_session::AgentSessionEvent;
use serde_json::json;
use tempfile::TempDir;
use tokio::time::{Instant, sleep, timeout, timeout_at};

static THEME_LOCK: Mutex<()> = Mutex::new(());

fn theme() -> MutexGuard<'static, ()> {
    let guard = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    kiana_theme::init_theme(Some("dark"), false);
    guard
}

struct Fixture {
    mode: InteractiveMode,
    cwd: String,
    _agent_dir: String,
    _faux: FauxCore,
    _engine: common::TestEngine,
    _project_root: TempDir,
    _runtime_root: TempDir,
}

async fn fixture() -> Fixture {
    let project_root = tempfile::tempdir().expect("project root");
    let cwd = project_root.path().join("project");
    let settings_dir = cwd.join(".kiana");
    // watcher 启动前就有目录和文件，避免等待缺失目录的重试。
    fs::create_dir_all(&settings_dir).expect("project settings dir");
    fs::write(
        settings_dir.join("settings.json"),
        kiana_json::stringify(&json!({"theme": "dark"})),
    )
    .expect("write initial project settings");

    let common::RuntimeHost {
        runtime,
        faux,
        temp_dir,
        cwd,
        agent_dir,
        engine,
        ..
    } = common::runtime_host(common::RuntimeHostOptions {
        cwd: Some(cwd.to_string_lossy().into_owned()),
        agent_settings: Some(json!({"theme": "dark"})),
        ..common::RuntimeHostOptions::new()
    })
    .await;
    let mode = InteractiveMode::new(
        runtime,
        InteractiveModeOptions {
            terminal: Some(Box::new(common::TestTerminal::new())),
            tui_mode: Some(TuiMode::Regular),
            ..Default::default()
        },
    );
    Fixture {
        mode,
        cwd,
        _agent_dir: agent_dir,
        _faux: faux,
        _engine: engine,
        _project_root: project_root,
        _runtime_root: temp_dir,
    }
}

#[tokio::test(flavor = "current_thread")]
async fn external_settings_edit_applies_theme_within_one_second() {
    let _theme = theme();
    common::run_local(async {
        let mut fixture = fixture().await;
        fixture.mode.init().await;
        assert!(fixture.mode.settings_manager().is_project_trusted());
        assert_eq!(kiana_theme::current_theme_name().as_deref(), Some("dark"));

        fs::write(
            Path::new(&fixture.cwd).join(".kiana/settings.json"),
            kiana_json::stringify(&json!({"theme": "light"})),
        )
        .expect("write external project settings");

        let deadline = Instant::now() + Duration::from_secs(1);
        let poll_interval = Duration::from_millis(POLL_INTERVAL_MS);
        timeout_at(deadline, async {
            while kiana_theme::current_theme_name().as_deref() != Some("light") {
                sleep(poll_interval).await;
            }
        })
        .await
        .expect("外部配置变更后，主题未在 1 秒内刷新为 light");
        assert_eq!(
            fixture.mode.settings_manager().get_theme().as_deref(),
            Some("light")
        );

        let rendered = timeout(Duration::from_millis(500), async {
            loop {
                let rendered = fixture.mode.chat_render_text();
                if rendered.contains("配置已热加载") {
                    break rendered;
                }
                sleep(poll_interval).await;
            }
        })
        .await
        .expect("聊天区未在 500 毫秒内显示配置热加载提示");
        assert!(rendered.contains("project_settings"), "{rendered}");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn blocked_config_change_renders_reason_warning() {
    let _theme = theme();
    common::run_local(async {
        let mut fixture = fixture().await;
        fixture.mode.init().await;
        let reason = "project settings changed but the project is not trusted";
        fixture
            .mode
            .test_handle_event(&AgentSessionEvent::ConfigChanged {
                file: "/tmp/settings.json".into(),
                source: "user_settings".into(),
                keys: vec!["theme".into()],
                applied: false,
                block_reason: Some(reason.into()),
            })
            .await;
        let rendered = fixture.mode.chat_render_text();
        assert!(rendered.contains("配置变更未生效"), "{rendered}");
        assert!(rendered.contains(reason), "{rendered}");
    })
    .await;
}
