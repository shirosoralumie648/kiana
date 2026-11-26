//! 组装会话配置层、执行策略、沙箱与钩子。
//! Core 在构建及更新会话时使用这些函数，并通过流包装器执行请求策略。

use super::*;
use kiana_ai::auth::context::default_provider_auth_context;
use kiana_ai::auth::resolve::overlay_env_auth_context;
use kiana_ai::auth::types::AuthContext;
use kiana_config::settings::SettingsScope;

// ============================================================================
// 配置层与执行策略接线
// ============================================================================

/// 把一层配置里的 `permissions` 规范成“`null` = 没有值”。
///
/// 旧会话装配用它保留低层的权限值。WP01-S3 起由 `ConfigLayers::resolve` 处理。
#[allow(dead_code, reason = "removed with load_session_config_layers in WP01-S4")]
pub(super) fn sanitize_config_layer_value(mut value: JsonValue) -> JsonValue {
    let JsonValue::Object(object) = &mut value else {
        return value;
    };
    match object.get_mut("permissions") {
        Some(JsonValue::Null) => {
            object.remove("permissions");
        }
        Some(JsonValue::Object(permissions)) => {
            permissions.retain(|_, value| !value.is_null());
        }
        _ => {}
    }
    value
}

/// 组装本会话的配置层。
///
/// - EnvDefault 使用调用方提供的进程环境快照。
/// - System / Managed / Enterprise 从标准位置读文件（`/etc/kiana/...`）。
/// - User / Project 使用 `SettingsManager` 已加载的值：文件后端与内存后端（测试、SDK）
///   因此走同一条路径；重复读盘会让内存 manager 的设置丢失，也会让测试依赖宿主
///   `~/.kiana/settings.json`。
/// - Local 从 `<cwd>/.kiana/settings.local.json` 读取。项目未受信时跳过 Project / Local。
/// - 加载策略可以跳过 User / Project / Local。
/// - Profile 使用 `SettingsManager` 已解析的层，之后叠加原始 CliFlag / Session 覆盖。
pub(super) fn load_session_config_layers(
    settings_manager: &SettingsManager,
    cwd: &str,
    snapshot: &EnvSnapshot,
) -> (
    ConfigLayers,
    Vec<LayerLoadError>,
    Option<(String, ConfigLayerSource)>,
) {
    let mut layers = ConfigLayers::new().with_env_defaults(snapshot);
    let mut errors = Vec::new();
    // managed policy 只认管理员层。
    for source in ConfigLayerSource::ALL {
        if !source.is_policy_source() {
            continue;
        }
        let Some(path) = source.standard_path(Path::new(cwd)) else {
            continue;
        };
        match ConfigLayer::load_file(source, &path, LayerLoadMode::default_for(source)) {
            Ok(Some(layer)) => {
                layers.push(layer);
            }
            Ok(None) => {}
            Err(error) => errors.push(error),
        }
    }
    if !settings_manager.load_policy().skip_user_project_local {
        layers.push(ConfigLayer::new(
            ConfigLayerSource::User,
            settings_manager.scoped_config_layer_value(SettingsScope::Global),
        ));
        if settings_manager.is_project_trusted() {
            layers.push(ConfigLayer::new(
                ConfigLayerSource::Project,
                settings_manager.scoped_config_layer_value(SettingsScope::Project),
            ));
            let local_path =
                kiana_config::settings::permissions::local_settings_path(Path::new(cwd));
            match ConfigLayer::load_file(
                ConfigLayerSource::Local,
                &local_path,
                LayerLoadMode::Lenient,
            ) {
                Ok(Some(layer)) => {
                    layers.push(layer);
                }
                Ok(None) => {}
                Err(error) => errors.push(error),
            }
        }
    }
    let (overrides, profile) = settings_manager.session_overrides_with_profile();
    for layer in overrides {
        layers.push(layer);
    }
    (layers, errors, profile)
}

pub(crate) const PREBUILT_RUNTIME_ENV_WARNING: &str =
    "prebuilt model runtime: settings env not applied to auth";

