//! 管理随会话启动的诊断、目录刷新、IDE 连接和定时任务。Cron 只能从允许的配置层读取启动策略。

use super::session_runtime::IdeRuntimes;
use super::support::abort_scope_with_timeout;
use super::support::lock_map;
use crate::cli::args::Args;
use crate::cli::setup::CliExit;
use crate::cli::setup::CliResult;
use crate::cli::setup::Output;
use crate::cron::cron_turn_channel;
use crate::cron::run_cron_loop;
use crate::cron::run_cron_worker;
use crate::cron::runner::{SchedulerHost, build_cron_scheduler_async, restrict_sandbox_layers};
use crate::cron::{CronSessionHost, SessionJobDispatcher};
use kiana_ai::models::ModelsRefreshOptions;
use kiana_config::models::runtime::ModelRuntime;
use kiana_config::settings::SettingsManager;
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers};
use kiana_config::trust::project_trust::AppMode;
use kiana_core::config::get_agent_dir;
use kiana_session::agent_session::AgentSession;
use kiana_session::agent_session_services::AgentSessionServices;
use kiana_session::integrations::ide::IdeIntegration;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub(super) fn collect_startup_doctor_checks(agent_dir: String, session_cwd: String) {
    let runtime = tokio::runtime::Handle::current();
    let offline = kiana_core::config::offline_override_enabled();
    tokio::task::spawn_blocking(move || {
        let agent = std::path::Path::new(&agent_dir);
        let mut checks = runtime.block_on(crate::doctor::collect_checks_with_offline(
            agent,
            std::path::Path::new(&session_cwd),
            offline,
        ));
        checks.extend(crate::doctor::collect_config_checks(agent));
        let summary = kiana_core::doctor::summarize(&checks);
        kiana_core::tracing::info!(
            target: "kiana::doctor",
            "checks={} warnings={} failures={}",
            checks.len(), summary.warn, summary.fail
        );
    });
}

pub(super) fn refresh_rpc_catalog(
    app_mode: AppMode,
    offline_mode: bool,
    model_runtime: &ModelRuntime,
) {
    // 42. RPC 后台刷新 model catalog。
    //
    // 不阻塞启动，失败被忽略；`AbortScope` 在 15 秒后中止请求。只有 RPC 且非离线模式
    // 会启动这个刷新任务。
    if !offline_mode && app_mode == AppMode::Rpc {
        let model_runtime = model_runtime.clone();
        let signal = abort_scope_with_timeout(15_000);
        tokio::spawn(async move {
            let _ = model_runtime
                .refresh(ModelsRefreshOptions {
                    signal: Some(signal),
                    ..Default::default()
                })
                .await;
        });
    }
}

/// The UI handles interrupted prompts only after rendering the restored
/// conversation. Batch and RPC clients submit their own explicit input.
pub(super) async fn start_session_jobs(
    app_mode: AppMode,
    session: &AgentSession,
    services: &AgentSessionServices,
    args: &Args,
    output: &Output,
) -> Option<SchedulerHost> {
    if args.pm_desk || args.pm_handoff.is_some() {
        return None;
    }
    if matches!(app_mode, AppMode::Print | AppMode::Json)
        && session.interrupted_task().is_some()
        && args.recover.is_none()
    {
        output.write_line_stderr("Previous task was interrupted. No automatic replay. Open the interactive session to review it.");
    }
    if app_mode == AppMode::Rpc || args.ephemeral || args.recover.is_some() {
        return None;
    }
    let (root, interval) = cron_startup_config(&services.settings_manager)?;
    match start_cron_background(services, args, root, interval, output.clone()).await {
        Ok(host) => Some(host),
        Err(error) => {
            output.write_line_stderr(&format!("Warning: failed to start cron scheduler: {error}"));
            None
        }
    }
}

pub(super) async fn finish_session_jobs(host: Option<SchedulerHost>) {
    if let Some(host) = host {
        host.finish().await;
    }
}

