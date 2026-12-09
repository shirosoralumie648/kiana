//! 将已解析的会话配置接入执行策略、沙箱与钩子。
//! Core 在构建及更新会话时使用这些函数，并通过流包装器执行请求策略。

use super::*;
use kiana_ai::auth::context::default_provider_auth_context;
use kiana_ai::auth::resolve::overlay_env_auth_context;
use kiana_ai::auth::types::AuthContext;
use kiana_config::settings::strict::{StrictDiagnostic, StrictDiagnosticKind};
use kiana_policy::hooks::HookTrust;
#[cfg(test)]
use kiana_sandbox::{SandboxDecision, SandboxPolicy, ToolInput};

// ============================================================================
// 配置层与执行策略接线
// ============================================================================

pub(crate) const PREBUILT_RUNTIME_ENV_WARNING: &str =
    "prebuilt model runtime: settings env not applied to auth";

pub(crate) fn load_session_effective_env(
    settings_manager: &SettingsManager,
    _cwd: &str,
) -> Arc<EffectiveEnv> {
    let snapshot = EnvSnapshot::from_process();
    let (layers, _, profile) = settings_manager.resolved_with_layers();
    Arc::new(EffectiveEnv::from_layers(
        &layers,
        profile.map(|(_, source)| source),
        &snapshot,
    ))
}

pub(crate) fn session_auth_context(env: &EffectiveEnv) -> Arc<dyn AuthContext> {
    overlay_env_auth_context(default_provider_auth_context(), env.auth_overlay())
}

const WORKSPACE_DIRECTORY_KEYS: [&str; 3] = ["addDirs", "workspaceRoots", "additionalDirectories"];

impl AgentSession {
    /// Broadcast the current degradation after a listener is installed or the policy is refreshed.
    pub fn emit_sandbox_degradation(&self) {
        self.core.emit_sandbox_degradation();
    }
}

impl Core {
    pub(super) fn emit_sandbox_degradation(&self) {
        if lock(&self.event_listeners).is_empty() {
            return;
        }
        let event = {
            let resolution = lock(&self.sandbox_resolution);
            lock(&resolution.degradation_events).next_event(&resolution)
        };
        if let Some(event) = event {
            self.emit(event);
        }
    }
}

pub(super) fn workspace_paths(
    cwd: &Path,
    permissions: &JsonValue,
) -> impl Iterator<Item = PathBuf> {
    WORKSPACE_DIRECTORY_KEYS
        .iter()
        .filter_map(|key| permissions.get(key).and_then(JsonValue::as_array))
        .flatten()
        .filter_map(JsonValue::as_str)
        .filter(|path| !path.is_empty())
        .map(|path| kiana_policy::resolve_permission_path(cwd, path))
}

/// 从设置管理器读取文件加载、合并和权限规则诊断，供 CLI 在构建会话前展示。
pub fn session_config_diagnostics(settings_manager: &SettingsManager, cwd: &str) -> Vec<String> {
    let (_, resolved, _) = settings_manager.resolved_with_layers();
    let strict = resolved.diagnostics();
    let mut diagnostics: Vec<String> = settings_manager
        .layer_load_diagnostics()
        .into_iter()
        .chain(
            strict
                .iter()
                // CLI 已通过 `profile_warning` 单独显示未知环境 profile 的警告。
                .filter(|diagnostic| diagnostic.kind != StrictDiagnosticKind::UnknownProfile)
                .map(ToString::to_string),
        )
        .collect();
    if let Some(engine) = PermissionEngine::from_settings_and_flags(
        cwd,
        resolved.value().get("permissions"),
        &PermissionFlags::default(),
    ) {
        append_permission_rule_diagnostics(&mut diagnostics, &engine, strict);
    }
    diagnostics
}

pub(super) fn append_permission_rule_diagnostics(
    diagnostics: &mut Vec<String>,
    engine: &PermissionEngine,
    strict: &[StrictDiagnostic],
) {
    let strict_keys: HashSet<&str> = strict
        .iter()
        .map(|diagnostic| diagnostic.key_path.as_str())
        .filter(|key| !key.is_empty())
        .collect();
    diagnostics.extend(
        engine
            .rule_diagnostics()
            .into_iter()
            .filter(|diagnostic| !strict_keys.contains(diagnostic.key_path.as_str()))
            .map(|diagnostic| diagnostic.summary()),
    );
}