pub(crate) fn load_session_effective_env(
    settings_manager: &SettingsManager,
    cwd: &str,
) -> Arc<EffectiveEnv> {
    let snapshot = EnvSnapshot::from_process();
    let (layers, _, profile) = load_session_config_layers(settings_manager, cwd, &snapshot);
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

pub(super) fn workspace_paths(cwd: &Path, permissions: &JsonValue) -> impl Iterator<Item = PathBuf> {
    WORKSPACE_DIRECTORY_KEYS
        .iter()
        .filter_map(|key| permissions.get(key).and_then(JsonValue::as_array))
        .flatten()
        .filter_map(JsonValue::as_str)
        .filter(|path| !path.is_empty())
        .map(|path| kiana_permissions::resolve_permission_path(cwd, path))
}

/// 去掉 `permissions` 顶层的 `null`。
///
/// 分层合并时，`null` 表示该层不提供此键。例如，`{"mode": null}` 会保留低层的
/// `read-only`。规则条目里的 `null` 仍由权限层自行判断。
pub(super) fn strip_null_permission_fields(value: JsonValue) -> JsonValue {
    match value {
        JsonValue::Object(mut object) => {
            object.retain(|_, value| !value.is_null());
            JsonValue::Object(object)
        }
        other => other,
    }
}

/// 配置层加载/严格诊断（启动诊断用）。
///
/// 与 [`Core::new`] 使用同一套层组装逻辑；供 `kiana-coding-agent` 在会话创建前把
/// managed 文件错误、未知字段等信息并入启动诊断。
pub fn session_config_diagnostics(settings_manager: &SettingsManager, cwd: &str) -> Vec<String> {
    let (layers, errors, _) =
        load_session_config_layers(settings_manager, cwd, &EnvSnapshot::from_process());
    let mut diagnostics: Vec<_> = errors.iter().map(ToString::to_string).collect();
    match layers.resolve() {
        Ok(effective) => {
            diagnostics.extend(effective.diagnostics().iter().map(ToString::to_string))
        }
        Err(error) => diagnostics.push(error.to_string()),
    }
    diagnostics
}

/// 权限模式 → 执行策略 + 沙箱 manager。
///
/// - `read-only`：显式 `SandboxPolicy::read_only()`，不依赖 `KIANA_SANDBOX_POLICY`；
/// - `bypass`：显式 `danger_full_access`（权限层已放行，沙箱不再额外限制）；
/// - 其它：从环境变量构造，并追加权限层的 `addDirs` / `workspaceRoots`（只在
///   `workspace-write` 下生效，`danger-full-access` 忽略）。
///
/// 环境变量非法时 `ExecutionPolicy::from_env` 会拒绝所有执行；对应的 manager 必须
/// 保持 fail-closed，不能因为 `requires_sandbox() == false` 就退回无沙箱路径。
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
        Some(PermissionMode::Workspace) => {
            // 默认安全基线：bash/powershell 在 workspace-write 沙箱里执行，
            // 可写根来自权限策略（cwd + addDirs）；后端不可用时由
            // SandboxManager 以 BackendUnavailable fail-closed。
            let engine = permissions.expect("workspace mode is produced by an engine");
            let mut roots = engine.policy().workspace_roots.clone();
            roots.extend(additional_writable_roots.iter().cloned());
            roots.sort();
            roots.dedup();
            if roots.is_empty() {
                roots.push(PathBuf::from(cwd));
            }
            let policy =
                ExecutionPolicy::new(SandboxPolicy::workspace_write_with_roots(roots), cwd);
            let sandbox = sandbox_manager_for(&policy, cwd);
            (Arc::new(policy), sandbox)
        }
        _ => {
            let mut policy = ExecutionPolicy::from_env(cwd);
            let invalid_env = matches!(
                policy.resolve("bash", &ToolInput::Shell { command: "" }),
                SandboxDecision::Deny(_)
            );
            if let Some(engine) = permissions {
                policy = policy.with_additional_writable_roots(engine.policy().workspace_roots);
            }
            // 权限层关闭（None）时引擎没有 roots；`--add-dir` 仍必须进入沙箱策略。
            policy = policy.with_additional_writable_roots(additional_writable_roots.to_vec());
            let policy = Arc::new(policy);
            let sandbox = if invalid_env {
                // `SandboxManager::from_env` 对非法/非 UTF-8 的策略值返回 fail-closed
                // manager；保留它，让第一条命令以 BackendUnavailable 失败。
                SandboxManager::from_env(cwd).map(Arc::new)
            } else {
                sandbox_manager_for(&policy, cwd)
            };
            (policy, sandbox)
        }
    }
}

