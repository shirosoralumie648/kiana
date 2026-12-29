//! 旁路提问：一个独立的 `AgentSession`，跑在内存里，不碰主会话。
//!
//! 旁路会话有自己的 `SessionManager`（`in_memory`，不落盘）、自己的事件监听、自己的
//! 工具表和审批状态。主会话的 `session_manager`、消息、事件、审批、会话文件一概不动；
//! 主会话正在跑任务时也能开、也能问。
//!
//! 构造时只用主会话已有的只读资源（cwd、`model_runtime`、`resource_loader`、
//! `scoped_models`），跳过 `sdk::create_agent_session` 的扩展/记忆/恢复/遥测接线。
//! 权限固定 `ReadOnly`，只读工具默认关；打开时只放 `read`/`grep`/`find`/`ls`。

use super::*;
use kiana_agent_core::agent::{AgentInitialState, AgentOptions};
use kiana_config::settings::schema::Settings;
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::types::LoadExtensionsResult;
use kiana_resources::loader::{
    AgentsFilesResult, PromptsResult, ResourceExtensionPaths, ResourceLoaderError,
    ResourceLoaderReloadOptions, SkillsResult, SystemPromptSource,
};
use kiana_session_core::messages::CustomRole;
use kiana_session_core::session_manager::SessionManagerError;

#[cfg(feature = "tui")]
use kiana_resources::loader::ThemesResult;

pub const SIDE_TOOLS_DENIED: &str = "Side conversations cannot use tools";
pub const SIDE_INTERACTIVE_ONLY: &str = "/side is only available in interactive mode";

/// 旁路带回结论写进主会话的 custom message 类型。
pub const SIDE_CONCLUSION_TYPE: &str = "kiana.side.conclusion";

/// 旁路打开只读工具时允许的工具名。
pub const SIDE_READONLY_TOOL_NAMES: &[&str] = &["read", "grep", "find", "ls"];

