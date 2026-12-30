//! Shared by the two native terminals. Directory requests must not block input.
use super::clean;
use kiana_ai::{
    models::ModelsRefreshOptions,
    types::{Model, ModelThinkingLevel},
};
use kiana_config::models::{
    remote_catalog::{CatalogMetadata, ModelCatalogSource},
    runtime::{CatalogRefresh, FieldSource, ModelProfile, ModelRuntime},
};
use kiana_session::{AgentSession, readonly_commands};
use std::{
    fmt::Write,
    time::{Duration, Instant},
};
use tokio::task::JoinHandle;

mod provenance;

#[derive(Default)]
pub(crate) struct Refresh {
    pending: Option<JoinHandle<Result<Vec<CatalogRefresh>, String>>>,
    forced: bool,
}

impl Drop for Refresh {
    fn drop(&mut self) {
        if let Some(task) = self.pending.take() {
            task.abort();
        }
    }
}

/// Keep HTTP bodies and full endpoint URLs out of terminal diagnostics.
pub(crate) fn probe_error(error: kiana_config::models::remote_catalog::DiscoveryError) -> String {
    use kiana_config::models::remote_catalog::DiscoveryError::*;
    match error {
        Status(401 | 403) | Auth => {
            "密钥无效或没有权限（401/403），请检查密钥和模型列表权限。".into()
        }
        Status(404) => "找不到模型列表（404），请核对服务地址和协议。".into(),
        Status(429) => "上游暂时限流（429），请稍后重试。".into(),
        Status(code) => format!("上游返回 HTTP {code}，请检查服务状态。"),
        Endpoint => {
            "请检查服务地址。不要包含账号、查询参数或密钥，非本机密钥连接请用 HTTPS。".into()
        }
        Timeout => "连接上游超时，请检查网络和服务状态。".into(),
        Offline => "离线模式无法验证密钥或请求模型列表，请联网后重试。".into(),
        Connect => "无法连接上游，请检查地址、网络和证书。".into(),
        InvalidCatalog => "上游没有返回有效的模型列表，请核对协议。".into(),
        _ => "无法读取模型列表，请核对渠道配置。".into(),
    }
}

impl Refresh {
    pub(crate) fn start(
        &mut self,
        runtime: &ModelRuntime,
        force: bool,
        provider: &str,
    ) -> Result<(), String> {
        if self.pending.is_some() {
            if !force {
                return Ok(());
            }
            return Err("目录仍在刷新，请稍候。".into());
        }
        if !force && kiana_core::config::is_offline_mode_enabled() {
            return Ok(());
        }
        let runtime = runtime.clone();
        let providers = (!provider.is_empty()).then(|| vec![provider.to_owned()]);
        self.forced = force;
        self.pending = Some(tokio::spawn(async move {
            if force {
                // Re-read local overrides too, even in offline mode. No central
                // provider metadata fetch is needed for a manual gateway update.
                runtime
                    .refresh(ModelsRefreshOptions {
                        providers: providers.clone(),
                        allow_network: Some(false),
                        ..Default::default()
                    })
                    .await
                    .map_err(|_| "读取本地模型配置失败。".to_owned())?;
                if runtime.get_error().is_some() {
                    return Err("模型配置有误，请检查 models.json 或 models.d。".into());
                }
            }
            // A targeted refresh may be the first use of a newly added models.d file.
            if providers
                .as_ref()
                .is_some_and(|ids| ids.iter().any(|id| runtime.get_provider(id).is_none()))
            {
                return Err("没有找到该渠道。请用 /model 查看渠道名。".into());
            }
            Ok(runtime
                .discover_configured_models(providers.as_deref(), force)
                .await)
        }));
        Ok(())
    }