/// 策略需要隔离时构造会话级 `SandboxManager`；`DangerFullAccess` 返回 `None`。
///
/// `None` 让 bash / `execute_bash` 保持原有的直接 spawn 路径（没有 relay 开销），同时
/// 文件工具拿到的是同一份 `DangerFullAccess` 策略，两边结论一致。
fn sandbox_manager_for(policy: &ExecutionPolicy, cwd: &str) -> Option<Arc<SandboxManager>> {
    policy
        .policy()
        .requires_sandbox()
        .then(|| Arc::new(SandboxManager::new(policy.policy().clone(), cwd)))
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
/// 逐层 `add_source` 保留 `local > project > user` 的来源优先级；不能从合并后的
/// 有效配置读 `hooks`，因为第 3 周的数组 concat 会丢失每条 hook 的来源。
///
/// `allowManagedHooksOnly` 为真时，`kiana-hooks` 目前没有 `Managed` 来源，无法表达
/// “只允许管理员 hook”；按 handoff §11 的最安全做法整体停用，并把原因写入诊断。
/// 项目未受信时 `load_session_config_layers` 已经跳过 Project/Local，这里仍把真实的
/// trust 结论传给 `add_source`，防止未来调用路径变化时静默加载。
pub(super) fn build_hook_runner(
    layers: &ConfigLayers,
    effective: &MergedConfig,
    settings_manager: &SettingsManager,
    cwd: &str,
    audit: Arc<SessionHookAudit>,
) -> (Option<Arc<HookRunner>>, Vec<String>) {
    let mut diagnostics = Vec::new();
    if effective.policy().allow_managed_hooks_only {
        diagnostics.push(
            "allowManagedHooksOnly is enabled; user/project/local hooks were not loaded because kiana-hooks has no managed hook source yet"
                .to_string(),
        );
        return (None, diagnostics);
    }

    let trusted = settings_manager.is_project_trusted();
    let mut registry = HookRegistry::new();
    for layer in layers.layers() {
        let source = match layer.source {
            ConfigLayerSource::User => HookSource::User,
            ConfigLayerSource::Project => HookSource::Project,
            ConfigLayerSource::Local => HookSource::Local,
            // System/Managed/Enterprise 没有对应的 HookSource；见函数文档。
            _ => continue,
        };
        let hooks = layer.value.get("hooks").cloned().unwrap_or(JsonValue::Null);
        let load = HooksConfig::from_value(&hooks);
        diagnostics.extend(
            registry
                .add_source(source, load, trusted)
                .into_iter()
                .map(|diagnostic| diagnostic.message),
        );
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
///
/// 主请求、子代理与内部摘要共用这一实现：digest 覆盖 LLM 消息与回放出的工具名，
/// 匹配即消费；缺失或漂移都写回 typed error，调用方零请求。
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

        let snapshot = EnvSnapshot::default();
        let (layers, _, _) = load_session_config_layers(&manager, cwd, &snapshot);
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

        let resolved = layers.resolve().unwrap();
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
        let (layers, _, _) = load_session_config_layers(&manager, cwd, &snapshot);
        assert!(
            !layers
                .layers()
                .iter()
                .any(|layer| layer.source == ConfigLayerSource::CliFlag)
        );
    }
}