/// 权限模式 → 执行策略 + 沙箱 manager。
///
/// - `read-only`：显式 `SandboxPolicy::read_only()`，不依赖 `KIANA_SANDBOX_POLICY`；
/// - `bypass`：显式 `danger_full_access`（权限层已放行，沙箱不再额外限制）；
/// - 其它：默认用 `workspace-write`，并合并配置与会话的可写根。显式环境策略覆盖默认值。
///
/// 环境变量非法时 `ExecutionPolicy::from_env` 会拒绝所有执行；对应的 manager 必须
/// 保持 fail-closed，不能因为 `requires_sandbox() == false` 就退回无沙箱路径。
#[cfg(test)]
pub(super) fn execution_context_for(
    permissions: Option<&PermissionEngine>,
    cwd: &str,
    additional_writable_roots: &[PathBuf],
) -> (Arc<ExecutionPolicy>, Option<Arc<SandboxManager>>) {
    match permissions.map(PermissionEngine::mode) {
        Some(PermissionMode::ReadOnly) => {
            let policy = ExecutionPolicy::new(SandboxPolicy::read_only(), cwd);
            let sandbox = sandbox_manager_for(&policy, cwd);
            (Arc::new(policy), sandbox)
        }
        Some(PermissionMode::BypassPermissions) => (
            Arc::new(ExecutionPolicy::new(
                SandboxPolicy::danger_full_access(),
                cwd,
            )),
            None,
        ),
        _ => {
            let mut roots = permissions
                .map(|engine| engine.policy().workspace_roots)
                .unwrap_or_default();
            if roots.is_empty() {
                roots.push(PathBuf::from(cwd));
            }
            roots.extend(additional_writable_roots.iter().cloned());
            roots.sort();
            roots.dedup();
            let env = std::env::var("KIANA_SANDBOX_POLICY")
                .map(|value| value.trim().to_ascii_lowercase());
            let policy = match env.as_deref() {
                Err(std::env::VarError::NotPresent) | Ok("" | "workspace-write" | "workspace") => {
                    SandboxPolicy::workspace_write_with_roots(roots)
                }
                Ok("read-only" | "readonly") => SandboxPolicy::read_only(),
                Ok("danger-full-access" | "danger" | "none" | "off" | "disabled") => {
                    SandboxPolicy::danger_full_access()
                }
                _ => {
                    // 沿用沙箱对非法值的拒绝。旧后端关闭开关会屏蔽该解析，此时也必须拒绝写入和执行。
                    let policy = ExecutionPolicy::from_env(cwd);
                    if matches!(
                        policy.resolve("bash", &ToolInput::Shell { command: "" }),
                        SandboxDecision::Deny(_)
                    ) && let Some(sandbox) = SandboxManager::from_env(cwd)
                    {
                        return (Arc::new(policy), Some(Arc::new(sandbox)));
                    }
                    SandboxPolicy::read_only()
                }
            };
            let policy = ExecutionPolicy::new(policy, cwd);
            let sandbox = sandbox_manager_for(&policy, cwd);
            (Arc::new(policy), sandbox)
        }
    }
}

/// 会话策略要求隔离时，旧后端关闭开关只能导致拒绝执行。
pub(super) fn shell_sandbox_is_disabled(sandbox: &SandboxManager) -> bool {
    sandbox.policy().requires_sandbox()
        && !sandbox.sandbox_type().is_sandboxed()
        && sandbox.is_available()
}

pub(super) const SHELL_SANDBOX_DISABLED: &str = "Sandbox backend is disabled while the session policy requires isolation. Select a sandbox backend or set KIANA_SANDBOX_POLICY=danger-full-access explicitly.";

/// 策略需要隔离时构造会话级 `SandboxManager`；`DangerFullAccess` 返回 `None`。
///
/// `None` 让 bash / `execute_bash` 保持原有的直接 spawn 路径（没有 relay 开销），同时
/// 文件工具拿到的是同一份 `DangerFullAccess` 策略，两边结论一致。
#[cfg(test)]
fn sandbox_manager_for(policy: &ExecutionPolicy, cwd: &str) -> Option<Arc<SandboxManager>> {
    policy
        .policy()
        .requires_sandbox()
        .then(|| Arc::new(SandboxManager::new(policy.policy().clone(), cwd)))
}