    pub(crate) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        self.pending
            .as_ref()
            .map(|_| now + Duration::from_millis(25))
    }

    pub(crate) async fn poll(&mut self) -> Option<String> {
        if !self.pending.as_ref().is_some_and(|task| task.is_finished()) {
            return None;
        }
        let result = self.pending.take()?.await;
        let reports = match result {
            Ok(Ok(reports)) => reports,
            Ok(Err(error)) => return Some(error),
            Err(_) => return Some("模型目录刷新已中断。".into()),
        };
        if reports.is_empty() {
            return self.forced.then(|| {
                if kiana_core::config::is_offline_mode_enabled() {
                    "离线模式，已重读本地配置与模型缓存。".into()
                } else {
                    "已重读本地配置。当前没有启用远端发现的可用渠道。".into()
                }
            });
        }
        if let Some(report) = reports.iter().find(|r| r.warning.is_some()) {
            let label = if report.cached {
                "已用缓存"
            } else {
                "远端列表不可用"
            };
            return Some(format!(
                "{} · {label} · {}",
                clean(&report.provider),
                report.warning.as_deref().unwrap_or_default()
            ));
        }
        Some(format!(
            "已刷新 {} 个渠道，共 {} 个远端模型",
            reports.len(),
            reports.iter().map(|report| report.count).sum::<usize>()
        ))
    }
}

/// A catalog entry only describes a model. Check the provider's live auth
/// result too, including explicit anonymous gateways and virtual providers.
/// Never run a credential command on the UI thread.
pub(crate) fn available(session: &AgentSession) -> Vec<Model> {
    let runtime = session.model_runtime();
    let mut ready = std::collections::HashMap::new();
    runtime
        .get_available_snapshot()
        .into_iter()
        .filter(|model| {
            *ready.entry(model.provider.clone()).or_insert_with(|| {
                runtime.has_configured_auth(&model.provider)
                    && runtime.get_provider_auth_status(&model.provider).configured
            })
        })
        .collect()
}

pub(crate) fn lookup(session: &AgentSession, id: &str) -> Result<Model, String> {
    if id.is_empty() {
        return session
            .model()
            .filter(|_| readonly_commands::selected_model_id(session).is_some())
            .ok_or_else(|| "尚未选择模型。请用 /model 查看可用模型。".to_owned());
    }
    let models = available(session);
    if let Some(model) = models
        .iter()
        .find(|m| format!("{}/{}", m.provider, m.id) == id)
    {
        return Ok(model.clone());
    }
    let mut matching = models.into_iter().filter(|m| m.id == id);
    matching
        .next()
        .filter(|_| matching.next().is_none())
        .ok_or_else(|| "找不到唯一模型，请用 /model 选择渠道和模型。".to_owned())
}

pub(crate) fn label(runtime: &ModelRuntime, model: &Model) -> &'static str {
    if kiana_config::cloud::is_hosted_model(model) {
        return "云端目录";
    }
    let info = runtime.gateway_model_info(&model.provider, &model.id);
    match runtime.model_catalog_source(&model.provider, &model.id) {
        ModelCatalogSource::Define => "手动",
        ModelCatalogSource::Override if info.as_ref().is_some_and(|g| g.cached) => "缓存＋覆盖",
        ModelCatalogSource::Override if info.is_some() => "远端＋覆盖",
        ModelCatalogSource::Override => "已覆盖",
        ModelCatalogSource::Seed => "本地",
        ModelCatalogSource::Discovered if info.as_ref().is_some_and(|g| g.cached) => "缓存",
        ModelCatalogSource::Discovered if info.is_some() => "远端",
        ModelCatalogSource::Discovered => "导入",
    }
}

fn origin(source: FieldSource) -> &'static str {
    match source {
        FieldSource::Configured => "手动",
        FieldSource::Gateway => "远端声明",
        FieldSource::Cloud => "云端目录",
        FieldSource::Local => "本地参考",
        FieldSource::Unknown => "未知",
    }
}

fn number(value: Option<u64>) -> String {
    value.map_or_else(|| "未知".into(), |n| n.to_string())
}

fn support(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "支持",
        Some(false) => "不支持",
        None => "未知",
    }
}

