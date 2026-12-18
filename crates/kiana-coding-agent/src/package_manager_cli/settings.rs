//! 按命令类型和设置策略加载包管理所需配置，保留初始化诊断供调用方显示。

use std::sync::{Arc, Mutex};

use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};
use kiana_config::trust::manager::{ProjectTrustStore, has_trust_requiring_project_resources};
use kiana_config::trust::project_trust::{
    AppMode, ProjectTrustEmitter, ResolveProjectTrustedOptions, resolve_project_trusted,
};
use kiana_ext_api::types::InlineExtension;

use crate::cli::project_trust::{
    ProjectTrustEmitterAdapter, ProjectTrustOptions, create_project_trust_context_views,
};
use crate::cli::setup::Output;

/// `getCommandAppMode()`：stdin 与 stdout 都是 TTY 才算交互。
///
/// 只有交互模式才允许在项目信任解析中弹出选择 UI（`has_ui`）；fd 被重定向时按 print
/// 模式处理，`resolve_project_trusted` 不会阻塞等待输入。
fn get_command_app_mode() -> AppMode {
    use std::io::IsTerminal;
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        AppMode::Interactive
    } else {
        AppMode::Print
    }
}

/// `createCommandSettingsManager` 的结果：已完成项目信任决策的设置管理器，以及在信任
/// 解析期间收集、需要由调用方打印的警告（单个扩展加载失败、扩展报告的错误等）。
pub(crate) struct CommandSettingsResult {
    pub(crate) settings_manager: SettingsManager,
    pub(super) project_trust_warnings: Vec<String>,
}

/// `createCommandSettingsManager` 的输入。
///
/// `use_saved_project_trust_only` 为 true 时只读信任存储，不加载扩展、
/// 不弹提示；否则走完整的 `resolve_project_trusted` 流程。`project_trust_override`
/// 来自 `--approve/--no-approve`：`Some` 时直接作为结果，且不写入信任存储。
pub(crate) struct CommandSettingsOptions {
    pub(crate) cwd: String,
    pub(crate) agent_dir: String,
    pub(crate) project_trust_override: Option<bool>,
    pub(crate) use_saved_project_trust_only: bool,
    pub(crate) extension_factories: Vec<InlineExtension>,
}

/// `createCommandSettingsManager(options)`：创建设置管理器并解析项目信任。
///
/// 关键点：构造时显式 `project_trusted: Some(false)`，项目设置先按“未受信”处理（不解析、
/// 不产生解析错误）；信任决策完成后 `set_project_trusted` 才会在受信时重新加载项目设置。
/// 这样 `report_settings_errors` 不会报告一份最终没有被采纳的项目设置。
///
/// 信任来源（由 `resolve_project_trusted` 决定）：显式覆盖 `--approve/--no-approve` >
/// 扩展的 `project_trust` 事件 > 保存的信任记录 > 设置里的 `defaultProjectTrust` >
/// 交互提示（仅 TTY）。扩展只会在工作目录包含需要信任的资源时加载；
/// `load_project_trust_extensions` 整体失败是致命的（`Err` 上抛），单个扩展返回的错误
/// 则转成警告交给调用方打印。
///
/// 错误：信任存储读取失败、扩展加载失败或 `resolve_project_trusted` 失败都返回
/// `Err(message)`，调用方打印 `Error:` 并返回 1。
pub(crate) async fn create_command_settings_manager(
    options: CommandSettingsOptions,
    output: &Output,
    policy: SettingsLoadPolicy,
) -> Result<CommandSettingsResult, String> {
    // 先以“未受信”构造：项目 settings.json 在这一步不会被解析（见 kiana-config 的
    // SettingsManager::from_storage_with_paths），避免在信任决定前采纳项目配置。
    let settings_manager = SettingsManager::create_with_policy_and_options(
        &options.cwd,
        &options.agent_dir,
        policy,
        SettingsManagerCreateOptions {
            project_trusted: Some(false),
        },
    );
    let mut project_trust_warnings: Vec<String> = Vec::new();
    if policy.skip_user_project_local {
        return Ok(CommandSettingsResult {
            settings_manager,
            project_trust_warnings,
        });
    }
    let trust_store = ProjectTrustStore::new(&options.agent_dir);
    if options.use_saved_project_trust_only {
        // update 只认已保存的信任记录：不加载项目扩展、不向用户提问（测试
        // does_not_prompt_or_ask_extensions_for_project_trust_during_update 锁定）。
        // 没有信任文件时跳过加锁读取，避免在只读命令中创建 agent 目录。
        let saved_project_trusted = match std::fs::symlink_metadata(trust_store.trust_path()) {
            Ok(_) => {
                trust_store
                    .get(&options.cwd)
                    .map_err(|error| error.message)?
                    == Some(true)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(format!("{}: {error}", trust_store.trust_path())),
        };
        settings_manager.set_project_trusted(
            options
                .project_trust_override
                .unwrap_or(saved_project_trusted),
        );
        return Ok(CommandSettingsResult {
            settings_manager,
            project_trust_warnings,
        });
    }

    let app_mode = get_command_app_mode();
    // 没有显式覆盖且 cwd 有需要信任的资源时，才加载项目扩展参与 project_trust 派发。
    // 扩展整体加载失败是致命的（`?` 直接上抛）；单个扩展返回的错误则降级为警告。
    let extension_host = crate::app::extension_host::host_handle();
    let extensions_result = if options.project_trust_override.is_none()
        && has_trust_requiring_project_resources(&options.cwd)
    {
        Some(
            crate::app::extension_host::load_trust_extensions(
                &options.cwd,
                &options.agent_dir,
                &settings_manager,
                options.extension_factories,
                &extension_host,
            )
            .await?,
        )
    } else {
        None
    };
    if let Some(result) = &extensions_result {
        for error in &result.errors {
            project_trust_warnings.push(format!(
                "Failed to load extension \"{}\": {}",
                error.path, error.error
            ));
        }
    }

    let views = create_project_trust_context_views(ProjectTrustOptions {
        cwd: options.cwd.clone(),
        mode: app_mode,
        settings_manager: settings_manager.clone(),
        has_ui: app_mode == AppMode::Interactive,
        output: output.clone(),
    });
    #[allow(clippy::arc_with_non_send_sync, reason = "thread-local Arc API")]
    let emitter = extensions_result.map(|result| {
        let adapter = ProjectTrustEmitterAdapter::new(result, views.extension.clone());
        Arc::new(adapter) as Arc<dyn ProjectTrustEmitter>
    });
    let extension_warnings = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&extension_warnings);
    // 最终信任值；扩展通过 on_extension_error 报告的错误与加载错误一起转成警告。
    let project_trusted = resolve_project_trusted(ResolveProjectTrustedOptions {
        cwd: options.cwd.clone(),
        trust_store,
        trust_override: options.project_trust_override,
        default_project_trust: Some(settings_manager.get_default_project_trust()),
        project_trust_context: views.config,
        emit_project_trust: emitter,
        on_extension_error: Some(Arc::new(move |message: &str| {
            sink.lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(message.to_string());
        })),
    })
    .await
    .map_err(|error| error.message)?;
    project_trust_warnings.extend(
        extension_warnings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .drain(..),
    );
    // 受信时这里才会真正加载项目设置；未受信则项目设置保持空。
    settings_manager.set_project_trusted(project_trusted);
    Ok(CommandSettingsResult {
        settings_manager,
        project_trust_warnings,
    })
}