#[derive(Debug, thiserror::Error)]
pub enum SideSessionError {
    #[error("Could not create the side conversation: {0}")]
    Create(String),
    #[error("The main conversation has changed; reopen the side conversation")]
    MainSessionChanged,
    #[error("No main physical model is selected; choose a side model explicitly")]
    NoMainModel,
    #[error("The selected side model is unavailable; choose a side model again")]
    SideModelUnavailable,
    #[error("Wait for the side response before changing models")]
    SideModelBusy,
    #[error("Unknown model: {0}")]
    UnknownModel(String),
    #[error(transparent)]
    Session(#[from] SessionManagerError),
    #[error(transparent)]
    Agent(#[from] AgentSessionError),
}

/// 旧「主会话空闲切换」旁路留下的字段；新旁路不再设置它，`side_active()` 因此恒为 false。
#[allow(dead_code)]
pub(super) struct ActiveSideSession {
    pub(super) snapshot: Arc<SessionSnapshot>,
}

#[derive(Default)]
pub(super) struct SideState {
    pub(super) active: Option<ActiveSideSession>,
    choice: Option<(String, String, String)>,
}

impl Core {
    pub(super) fn side_active(&self) -> bool {
        lock(&self.side_session).active.is_some()
    }
}

/// 一个独立的旁路会话。持有它自己的 `AgentSession`（in-memory）。
pub struct SideSession {
    main: AgentSession,
    session: AgentSession,
    readonly_tools: AtomicBool,
    explicit_model: AtomicBool,
    unavailable_model: AtomicBool,
    seed_len: usize,
    main_session_id: String,
}

impl SideSession {
    /// 用主会话的只读资源开一个旁路会话，初始上下文是主会话已提交的消息快照。
    pub async fn open(main: &AgentSession) -> Result<Self, SideSessionError> {
        let main_session_id = main.session_id();
        let cwd = main.cwd().to_string_lossy().into_owned();
        let model_runtime = main.model_runtime().clone();
        let resource_loader = main.resource_loader();
        let scoped_models = main.scoped_models();
        let seed = main.messages();
        let seed_len = seed.len();
        let main_model = side_main_model(main);
        // Keep the provider/auth path assembled by the main SDK session. The bare
        // `stream_simple_stream_fn` only reaches globally registered compat providers,
        // so it can silently leave a real terminal side prompt without a request.
        let stream_fn = lock(&main.core.subagent_original_stream_function).clone();

        let settings = Settings {
            disable_all_hooks: Some(true),
            ..Default::default()
        };
        let settings_manager = SettingsManager::in_memory(settings);

        let mut session_manager = SessionManager::in_memory(&cwd, None, None)?;
        for message in &seed {
            session_manager.append_message(message.clone())?;
        }

        let choice = lock(&main.core.side_session).choice.clone();
        let choice = choice.filter(|(session_id, _, _)| session_id == &main_session_id);
        let explicit_model = choice.is_some();
        let selected = choice
            .and_then(|(_, provider, id)| model_runtime.get_model(&provider, &id))
            .filter(|model| !is_virtual_model(model));
        let unavailable_model = explicit_model && selected.is_none();
        let model = if explicit_model {
            selected
        } else {
            pick_side_model(&model_runtime, main_model)
        };
        let agent = Agent::new(AgentOptions {
            initial_state: Some(AgentInitialState {
                system_prompt: Some(String::new()),
                model: model.clone(),
                thinking_level: None,
                tools: Some(Vec::new()),
                messages: Some(seed),
            }),
            convert_to_llm: Some(Arc::new(|messages: Vec<AgentMessage>| {
                convert_to_llm(&messages)
            })),
            stream_fn: Some(stream_fn),
            ..Default::default()
        })
        .map_err(|error| SideSessionError::Create(error.to_string()))?;

        let config = AgentSessionConfig {
            agent,
            session_manager,
            settings_manager,
            cwd,
            scoped_models,
            resource_loader: crate::share_resource_loader(Box::new(SideResourceLoader {
                inner: resource_loader,
            })),
            custom_tools: Vec::new(),
            model_runtime,
            account_bound: false,
            cache_warmer: None,
            initial_active_tool_names: Some(Vec::new()),
            uses_default_tools: Some(false),
            default_tool_modifiers: Vec::new(),
            allowed_tool_names: None,
            excluded_tool_names: None,
            host_only_tool_names: Vec::new(),
            structured_output_schema: None,
            base_tools_override: None,
            extension_runner_ref: None,
            session_start_event: None,
            memory: None,
            memory_enabled_override: Some(false),
            memory_writes: None,
            output_language: None,
            continuity: None,
            continuity_disabled: true,
            telemetry: None,
        };
        let core = Arc::new(
            Core::new(config, None, false, None, false)
                .await
                .map_err(SideSessionError::Create)?,
        );
        let resource_loader_id = core
            .resource_loader_id
            .expect("side session registers a resource loader");
        core.install_structured_output_finish_turn();
        core.install_agent_hooks();
        core.bind_prompt_executor();
        let session = AgentSession {
            core: Arc::clone(&core),
            resource_loader_id,
        };
        // No configured fallback chain may send the copied transcript elsewhere.
        session.set_fallback_models_override(Some(Vec::new()));
        session.refresh_command_sources();
        session.build_runtime(Some(Vec::new()), None, false);
        // build_runtime 里的 tool_permission::bind 是全局的，绑到了旁路 core；绑回主 core。
        super::session_init::tool_permission::bind(&main.core);
        session.set_permission_mode(PermissionMode::ReadOnly);
        session.set_active_tools_by_name(Vec::new());

        Ok(Self {
            main: main.clone(),
            session,
            readonly_tools: AtomicBool::new(false),
            explicit_model: AtomicBool::new(explicit_model),
            unavailable_model: AtomicBool::new(unavailable_model),
            seed_len,
            main_session_id,
        })
    }

    pub fn agent_session(&self) -> &AgentSession {
        &self.session
    }

    pub fn session_id(&self) -> String {
        self.session.session_id()
    }

    pub fn model(&self) -> Option<Model> {
        self.session.model()
    }

    pub fn messages(&self) -> Vec<AgentMessage> {
        self.session.messages()
    }

    pub fn is_running(&self) -> bool {
        self.session.is_streaming()
    }

    pub fn stats(&self) -> SessionStats {
        self.session.get_session_stats()
    }

    pub fn readonly_tools_enabled(&self) -> bool {
        self.readonly_tools.load(Ordering::SeqCst)
    }

    /// 最后一条非空 assistant 文本（旁路浮层当前可见的答案）。
    pub fn visible_answer(&self) -> Option<String> {
        self.session
            .messages()
            .iter()
            .skip(self.seed_len)
            .rev()
            .filter(|message| message.role() == "assistant")
            .map(agent_message_text)
            .find(|text| !text.trim().is_empty())
    }

    /// 旁路对话的文本摘要（`(role, text)`），供 UI 渲染。
    pub fn transcript(&self) -> Vec<(String, String)> {
        self.session
            .messages()
            .iter()
            .skip(self.seed_len)
            .filter_map(|message| {
                let text = agent_message_text(message);
                if text.trim().is_empty() {
                    return None;
                }
                let role = if message.role() == "assistant" {
                    "assistant"
                } else {
                    "user"
                };
                Some((role.to_string(), text))
            })
            .collect()
    }

    /// 发一句问题。运行中排队（follow up），不打断当前回答。
    pub async fn prompt(&self, text: String) -> Result<(), SideSessionError> {
        // A side window can outlive a main-model change. Re-evaluate automatic
        // selection before sending its snapshot, while retaining explicit choices.
        if self.main.session_id() != self.main_session_id {
            return Err(SideSessionError::MainSessionChanged);
        }
        if self.unavailable_model.load(Ordering::SeqCst) {
            return Err(SideSessionError::SideModelUnavailable);
        }
        if self.explicit_model.load(Ordering::SeqCst) {
            let current = self.model().ok_or(SideSessionError::SideModelUnavailable)?;
            if self
                .session
                .model_runtime()
                .get_model(&current.provider, &current.id)
                .as_ref()
                != Some(&current)
            {
                return Err(SideSessionError::SideModelUnavailable);
            }
        }
        if !self.explicit_model.load(Ordering::SeqCst) {
            let model = pick_side_model(self.session.model_runtime(), side_main_model(&self.main))
                .ok_or(SideSessionError::NoMainModel)?;
            if self.model().as_ref() != Some(&model) {
                if self.is_running() {
                    return Err(SideSessionError::SideModelBusy);
                }
                self.session
                    .set_model(
                        model,
                        ModelMutationOptions {
                            persist: Some(false),
                        },
                    )
                    .await?;
            }
        }
        self.session
            .prompt(
                text,
                PromptOptions {
                    streaming_behavior: Some(StreamingBehavior::FollowUp),
                    source: Some(InputSource::Rpc),
                    ..Default::default()
                },
            )
            .await?;
        Ok(())
    }

    /// 只中止旁路会话，不动主会话。
    pub async fn abort(&self) {
        self.session.abort().await;
    }

    /// 关闭旁路：先中止，再释放（不写任何会话文件）。
    pub async fn close(&self) {
        self.session.abort().await;
        self.session.dispose();
    }

    /// 只读工具开关（默认关）。开时仅 `read`/`grep`/`find`/`ls`，权限始终 `ReadOnly`。
    pub fn set_readonly_tools(&self, enabled: bool) {
        self.readonly_tools.store(enabled, Ordering::SeqCst);
        self.session.set_permission_mode(PermissionMode::ReadOnly);
        self.session
            .set_active_tools_by_name(self.readonly_tool_names(enabled));
    }

    fn readonly_tool_names(&self, enabled: bool) -> Vec<String> {
        if enabled {
            SIDE_READONLY_TOOL_NAMES
                .iter()
                .map(|name| (*name).to_string())
                .collect()
        } else {
            Vec::new()
        }
    }

    /// 显式选模型（`/side model <provider/model>`）。切换后重新套用只读工具表。
    pub async fn set_model(
        &self,
        provider: &str,
        model_id: &str,
    ) -> Result<Model, SideSessionError> {
        if self.is_running() {
            return Err(SideSessionError::SideModelBusy);
        }
        let model = self
            .session
            .model_runtime()
            .get_model(provider, model_id)
            .filter(|model| !is_virtual_model(model))
            .ok_or_else(|| SideSessionError::UnknownModel(format!("{provider}/{model_id}")))?;
        self.session
            .set_model(
                model.clone(),
                ModelMutationOptions {
                    persist: Some(false),
                },
            )
            .await?;
        self.session.set_permission_mode(PermissionMode::ReadOnly);
        self.session
            .set_active_tools_by_name(self.readonly_tool_names(self.readonly_tools_enabled()));
        if self.main.session_id() != self.main_session_id {
            return Err(SideSessionError::MainSessionChanged);
        }
        lock(&self.main.core.side_session).choice = Some((
            self.main_session_id.clone(),
            provider.to_string(),
            model_id.to_string(),
        ));
        self.unavailable_model.store(false, Ordering::SeqCst);
        self.explicit_model.store(true, Ordering::SeqCst);
        Ok(model)
    }

    /// 把旁路当前可见的那段答案写回主会话：一条 `kiana.side.conclusion` custom message。
    /// 主会话运行中会排队到 turn 结束 flush；空闲时立即 append；都不触发新 turn。
    pub async fn bring_back(&self, text: &str) -> Result<(), SideSessionError> {
        let message = CustomMessage {
            role: CustomRole::Custom,
            custom_type: SIDE_CONCLUSION_TYPE.to_string(),
            content: JsonValue::String(text.to_string()),
            display: true,
            details: Some(serde_json::json!({
                "source": "side",
                "model": self.model().map(|model| format!("{}/{}", model.provider, model.id)),
            })),
            timestamp: now_ms() as f64,
        };
        // trigger_turn = Some(false)：主 run 中只排队（turn 结束 flush），空闲立即 append，不触发新 turn。
        self.main
            .send_custom_message(message, Some(false), None)
            .await?;
        Ok(())
    }
}

fn side_main_model(main: &AgentSession) -> Option<Model> {
    main.selected_model()
        .filter(|model| !is_virtual_model(model))
}

/// Current catalog entries do not reliably distinguish chat from audio models.
/// Until that capability is available, retain the selected physical main model.
fn pick_side_model(_runtime: &ModelRuntime, main_model: Option<Model>) -> Option<Model> {
    main_model
}

/// 把主会话的资源加载器包一层：扩展恒为空（旁路不绑主扩展、不触发扩展加载），
/// 其余只读资源（技能、提示词、上下文文件）照常委托。
struct SideResourceLoader {
    inner: Arc<dyn ResourceLoader>,
}

impl ResourceLoader for SideResourceLoader {
    fn get_extensions(&self) -> LoadExtensionsResult {
        LoadExtensionsResult {
            extensions: Vec::new(),
            errors: Vec::new(),
            warnings: None,
            runtime: kiana_extensions::create_extension_runtime(),
        }
    }

    fn get_skills(&self) -> SkillsResult {
        self.inner.get_skills()
    }

    fn get_prompts(&self) -> PromptsResult {
        self.inner.get_prompts()
    }

    #[cfg(feature = "tui")]
    fn get_themes(&self) -> ThemesResult {
        self.inner.get_themes()
    }

    fn get_agents_files(&self) -> AgentsFilesResult {
        self.inner.get_agents_files()
    }

    fn get_system_prompt(&self) -> Option<String> {
        self.inner.get_system_prompt()
    }

    fn get_system_prompt_source(&self) -> Option<SystemPromptSource> {
        self.inner.get_system_prompt_source()
    }

    fn get_append_system_prompt(&self) -> Vec<String> {
        self.inner.get_append_system_prompt()
    }

    fn get_append_system_prompt_sources(&self) -> Vec<SystemPromptSource> {
        self.inner.get_append_system_prompt_sources()
    }

    fn extend_resources(&self, _paths: ResourceExtensionPaths) -> Result<(), ResourceLoaderError> {
        Ok(())
    }

    fn reload<'a>(
        &'a self,
        _options: Option<ResourceLoaderReloadOptions>,
    ) -> LocalBoxFuture<'a, Result<(), ResourceLoaderError>> {
        Box::pin(async { Ok(()) })
    }
}