fn capability(value: Option<bool>, source: FieldSource) -> String {
    if value.is_none() || source == FieldSource::Unknown {
        return "未知".to_owned();
    }
    let label = match (source, value) {
        (FieldSource::Configured, Some(false)) => "关闭",
        _ => support(value),
    };
    format!("{label}  ·  {}", origin(source))
}

/// Keep protocol IDs stable and translate only the visible name. The
/// compatibility spelling in Fleet has the same single-request meaning.
pub(crate) fn effort_label(id: &str) -> &str {
    match id {
        "ultra" | "max" => "最高",
        _ => id,
    }
}

/// 模型不能关闭思考（`off: None`）时，最低支持档显示成「最少思考」。
pub(crate) fn is_minimum_thinking_level(model: &Model, level: ModelThinkingLevel) -> bool {
    if model.reasoning != Some(true) || level == ModelThinkingLevel::Off {
        return false;
    }
    let levels = kiana_ai::models::get_supported_thinking_levels(model);
    !levels.contains(&ModelThinkingLevel::Off)
        && levels
            .into_iter()
            .find(|candidate| *candidate != ModelThinkingLevel::Off)
            == Some(level)
}

pub(crate) fn effort_display_label(model: Option<&Model>, level: ModelThinkingLevel) -> String {
    if model.is_some_and(|model| is_minimum_thinking_level(model, level)) {
        "最少思考".to_owned()
    } else {
        effort_label(&format!("{level:?}").to_lowercase()).to_owned()
    }
}

pub(crate) fn effort_options(session: &AgentSession) -> Vec<(String, String, bool)> {
    let current = session.thinking_level();
    let model = session.model();
    session
        .get_available_thinking_levels()
        .into_iter()
        .map(|level| {
            (
                format!("{level:?}").to_lowercase(),
                effort_display_label(model.as_ref(), level),
                level == current,
            )
        })
        .collect()
}

pub(crate) fn set_effort(session: &AgentSession, key: &str) -> Result<String, String> {
    let level = session
        .get_available_thinking_levels()
        .into_iter()
        .find(|v| format!("{v:?}").eq_ignore_ascii_case(key))
        .ok_or("当前模型不支持该强度。")?;
    session.set_thinking_level(level, Default::default());
    if session.thinking_level() != level {
        return Err("推理强度未生效，请重新选择模型后再试。".into());
    }
    let label = effort_display_label(session.model().as_ref(), level);
    Ok(format!("推理强度已调整为 {label}"))
}

fn levels<'a>(values: impl IntoIterator<Item = &'a ModelThinkingLevel>) -> String {
    values
        .into_iter()
        .map(|v| format!("{v:?}").to_lowercase())
        .collect::<Vec<_>>()
        .join(" / ")
}

fn declaration_differences(
    model: &Model,
    profile: &ModelProfile,
    remote: &CatalogMetadata,
) -> String {
    let mut differences = Vec::new();
    if let Some(api) = &remote.api
        && api != &model.api
    {
        differences.push(format!("接口 {}", clean(api)));
    }
    for (label, declared, effective) in [
        ("上下文", remote.context_window, model.context_window),
        ("最大输出", remote.max_tokens, model.max_tokens),
    ] {
        if let Some(value) = declared
            && Some(value) != effective
        {
            differences.push(format!("{label} {value}"));
        }
    }
    if let Some(values) = &remote.thinking_levels
        && *values != profile.thinking_levels
    {
        differences.push(format!("档位 {}", levels(values)));
    }
    for (label, declared, effective) in [
        ("图片输入", remote.image_input, Some(profile.image_input)),
        ("工具调用", remote.tools, profile.tools),
        ("推理", remote.reasoning, model.reasoning),
    ] {
        if declared.is_some() && declared != effective {
            differences.push(format!("{label} {}", support(declared)));
        }
    }
    differences.join("  ·  ")
}