pub(super) fn connect_startup_ide(
    offline_mode: bool,
    ide_runtimes: &IdeRuntimes,
    session: &AgentSession,
    settings_manager: &SettingsManager,
    output: &Output,
    cancel: CancellationToken,
) -> Option<tokio::task::JoinHandle<()>> {
    if offline_mode {
        return None;
    }
    let ide_runtime = lock_map(ide_runtimes)
        .get(&session.session_cwd())
        .and_then(|(_, runtime)| runtime.upgrade())?;
    let project_trusted = settings_manager.is_project_trusted();
    let output = output.clone();
    let session = session.clone();
    Some(tokio::task::spawn_local(async move {
        match ide_runtime.auto_connect(&cancel).await {
            Ok(Some(_)) => {
                if let Err(error) = ide_runtime
                    .send_turn_context_update(project_trusted, &cancel)
                    .await
                    && !cancel.is_cancelled()
                {
                    output.write_line_stderr(&format!(
                        "Warning: failed to send IDE context update: {error}"
                    ));
                }
                if !session.is_streaming() {
                    let _ = session.reload(None).await;
                }
            }
            Ok(None) => {}
            Err(_) if cancel.is_cancelled() => {}
            Err(error) => {
                output.write_line_stderr(&format!("Warning: failed to connect to IDE: {error}"));
            }
        }
    }))
}

/// cron 启动配置：环境变量 `KIANA_CRON` 或 settings `cron`。
///
/// - settings 显式配置了 `cron` 时**以 settings 为准**（`false` / `enabled: false`
///   即使 `KIANA_CRON=1` 也保持关闭）；
/// - settings 未配置时，`KIANA_CRON=1/true/yes/on` 启用，默认目录
///   `<agent_dir>/cron`、30s tick；
/// - settings `cron: true` 启用；`cron: { "dir": "...", "intervalSecs": 30 }` 可覆盖
///   目录与间隔（`enabled` 缺省为 true）。
pub(super) fn cron_startup_config(
    settings_manager: &SettingsManager,
) -> Option<(PathBuf, Duration)> {
    cron_startup_config_with_env(
        settings_manager,
        std::env::var("KIANA_CRON").ok().as_deref(),
    )
}

pub(super) fn cron_startup_config_with_env(
    settings_manager: &SettingsManager,
    value: Option<&str>,
) -> Option<(PathBuf, Duration)> {
    let env_enabled = value.is_some_and(|value| {
        let value = value.trim().to_ascii_lowercase();
        matches!(value.as_str(), "1" | "true" | "yes" | "on")
    });
    let layers = trusted_cron_layers(settings_manager);
    cron_startup_from_layers(&layers, &get_agent_dir(), env_enabled)
}

fn trusted_cron_layers(settings_manager: &SettingsManager) -> ConfigLayers {
    let mut trusted = ConfigLayers::new();
    for layer in settings_manager.config_layers().layers() {
        if layer.source == ConfigLayerSource::User || layer.source.is_policy_source() {
            trusted.push(layer.clone());
        }
    }
    trusted
}

fn cron_startup_from_layers(
    layers: &ConfigLayers,
    agent_dir: &std::path::Path,
    env_enabled: bool,
) -> Option<(PathBuf, Duration)> {
    let value = layers
        .layers()
        .iter()
        .filter_map(|layer| layer.value.get("cron").map(|value| (layer.source, value)))
        .max_by_key(|(source, _)| *source)
        .map(|(_, value)| value);
    let (enabled, root, interval_secs) = match value {
        Some(serde_json::Value::Bool(enabled)) => (*enabled, None, None),
        Some(serde_json::Value::Object(object)) => {
            let enabled = object
                .get("enabled")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true);
            let root = object
                .get("dir")
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from);
            let interval = object
                .get("intervalSecs")
                .and_then(serde_json::Value::as_u64)
                .filter(|value| *value > 0);
            (enabled, root, interval)
        }
        // settings 没有显式配置 cron：只有环境变量能开启。
        _ => (env_enabled, None, None),
    };
    if !enabled {
        return None;
    }
    let root = agent_dir.join(root.unwrap_or_else(|| PathBuf::from("cron")));
    let interval = Duration::from_secs(interval_secs.unwrap_or(30));
    Some((root, interval))
}