#[cfg(test)]
mod permission_tests {
    use super::*;

    #[test]
    fn permission_execution_context_uses_the_workspace_sandbox_baseline() {
        let executable = std::env::current_exe().expect("current test executable");
        for (override_value, backend) in [
            (None, None),
            (Some(" "), None),
            (Some("workspace-write"), None),
            (Some("read-only"), None),
            (Some("danger-full-access"), None),
            (Some("invalid"), None),
            (None, Some("none")),
            (Some("danger-full-access"), Some("none")),
            (Some("invalid"), Some("none")),
        ] {
            let mut worker = std::process::Command::new(&executable);
            worker
                .args([
                    "--exact",
                    "agent_session::setup::permission_tests::permission_execution_context_worker",
                ])
                .env("KIANA_TEST_PERMISSION_EXECUTION_CONTEXT", "1")
                .env_remove("KIANA_PERMISSIONS")
                .env_remove("KIANA_PERMISSION_MODE")
                .env_remove("KIANA_SANDBOX")
                .env_remove("KIANA_SANDBOX_POLICY");
            if let Some(value) = override_value {
                worker.env("KIANA_SANDBOX_POLICY", value);
            }
            if let Some(value) = backend {
                worker.env("KIANA_SANDBOX", value);
            }
            let output = worker.output().expect("spawn permission context worker");
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "sandbox override {override_value:?}, backend {backend:?}: {stdout}\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[test]
    fn permission_execution_context_worker() {
        if std::env::var_os("KIANA_TEST_PERMISSION_EXECUTION_CONTEXT").is_none() {
            return;
        }
        let workspace = tempfile::tempdir().expect("workspace");
        let cwd = workspace
            .path()
            .canonicalize()
            .expect("canonical workspace");
        let cwd_text = cwd.to_str().expect("workspace path");
        let extra = cwd.join("extra");
        let source = serde_json::json!({"permissions": {"deny": ["Bash(rm:*)"]}});
        let config_engine = PermissionEngine::from_settings_and_flags(
            cwd_text,
            source.get("permissions"),
            &PermissionFlags::default(),
        )
        .expect("rules enable the permission engine");
        assert_eq!(config_engine.mode(), PermissionMode::Workspace);
        let backend_disabled = std::env::var("KIANA_SANDBOX").as_deref() == Ok("none");
        for engine in [
            config_engine,
            PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, &cwd)),
            PermissionEngine::new(PermissionPolicy::new(PermissionMode::AcceptEdits, &cwd)),
        ] {
            let (policy, sandbox) =
                execution_context_for(Some(&engine), cwd_text, std::slice::from_ref(&extra));
            match std::env::var("KIANA_SANDBOX_POLICY").as_deref() {
                Ok("read-only") => {
                    assert_eq!(*policy.policy(), SandboxPolicy::read_only());
                    assert!(sandbox.is_some());
                }
                Ok("danger-full-access") => {
                    assert_eq!(*policy.policy(), SandboxPolicy::danger_full_access());
                    assert!(sandbox.is_none());
                }
                Ok("invalid") if backend_disabled => {
                    assert_eq!(*policy.policy(), SandboxPolicy::read_only());
                    assert!(shell_sandbox_is_disabled(
                        &sandbox.expect("required isolation")
                    ));
                }
                Ok("invalid") => {
                    assert!(matches!(
                        policy.resolve(
                            "bash",
                            &ToolInput::Shell {
                                command: "echo test"
                            }
                        ),
                        SandboxDecision::Deny(_)
                    ));
                    assert!(!sandbox.expect("fail-closed manager").is_available());
                }
                _ => {
                    let expected =
                        SandboxPolicy::workspace_write_with_roots(vec![cwd.clone(), extra.clone()]);
                    assert_eq!(*policy.policy(), expected);
                    let sandbox = sandbox.expect("sandbox manager");
                    assert_eq!(*sandbox.policy(), expected);
                    assert_eq!(shell_sandbox_is_disabled(&sandbox), backend_disabled);
                }
            }
        }
    }
}

