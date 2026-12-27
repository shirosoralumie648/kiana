//! 执行者启动自检和接单前复查：模型与凭据、沙箱、允许目录。
//! 只读检查本地设置和凭据，不真实调用模型，也不把本地路径或上游报错原文上报云端。
use super::Config;
use kiana_ai::auth::types::{AuthOperationOptions, Credential};
use kiana_config::cloud::now_ms;
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};
use kiana_pm_core::reasons;
use kiana_sandbox::SandboxManager;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Problem {
    pub code: &'static str,
    /// 只打印在本机终端，不写入回执、协议或云端。
    pub detail: String,
    pub fix: &'static str,
}

impl Problem {
    pub(super) fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
            fix: reasons::fix_hint(code),
        }
    }

    fn line(&self) -> String {
        format!(
            "- {}：{} 修复：{}",
            reasons::label(self.code).unwrap_or("原因未知"),
            self.detail,
            self.fix
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ModelCheck {
    /// 当前默认设置解析出的模型，形如 `provider/model`。
    pub display: String,
    pub problem: Option<Problem>,
}

impl ModelCheck {
    fn failed(display: impl Into<String>, code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            display: display.into(),
            problem: Some(Problem::new(code, detail)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Report {
    pub model: Option<String>,
    pub problems: Vec<Problem>,
}

impl Report {
    pub fn ready(&self) -> bool {
        self.problems.is_empty()
    }

    /// 上报给云端的固定原因类别；多条问题时取第一条。
    pub fn reason(&self) -> Option<&'static str> {
        self.problems.first().map(|problem| problem.code)
    }

    pub fn lines(&self) -> Vec<String> {
        self.problems.iter().map(Problem::line).collect()
    }
}

/// 启动自检：模型与凭据、沙箱、允许目录。
pub(super) async fn preflight(config: &Config) -> Report {
    let model = check_model(&config.agent).await;
    let mut problems = Vec::new();
    if let Some(problem) = model.problem {
        problems.push(problem);
    }
    if let Some(problem) = check_sandbox(config) {
        problems.push(problem);
    }
    if let Some(problem) = check_workspaces(config) {
        problems.push(problem);
    }
    Report {
        model: (!model.display.is_empty()).then_some(model.display),
        problems,
    }
}

/// 运行中复查：模型与凭据、允许目录。沙箱只在启动时检查，结果由调用方保留。
pub(super) async fn recheck(config: &Config) -> Report {
    let model = check_model(&config.agent).await;
    let mut problems = Vec::new();
    if let Some(problem) = model.problem {
        problems.push(problem);
    }
    if let Some(problem) = check_workspaces(config) {
        problems.push(problem);
    }
    Report {
        model: (!model.display.is_empty()).then_some(model.display),
        problems,
    }
}

/// 读取设备当前默认设置并确认模型存在、凭据可用。不联网、不真实调用模型。
pub(super) async fn check_model(agent: &Path) -> ModelCheck {
    let agent_dir = agent.to_string_lossy();
    let settings = SettingsManager::create_with_policy_and_options(
        &agent_dir,
        &agent_dir,
        SettingsLoadPolicy {
            read_only: true,
            skip_user_project_local: false,
        },
        SettingsManagerCreateOptions {
            project_trusted: Some(false),
        },
    );
    let provider = settings.get_default_provider().unwrap_or_default();
    let model = settings.get_default_model().unwrap_or_default();
    let provider = provider.trim();
    let model = model.trim();
    if provider.is_empty() || model.is_empty() {
        return ModelCheck::failed("", reasons::NO_MODEL, "没有设置默认渠道或默认模型。");
    }
    let store =
        match crate::credential_store_factory::InvocationCredentialStore::open(&settings, true)
            .await
        {
            Ok(store) => store,
            Err(_) => {
                return ModelCheck::failed(
                    format!("{provider}/{model}"),
                    reasons::MODEL_AUTH_FAILED,
                    "无法读取模型凭据存储。",
                );
            }
        };
    let credentials = store.store();
    let runtime =
        match crate::cli::auth_check::create_auth_check_model_runtime(credentials.clone()).await {
            Ok(runtime) => runtime,
            Err(_) => {
                return ModelCheck::failed(
                    format!("{provider}/{model}"),
                    reasons::NO_MODEL,
                    "模型配置无法加载。",
                );
            }
        };
    if runtime.get_error().is_some() {
        return ModelCheck::failed(
            format!("{provider}/{model}"),
            reasons::NO_MODEL,
            "模型配置无法加载。",
        );
    }
    let Some(found) = runtime.get_models(None).into_iter().find(|candidate| {
        candidate.id.eq_ignore_ascii_case(model)
            && candidate.provider.eq_ignore_ascii_case(provider)
    }) else {
        return ModelCheck::failed(
            format!("{provider}/{model}"),
            reasons::NO_MODEL,
            "当前默认渠道下找不到这个模型。",
        );
    };
    let display = format!("{}/{}", found.provider, found.id);
    let options = AuthOperationOptions::default();
    match credentials.read(&found.provider, options.clone()).await {
        Ok(Some(credential)) if credential_expired(&credential, now_ms() as f64) => {
            return ModelCheck::failed(display, reasons::MODEL_AUTH_FAILED, "模型凭据已过期。");
        }
        Err(_) => {
            return ModelCheck::failed(display, reasons::MODEL_AUTH_FAILED, "无法读取模型凭据。");
        }
        _ => {}
    }
    match runtime.check_auth(&found.provider, options).await {
        Ok(Some(_)) => ModelCheck {
            display,
            problem: None,
        },
        Ok(None) => ModelCheck::failed(
            display,
            reasons::MODEL_AUTH_FAILED,
            "模型渠道没有可用凭据。",
        ),
        Err(_) => ModelCheck::failed(display, reasons::MODEL_AUTH_FAILED, "模型渠道鉴权失败。"),
    }
}

/// OAuth 凭证带绝对毫秒过期时间；`0` 表示没有设置过期时间。
pub(super) fn credential_expired(credential: &Credential, now_ms: f64) -> bool {
    match credential {
        Credential::OAuth(oauth) => oauth.expires > 0.0 && oauth.expires <= now_ms,
        Credential::ApiKey(_) => false,
    }
}

/// 只在允许执行时检查沙箱；显式关闭或策略不需要沙箱时 `from_env` 返回 `None`。
pub(super) fn check_sandbox(config: &Config) -> Option<Problem> {
    if !config.ceiling.allow_execute {
        return None;
    }
    let cwd = config
        .projects
        .values()
        .next()
        .or_else(|| config.ceiling.allowed_workspace_roots.first())?
        .clone();
    match SandboxManager::from_env(&cwd) {
        Some(manager) if !manager.is_available() => Some(Problem::new(
            reasons::SANDBOX_FAILED,
            "本机沙箱后端不可用。",
        )),
        _ => None,
    }
}

/// 每个允许目录必须可读；开启 `--allow-write` 时还要真的能写入。
pub(super) fn check_workspaces(config: &Config) -> Option<Problem> {
    for root in &config.ceiling.allowed_workspace_roots {
        if std::fs::read_dir(root).is_err() {
            return Some(Problem::new(
                reasons::WORKSPACE_UNAVAILABLE,
                format!("允许目录不可用：{}。", root.display()),
            ));
        }
        if config.ceiling.allow_write {
            let probe = root.join(format!(
                ".kiana-write-check-{}",
                uuid::Uuid::new_v4().simple()
            ));
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&probe)
            {
                Ok(_) => {
                    let _ = std::fs::remove_file(&probe);
                }
                Err(_) => {
                    return Some(Problem::new(
                        reasons::WORKSPACE_NOT_WRITABLE,
                        format!("允许目录不可写：{}。", root.display()),
                    ));
                }
            }
        }
    }
    None
}