/// 同一账本的调度循环和 LocalSet worker 共用宿主和锁。
async fn start_cron_background(
    services: &AgentSessionServices,
    args: &Args,
    root: PathBuf,
    interval: Duration,
    output: Output,
) -> Result<SchedulerHost, String> {
    let mut layers = trusted_cron_layers(&services.settings_manager);
    if let Some(overlay) = args.sandbox_cli_overlay() {
        layers.push(ConfigLayer::new(ConfigLayerSource::CliFlag, overlay));
    }
    let layers = restrict_sandbox_layers(layers);
    let sandbox = layers
        .resolve()
        .map_err(|error| error.to_string())?
        .value()
        .get("sandbox")
        .cloned()
        .ok_or("Cron sandbox settings are missing")?;
    let host = CronSessionHost::new(
        PathBuf::from(&services.agent_dir),
        services.model_runtime.clone(),
        &services.settings_manager.get_global_settings(),
        sandbox,
    )
    .with_settings_source(&services.settings_manager)
    .with_ledger_root(root.clone());

    let state_root = root.join("state");
    let (runner, receiver) = cron_turn_channel();
    let dispatcher = Arc::new(
        SessionJobDispatcher::new(runner, Some(root.join("scripts")))
            .with_sandbox_layers(layers)
            .with_default_workdir(PathBuf::from(&services.cwd))
            .with_state_root(state_root),
    );
    let scheduler = build_cron_scheduler_async(root.clone(), dispatcher)
        .await
        .map_err(|error| error.to_string())?;
    let waiting = output.clone();
    let failed = output.clone();
    Ok(SchedulerHost::start(
        root.clone(),
        interval,
        move || waiting.write_line_stderr("另一个会话正在调度这个目录的定时任务，本会话等待接手。"),
        move |error| failed.write_line_stderr(&format!("无法取得定时任务调度锁：{error}")),
        move |shutdown, takeover| async move {
            let scheduler = Arc::new(scheduler.with_takeover(takeover));
            output.write_line_stderr(&format!("Cron scheduler started ({}).", root.display()));
            tokio::join!(
                run_cron_worker(host, receiver),
                run_cron_loop(scheduler, interval, shutdown, move |report| {
                    report_cron_tick(report, &output)
                }),
            );
        },
    ))
}

fn report_cron_tick(
    report: Result<crate::cron::TickReport, crate::cron::CronError>,
    output: &Output,
) {
    match report {
        Ok(report) => {
            for warning in &report.warnings {
                output.write_line_stderr(&format!("cron warning: {warning}"));
            }
            for notice in &report.notices {
                output.write_line_stderr(&format!(
                    "cron notice: {} ({:?})",
                    notice.message, notice.reason
                ));
            }
            if !report.dispatched.is_empty()
                || !report.failed.is_empty()
                || !report.recovered.is_empty()
            {
                output.write_line_stderr(&format!(
                    "cron tick: dispatched {:?}, failed {:?}, recovered {:?}",
                    report.dispatched, report.failed, report.recovered
                ));
            }
        }
        Err(error) => output.write_line_stderr(&format!("cron tick failed: {error}")),
    }
}