/// 待注入的压缩恢复附件及其 Work 归属（CTX-02）。
///
/// 附件槽是 Core 级的单槽；没有归属标签时，在 Work A 手动压缩后切到 Work B，
/// B 的下一次请求仍会注入 A 的恢复附件。写入时记录当时的焦点 Work，注入时只有
/// 归属匹配才消费。
pub(super) struct PendingRecoveryAttachment {
    pub(super) text: String,
    pub(super) work_id: Option<crate::subagent::WorkId>,
    pub(super) work_uid: Option<String>,
}

/// 会话层 hook 审计 sink。
///
/// `HookAuditSink::record` 在 hook 执行路径上同步调用，因此这里只做有界内存追加，
/// 不做磁盘 IO / 日志格式化。记录里可能包含用户配置的 command 文本或 URL，只保留
/// `HookAuditRecord` 自带的字段，不额外记录 tool input。
pub(super) struct SessionHookAudit {
    records: Mutex<VecDeque<HookAuditRecord>>,
}

/// 审计环形缓冲的容量；超出后丢弃最旧的记录。
const SESSION_HOOK_AUDIT_CAPACITY: usize = 256;

impl SessionHookAudit {
    pub(super) fn new() -> Self {
        Self {
            records: Mutex::new(VecDeque::new()),
        }
    }

    pub(super) fn records(&self) -> Vec<HookAuditRecord> {
        lock(&self.records).iter().cloned().collect()
    }
}

impl HookAuditSink for SessionHookAudit {
    fn record(&self, record: HookAuditRecord) {
        let mut records = lock(&self.records);
        if records.len() >= SESSION_HOOK_AUDIT_CAPACITY {
            records.pop_front();
        }
        records.push_back(record);
    }
}