pub(crate) fn details(session: &AgentSession, id: &str) -> Result<String, String> {
    let model = lookup(session, id)?;
    let runtime = session.model_runtime();
    let profile = runtime.model_profile(&model);
    let fields = &profile.origins;
    let mut text = format!(
        "{}/{}  ·  {}\n接口   {}  ·  {}\n上下文   {}  ·  {}\n最大输出   {}  ·  {}\n图片输入   {}\n工具调用   {}\n推理   {}",
        clean(&model.provider),
        clean(&model.id),
        label(runtime, &model),
        clean(&model.api),
        origin(fields.api),
        number(
            model
                .context_window
                .filter(|_| fields.context_window != FieldSource::Unknown)
        ),
        if fields.context_window == FieldSource::Unknown {
            "在 models.json 为模型填写 contextWindow"
        } else {
            origin(fields.context_window)
        },
        number(model.max_tokens),
        origin(fields.max_tokens),
        capability(Some(profile.image_input), fields.image_input),
        capability(profile.tools, fields.tools),
        capability(model.reasoning, fields.reasoning)
    );
    if fields.context_window == FieldSource::Unknown
        && let Some(estimate) = profile
            .gateway
            .as_ref()
            .and_then(|g| g.declared.as_ref())
            .and_then(|d| d.estimated_context_window)
    {
        write!(text, "\n上下文参考   {estimate} · 估算，未确认，不用于预算")
            .expect("writing to a String cannot fail");
    }
    if kiana_config::cloud::is_hosted_model(&model) || fields.cost != FieldSource::Unknown {
        let cost = &model.cost;
        let _ = write!(
            text,
            "\n参考价格   输入 ${}   输出 ${}  ·  每百万 token",
            cost.input, cost.output
        );
    }
    if model.reasoning == Some(true) {
        let levels = levels(&profile.thinking_levels);
        let _ = write!(
            text,
            "\n可选档位   {levels}  ·  {}",
            origin(fields.thinking_levels)
        );
        if session
            .model()
            .is_some_and(|m| m.provider == model.provider && m.id == model.id)
        {
            let level = format!("{:?}", session.thinking_level()).to_lowercase();
            let _ = write!(text, "\n当前档位   {level}  ·  /effort 调整");
        }
    }
    if id.is_empty() {
        match runtime.get_model(&model.provider, &model.id) {
            None if runtime.has_account_catalog(&model.provider) => {
                text.push_str("\n当前账号目录已无此型号，请用 /model 重新选择。");
            }
            Some(latest) if latest != model => {
                text.push_str("\n目录参数已有更新。在 /model 重新选择该型号即可应用。");
            }
            _ => {}
        }
    }
    if let Some(info) = &profile.gateway {
        if let Some(remote) = &info.declared {
            let differences = declaration_differences(&model, &profile, remote);
            if !differences.is_empty() {
                let _ = write!(text, "\n远端声明   {differences}");
            }
        }
        if info.cached {
            text.push_str("\n当前使用该账号的缓存目录。");
        }
        if fields.context_window == FieldSource::Local || fields.max_tokens == FieldSource::Local {
            text.push_str("\n本地参考值来自内置资料或保守预算，服务端未声明该上限。");
        }
    }
    provenance::append(&mut text, &profile);
    if let Some(data) = profile.observed {
        let _ = write!(
            text,
            "\n\n本次运行   成功 {} 次\n观测峰值   输入 {}   输出 {}  ·  并非模型上限",
            data.successes,
            number(data.max_observed_input),
            number(data.max_observed_output)
        );
        if data.reasoning_seen {
            text.push_str("\n已观测到推理输出");
        }
        if data.tool_calls_seen {
            text.push_str("\n已观测到工具调用");
        }
        if !data.requested_levels.is_empty() {
            let requested = levels(&data.requested_levels);
            let _ = write!(text, "\n请求过的档位   {requested}  ·  执行强度未验证");
        }
    } else {
        text.push_str("\n\n暂无成功请求记录。");
    }
    Ok(text)
}