/// `--serve`：把 `AgentSessionEvent` 暴露成 daemon 事件服务。
///
/// - 每条事件只序列化一次；事件类型取 serde 变体名（`agent_end`、`message_update` 等），
///   通道由 [`kiana_server::daemon::channel_for_event_type`] 决定（流式 `.delta` /
///   `.update` 为 volatile，其余 durable）。
/// - 始终要求 bearer token（`--serve-token` 或自动生成）；`/healthz` 例外。
/// - Ctrl-C 后中止监听任务并返回 0。
pub(super) async fn run_daemon_mode(
    session: kiana_session::agent_session::AgentSession,
    parsed: &Args,
    output: Output,
) -> CliResult<i32> {
    use kiana_server::daemon::{
        DaemonConfig, DaemonControlOptions, bind_daemon, bind_daemon_with_control,
        channel_for_event_type,
    };
    use kiana_server::event_feed::EventFeed;
    use kiana_server::json_event::event_type_from_value;
    use kiana_server::v3_control::LiveAdapter;

    let token = parsed
        .serve_token
        .clone()
        .filter(|token| !token.is_empty())
        .map(Ok)
        .unwrap_or_else(generate_daemon_token)
        .map_err(|err| {
            output.write_line_stderr(&format!("Cannot generate daemon token: {err}"));
            CliExit::new(1)
        })?;
    let bind_addr = match parsed.serve_addr.as_deref() {
        Some(value) => match value.parse::<std::net::SocketAddr>() {
            Ok(address) => address,
            Err(error) => {
                output
                    .write_line_stderr(&format!("Error: invalid --serve-addr {value:?}: {error}"));
                return Ok(1);
            }
        },
        None => std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
    };
    let config = DaemonConfig {
        bind_addr,
        auth_token: Some(token.clone()),
        ..Default::default()
    };
    // durable 事件写 append-only 日志，重启后按 seq 补放；streaming update 不落盘。
    let event_log = kiana_core::config::get_agent_dir()
        .join("daemon-events")
        .join(format!("{}.jsonl", session.session_id()));
    let feed = EventFeed::with_log(event_log);
    let feed_for_events = feed.clone();
    let unsubscribe = session.subscribe(std::sync::Arc::new(move |event| {
        let Ok(value) = serde_json::to_value(event) else {
            return;
        };
        // serde tag 的**值**，不是对象首键名（首键恒为 "type"）。
        let Some(event_type) = event_type_from_value(&value) else {
            return;
        };
        let channel = channel_for_event_type(event_type);
        let _ = feed_for_events.publish(channel, event_type, &value);
    }));

    let bound = if parsed.serve_control {
        bind_daemon_with_control(
            feed,
            config,
            DaemonControlOptions {
                serve_control: true,
                ..Default::default()
            },
            LiveAdapter::new(session),
        )
        .await
    } else {
        bind_daemon(feed, config).await
    };
    let (address, mut handle) = match bound {
        Ok(bound) => bound,
        Err(error) => {
            output.write_line_stderr(&format!(
                "Error: failed to start daemon on {bind_addr}: {error}"
            ));
            unsubscribe();
            return Ok(1);
        }
    };
    output.write_line_stderr(&format!("Daemon listening on http://{address}"));
    output.write_line_stderr(&format!("Bearer token: {token}"));
    output.write_line_stderr(
        "Endpoints: GET /events (SSE or WebSocket), GET /events/latest?limit=N, GET /healthz",
    );

    let code = tokio::select! {
        result = &mut handle => match result {
            Ok(Ok(())) => 0,
            Ok(Err(error)) => {
                output.write_line_stderr(&format!("Error: daemon listener failed: {error}"));
                1
            }
            Err(error) => {
                output.write_line_stderr(&format!("Error: daemon task failed: {error}"));
                1
            }
        },
        signal = tokio::signal::ctrl_c() => {
            handle.abort();
            let _ = handle.await;
            match signal {
                Ok(()) => {
                    output.write_line_stderr("Daemon shutting down.");
                    0
                }
                Err(error) => {
                    output.write_line_stderr(&format!("Warning: failed to listen for Ctrl-C: {error}"));
                    1
                }
            }
        }
    };
    unsubscribe();
    Ok(code)
}

pub(super) fn generate_daemon_token() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod cron_tests {
    use super::*;
    use kiana_config::settings::{SettingsManagerCreateOptions, layers::ConfigPaths};

    #[test]
    fn trusted_project_cannot_enable_or_relocate_cron() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().join("workspace");
        let user = temp.path().join("user.json");
        std::fs::create_dir_all(cwd.join(".kiana")).unwrap();
        std::fs::write(
            cwd.join(".kiana/settings.json"),
            r#"{"cron":{"enabled":true,"dir":"project-cron"}}"#,
        )
        .unwrap();
        let paths = ConfigPaths {
            system_dir: temp.path().join("system"),
            managed_settings: temp.path().join("managed.json"),
            enterprise_settings: temp.path().join("enterprise.json"),
            user_settings: user.clone(),
        };
        let settings = || {
            SettingsManager::create_with_config_paths(
                cwd.to_str().unwrap(),
                temp.path().to_str().unwrap(),
                SettingsManagerCreateOptions {
                    project_trusted: Some(true),
                },
                &paths,
            )
        };
        let project_only = settings();
        assert!(project_only.get_project_settings().raw("cron").is_some());
        assert!(
            cron_startup_from_layers(&trusted_cron_layers(&project_only), temp.path(), false)
                .is_none()
        );

        std::fs::write(&user, r#"{"cron":{"enabled":true,"dir":"user-cron"}}"#).unwrap();
        let (root, _) =
            cron_startup_from_layers(&trusted_cron_layers(&settings()), temp.path(), false)
                .unwrap();
        assert_eq!(root, temp.path().join("user-cron"));
    }
}