/// 从分层配置构建 hook runner。
///
/// 逐层保留来源与执行顺序，先检查项目来源信任，再检查逐条内容审批。
pub(super) fn build_hook_runner(
    layers: &ConfigLayers,
    effective: &MergedConfig,
    settings_manager: &SettingsManager,
    cwd: &str,
    audit: Arc<SessionHookAudit>,
) -> (Option<Arc<HookRunner>>, Vec<String>) {
    let mut diagnostics = Vec::new();
    let disable_all = effective.value()["disableAllHooks"] == true;
    if disable_all
        && effective
            .origin("disableAllHooks")
            .is_some_and(ConfigLayerSource::is_policy_source)
    {
        return (None, diagnostics);
    }

    let managed_only = effective.policy().allow_managed_hooks_only || disable_all;
    let trusted = settings_manager.is_project_trusted();
    let content_trust = HookTrust::new(
        effective.value()["hooksRequireApproval"] == true,
        effective.value()["hookTrust"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(JsonValue::as_str),
    );
    let mut registry = HookRegistry::new();
    let mut ordered_layers: Vec<_> = layers.layers().iter().collect();
    ordered_layers.sort_by_key(|layer| layer.source.precedence());
    for layer in ordered_layers {
        let source = match layer.source {
            ConfigLayerSource::System
            | ConfigLayerSource::Managed
            | ConfigLayerSource::Enterprise => HookSource::Managed,
            ConfigLayerSource::User => HookSource::User,
            ConfigLayerSource::Project => HookSource::Project,
            ConfigLayerSource::Local => HookSource::Local,
            _ => continue,
        };
        if (managed_only && !source.is_managed()) || layer.is_rejected() {
            continue;
        }
        let Some(hooks) = layer.value.get("hooks") else {
            continue;
        };
        let load = if source.requires_trust() && !trusted {
            HooksConfig::from_value(hooks)
        } else {
            content_trust.load(source, hooks)
        };
        diagnostics.extend(
            registry
                .add_source(source, load, trusted)
                .into_iter()
                .map(|diagnostic| diagnostic.message),
        );
    }

    if registry.is_empty() {
        return (None, diagnostics);
    }
    let mut config = HookRunnerConfig::new(PathBuf::from(cwd));
    config.audit = audit;
    // HTTP hook 的 URL / 环境变量白名单来自合并后的有效设置。参考实现把两个键放在
    // 顶层；同时接受 `security.*` 下的同名键（部分发行版把它归到 security 命名空间）。
    config.http_policy = http_hook_policy_from_settings(effective.value());
    match HookRunner::new(registry, config) {
        Ok(runner) => (Some(Arc::new(runner)), diagnostics),
        Err(error) => {
            diagnostics.push(format!("failed to initialize hooks: {error}"));
            (None, diagnostics)
        }
    }
}

/// 从合并后的 settings JSON 读取 HTTP hook 白名单。
///
/// - `allowedHttpHookUrls`：glob 数组；缺省表示不限制，`[]` 表示全部拒绝（与
///   `allowedMcpServers` 的语义一致）。
/// - `httpHookAllowedEnvVars`：全局环境变量白名单，与每个 hook 自己的
///   `allowedEnvVars` 取交集。
///
/// 顶层键优先，其次 `security.*`。类型不符时忽略该键（settings 层的严格诊断负责
/// 报告），但 `allowedHttpHookUrls: []` 是有效的“全部拒绝”。
fn http_hook_policy_from_settings(settings: &JsonValue) -> HttpHookPolicy {
    let security = settings.get("security");
    let lookup = |name: &str| {
        settings
            .get(name)
            .or_else(|| security.and_then(|security| security.get(name)))
    };
    let string_list = |value: Option<&JsonValue>| {
        value.and_then(JsonValue::as_array).map(|items| {
            items
                .iter()
                .filter_map(JsonValue::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
    };
    let allowed_url_patterns = match string_list(lookup("allowedHttpHookUrls")) {
        // 键缺省：不限制（`HttpHookPolicy` 的既有契约：空列表 = 允许所有）。
        None => Vec::new(),
        // 显式 `[]`：拒绝所有。`HttpHookPolicy` 没有单独的“已配置”布尔，用一个不可能
        // 匹配任何 URL 的空模式表达 deny-all（参考实现同样把 `[]` 视为全部拒绝）。
        Some(patterns) if patterns.is_empty() => vec![String::new()],
        Some(patterns) => patterns,
    };
    let allowed_env_vars = string_list(lookup("httpHookAllowedEnvVars"));
    HttpHookPolicy {
        allowed_url_patterns,
        allowed_env_vars,
    }
}

/// 回答语言依次使用显式参数、settings 和环境默认值。
pub(super) fn output_language_from(
    explicit: Option<String>,
    resolved: &MergedConfig,
) -> Option<String> {
    if let Some(explicit) = explicit.filter(|value| !value.trim().is_empty()) {
        return Some(explicit);
    }

    let read = |value: Option<&JsonValue>| {
        value
            .and_then(JsonValue::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
    };
    let value = resolved.value();
    let top_level = value.get("output_language");
    [
        ("output_language", top_level),
        ("ui.outputLanguage", value.pointer("/ui/outputLanguage")),
        ("ui.output_language", value.pointer("/ui/output_language")),
    ]
    .into_iter()
    .filter(|(key, _)| resolved.origin(key) != Some(ConfigLayerSource::EnvDefault))
    .find_map(|(_, value)| read(value))
    .or_else(|| read(resolved.env_default_value("output_language")))
}

/// 校验一次即将分发的请求是否由会话编译器签发（faux 脚本化 provider 除外）。
/// 主请求、子代理与内部摘要共用这一实现：digest 覆盖 LLM 消息与回放出的工具名，
/// 匹配即消费；缺失或漂移都写回 typed error，调用方零请求。
#[allow(clippy::result_large_err)]
pub(super) fn verify_dispatch_attestation(
    model: &Model,
    context: &TranscriptContext,
    attestations: &Mutex<Vec<crate::work_context::RequestAttestation>>,
    last_scope_error: &Mutex<Option<crate::work_context::ContextScopeError>>,
) -> Result<(), kiana_ai::AiError> {
    if model.provider == kiana_ai::providers::faux::DEFAULT_PROVIDER {
        return Ok(());
    }
    let digest = crate::work_context::wire_digest(&context.as_context().messages);
    let mut slot = lock(attestations);
    match slot.iter().rposition(|item| item.digest == digest) {
        Some(index) => {
            slot.remove(index);
            Ok(())
        }
        None => {
            let error = if slot.is_empty() {
                crate::work_context::ContextScopeError::ContextAttestationMissing
            } else {
                crate::work_context::ContextScopeError::ContextAttestationMismatch {
                    expected: slot
                        .last()
                        .map(|item| item.digest.chars().take(16).collect())
                        .unwrap_or_default(),
                    actual: digest.chars().take(16).collect(),
                }
            };
            drop(slot);
            *lock(last_scope_error) = Some(error.clone());
            Err(error.to_ai_error())
        }
    }
}

/// 用会话策略包装一个原始流函数：先处理 pending 错误/作用域错误，再校验 dispatch
/// attestation，最后按 `apply_policy_in_wrapper` 应用 request policy。
///
/// 构造期包装与 P2-C 的 post-construction 重包装共用本实现，避免两套语义漂移。
pub(super) fn wrap_stream_with_session_policy(
    original_stream: StreamFn,
    apply_policy_in_wrapper: bool,
    pending_stream_error: Arc<Mutex<Option<kiana_ai::AiError>>>,
    pending_attestations: Arc<Mutex<Vec<crate::work_context::RequestAttestation>>>,
    pending_context_error: Arc<Mutex<Option<crate::work_context::ContextScopeError>>>,
    last_context_error: Arc<Mutex<Option<crate::work_context::ContextScopeError>>>,
) -> StreamFn {
    Arc::new(move |model, context, options| {
        let original = Arc::clone(&original_stream);
        let pending = lock(&pending_stream_error).take();
        let pending_scope = lock(&pending_context_error).take();
        let attestations = Arc::clone(&pending_attestations);
        let last_scope_error = Arc::clone(&last_context_error);
        Box::pin(async move {
            if let Some(error) = pending {
                return Err(error);
            }
            if let Some(error) = pending_scope {
                *lock(&last_scope_error) = Some(error.clone());
                return Err(error.to_ai_error());
            }
            verify_dispatch_attestation(&model, &context, &attestations, &last_scope_error)?;
            let mut options = options;
            if apply_policy_in_wrapper {
                let mut simple = options.take().unwrap_or_default();
                apply_session_request_policy(&model, &context, &mut simple)?;
                options = Some(simple);
            }
            original(model, context, options).await
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_config::settings::load_policy::SettingsLoadPolicy;
    use kiana_config::settings::schema::Settings;
    use serde_json::json;

    #[test]
    fn session_layers_keep_explicit_overrides_with_no_config() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap();
        let manager = SettingsManager::create_with_policy(
            cwd,
            cwd,
            SettingsLoadPolicy {
                skip_user_project_local: true,
                read_only: true,
            },
        );
        manager.set_cli_overrides(json!({
            "compaction": {"enabled": true, "reserveTokens": null},
            "profiles": {"ci": {"theme": "dark"}},
        }));
        manager.push_session_layer(json!({"compaction": {"enabled": false}}));

        let (layers, resolved, _) = manager.resolved_with_layers();
        assert!(layers.layers().iter().all(|layer| !matches!(
            layer.source,
            ConfigLayerSource::User | ConfigLayerSource::Project | ConfigLayerSource::Local
        )));
        let cli = layers
            .layers()
            .iter()
            .find(|layer| layer.source == ConfigLayerSource::CliFlag)
            .unwrap();
        assert_eq!(
            cli.value["compaction"].get("reserveTokens"),
            Some(&JsonValue::Null)
        );
        assert_eq!(cli.value["profiles"]["ci"]["theme"], "dark");

        assert_eq!(resolved.value()["compaction"]["enabled"], false);
        assert_eq!(
            resolved.origin("compaction.enabled"),
            Some(ConfigLayerSource::Session)
        );

        manager.apply_overrides(Settings {
            theme: Some("light".to_string()),
            ..Default::default()
        });
        assert_eq!(manager.get_theme().as_deref(), Some("light"));
        let (_, resolved, _) = manager.resolved_with_layers();
        assert_eq!(resolved.fingerprint(), manager.resolved().fingerprint());
        assert_eq!(resolved.origin("theme"), Some(ConfigLayerSource::CliFlag));
    }
}
