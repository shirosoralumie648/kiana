//! 技能运行时：`context: fork` 单独执行、`model`/`effort` 临时覆盖、附带 hooks 同步与
//! 不支持写法的执行前提示。
//!
//! 激活台账仍在 `SkillTool` 里；这里负责把当前有效激活投影到会话状态上，并在激活撤销、
//! TTL 过期或会话结束时恢复。`sync_skill_runtime` 是幂等的，可以在回合边界、工具调用前后
//! 和钩子事件前重复调用。

use super::*;

mod fork;

use std::path::Path;

use chrono::{DateTime, Utc};

use crate::agent_definition::{AgentDefinitionLoader, AgentEffort};
use kiana_resources::skills::{
    SKILL_EFFORT_VALUES, SkillActivation, SkillContext, SkillMetadata, SkillSupportContext,
    analyze_skill_definition, normalize_skill_effort, skill_hooks_approval,
};

/// 技能覆盖生效前的会话模型与思考档位。
#[derive(Clone)]
pub(super) struct SkillOverrideBase {
    /// 覆盖前的模型（可能为 `None`，例如尚未选模型）。
    pub(super) model: Option<Model>,
    /// 覆盖前的思考档位。
    pub(super) thinking_level: ModelThinkingLevel,
}

/// 会话级技能运行时状态：模型/强度覆盖与已同步的 hooks 指纹。
#[derive(Default)]
pub(super) struct SkillRuntimeState {
    /// 当前由技能 `model`/`effort` 施加的临时覆盖。
    pub(super) overrides: SkillModelOverride,
    /// 上次同步给 hook runner 的技能 hooks 指纹，避免无变化时重复重建。
    pub(super) hooks_fingerprint: Option<String>,
}

/// 当前由技能 `model`/`effort` 施加的临时覆盖。
#[derive(Default)]
pub(super) struct SkillModelOverride {
    /// 第一个覆盖生效前捕获的基线；没有生效中的覆盖时为 `None`。
    pub(super) base: Option<SkillOverrideBase>,
    /// 上次因技能 `model:` 设置的模型；恢复时只在当前仍是它时还原。
    pub(super) applied_model: Option<Model>,
    /// 上次因技能 `effort:` 设置的思考档位；只在当前仍是它且不同于基线时还原。
    pub(super) applied_effort: Option<ModelThinkingLevel>,
    /// 上次切换模型时连带设置的思考档位；只在当前仍是它且不同于基线时还原。
    pub(super) applied_model_thinking: Option<ModelThinkingLevel>,
}

/// 会话侧支持检查所需的可用模型、可用助手与 hooks 审批状态。
struct SkillSupportInputs {
    models: Vec<String>,
    agents: Vec<String>,
    hooks_approved: Option<bool>,
}

/// 把技能 `effort` 归一化为模型思考档位；不认识的值显式报错。
fn skill_effort_level(skill: &str, raw: &str) -> Result<ModelThinkingLevel, String> {
    match normalize_skill_effort(raw) {
        Some("off") => Ok(ModelThinkingLevel::Off),
        Some("minimal") => Ok(ModelThinkingLevel::Minimal),
        Some("low") => Ok(ModelThinkingLevel::Low),
        Some("medium") => Ok(ModelThinkingLevel::Medium),
        Some("high") => Ok(ModelThinkingLevel::High),
        Some("xhigh") => Ok(ModelThinkingLevel::Xhigh),
        Some("max") => Ok(ModelThinkingLevel::Max),
        _ => Err(format!(
            "技能 {skill} 的 effort `{raw}` 不认识；支持：{}",
            SKILL_EFFORT_VALUES.join("、")
        )),
    }
}

/// 把技能 `effort` 映射为 fork 子代理支持的 [`AgentEffort`]。
pub(super) fn skill_agent_effort(skill: &str, raw: &str) -> Result<AgentEffort, String> {
    match normalize_skill_effort(raw) {
        Some("low") => Ok(AgentEffort::Low),
        Some("medium") => Ok(AgentEffort::Medium),
        Some("high") => Ok(AgentEffort::High),
        Some("xhigh") => Ok(AgentEffort::XHigh),
        Some("max") => Ok(AgentEffort::Max),
        Some("off") | Some("minimal") => Err(format!(
            "技能 {skill} 的 context: fork 不支持 effort `{raw}`；可用：low、medium、high、xhigh、max"
        )),
        _ => Err(format!(
            "技能 {skill} 的 effort `{raw}` 不认识；支持：{}",
            SKILL_EFFORT_VALUES.join("、")
        )),
    }
}

impl Core {
    /// 锁定技能运行时状态。
    fn skill_state(&self) -> std::sync::MutexGuard<'_, SkillRuntimeState> {
        lock(&self.skill_state)
    }

    /// 按名字查找当前加载的技能定义。
    pub(super) fn skill_definition(&self, name: &str) -> Option<SkillDefinition> {
        lock(&self.skill_definitions)
            .iter()
            .find(|definition| definition.name() == name)
            .cloned()
    }

    /// 把当前有效技能激活同步到会话：清理过期激活、应用/恢复 `model` 与 `effort`、
    /// 安装/卸载技能附带的 hooks。
    pub(super) fn sync_skill_runtime(&self) {
        let now = now_utc();
        {
            let tool = lock(&self.skill_tool);
            if let Some(tool) = tool.as_ref() {
                tool.activations().prune_expired(now);
            }
        }
        self.sync_skill_overrides(now);
        self.sync_skill_hooks();
    }

    /// 当前有效（未过期、`inline`）的技能激活快照。
    fn active_inline_activations(&self, now: DateTime<Utc>) -> Vec<SkillActivation> {
        let tool = lock(&self.skill_tool);
        let Some(tool) = tool.as_ref() else {
            return Vec::new();
        };
        tool.activations()
            .active(now)
            .into_iter()
            .filter(|activation| activation.context == SkillContext::Inline)
            .collect()
    }

    /// 当前有效激活里 `inline` 技能的附带 hooks（按激活顺序）。
    pub(super) fn active_skill_hooks(&self) -> Vec<(String, JsonValue)> {
        let now = now_utc();
        let tool = lock(&self.skill_tool);
        let Some(tool) = tool.as_ref() else {
            return Vec::new();
        };
        tool.activations()
            .active(now)
            .into_iter()
            .filter(|activation| {
                activation.context == SkillContext::Inline
                    && activation
                        .hooks
                        .as_ref()
                        .is_some_and(|hooks| !hooks.is_null())
            })
            .filter_map(|activation| activation.hooks.map(|hooks| (activation.skill_name, hooks)))
            .collect()
    }

    /// 按当前有效激活应用或恢复 `model`/`effort` 覆盖。
    fn sync_skill_overrides(&self, now: DateTime<Utc>) {
        let active = self.active_inline_activations(now);
        if active.is_empty() && self.skill_state().overrides.base.is_none() {
            return;
        }
        if active.is_empty() {
            self.restore_skill_overrides();
            return;
        }
        let target_model = active.iter().rev().find_map(|activation| {
            activation
                .model
                .as_ref()
                .map(|raw| (activation.skill_name.clone(), raw.clone()))
        });
        let target_effort = active.iter().rev().find_map(|activation| {
            activation
                .effort
                .as_ref()
                .map(|raw| (activation.skill_name.clone(), raw.clone()))
        });
        let resolved_model = match target_model {
            Some((skill, raw)) => match self.resolve_skill_model(&skill, &raw) {
                Ok(model) => Some(model),
                Err(error) => {
                    self.emit_skill_runtime_error(&error);
                    return;
                }
            },
            None => None,
        };
        let resolved_level = match target_effort {
            Some((skill, raw)) => match skill_effort_level(&skill, &raw) {
                Ok(level) => Some(level),
                Err(error) => {
                    self.emit_skill_runtime_error(&error);
                    return;
                }
            },
            None => None,
        };
        if resolved_model.is_none() && resolved_level.is_none() {
            self.restore_skill_overrides();
        } else {
            self.apply_skill_overrides(resolved_model, resolved_level);
        }
    }

    /// 应用当前技能要求的模型/思考档位；未要求的维度恢复基线。
    fn apply_skill_overrides(
        &self,
        resolved_model: Option<Model>,
        resolved_level: Option<ModelThinkingLevel>,
    ) {
        let current_model = self.current_model();
        let current_thinking = self.agent.thinking_level();
        let (base_model, base_thinking, applied_model, applied_effort, applied_model_thinking) = {
            let mut guard = self.skill_state();
            let state = &mut guard.overrides;
            if state.base.is_none() {
                state.base = Some(SkillOverrideBase {
                    model: current_model.clone(),
                    thinking_level: current_thinking,
                });
            }
            let base = state.base.clone().expect("base was just ensured");
            (
                base.model,
                base.thinking_level,
                state.applied_model.clone(),
                state.applied_effort,
                state.applied_model_thinking,
            )
        };

        // 模型动作：切换到技能指定模型，或在技能撤销后恢复基线模型。
        let mut model_action: Option<(Model, ModelThinkingLevel, bool)> = None;
        if let Some(model) = resolved_model.as_ref() {
            if !models_equal(current_model.as_ref(), Some(model)) {
                let level = self.thinking_level_for_model_switch(Some(model), resolved_level);
                model_action = Some((model.clone(), level, false));
            }
        } else if applied_model
            .as_ref()
            .is_some_and(|applied| models_equal(current_model.as_ref(), Some(applied)))
            && let Some(base_model) = base_model.as_ref()
            && !models_equal(current_model.as_ref(), Some(base_model))
        {
            let level = resolved_level.unwrap_or(base_thinking);
            model_action = Some((base_model.clone(), level, true));
        }

        // 模型动作之外单独的思考档位动作（显式 effort 或撤销后的恢复）。
        let thinking_action = if model_action.is_some() {
            None
        } else if let Some(level) = resolved_level {
            Some(level)
        } else if applied_effort.is_some_and(|applied| current_thinking == applied)
            && current_thinking != base_thinking
        {
            Some(base_thinking)
        } else if resolved_model.is_none()
            && applied_model_thinking.is_some_and(|applied| current_thinking == applied)
            && current_thinking != base_thinking
        {
            Some(base_thinking)
        } else {
            None
        };

        let mut switched = false;
        let mut restored = false;
        if let Some((model, level, restoring)) = model_action {
            let previous_model = current_model.clone();
            self.agent.set_model(model.clone());
            self.rebuild_builtin_tool_definitions();
            if let Err(error) = self
                .with_session_mut(|manager| manager.append_model_change(&model.provider, &model.id))
            {
                self.emit_skill_runtime_error(&format!("技能切换模型后写入会话失败：{error}"));
            }
            if let Some(runner) = self.runner() {
                spawn_local_event(
                    runner,
                    ExtensionEvent::ModelSelect(ModelSelectEvent {
                        event_type: ModelSelectEventType::ModelSelect,
                        model: model.clone(),
                        previous_model,
                        source: if restoring {
                            ModelSelectSource::Restore
                        } else {
                            ModelSelectSource::Set
                        },
                    }),
                );
            }
            if let Err(error) = self.set_thinking_level_impl(level, ModelMutationOptions::default())
            {
                self.emit_skill_runtime_error(&format!("应用技能思考强度失败：{error}"));
            }
            switched = !restoring;
            restored = restoring;
        } else if let Some(level) = thinking_action
            && let Err(error) = self.set_thinking_level_impl(level, ModelMutationOptions::default())
        {
            self.emit_skill_runtime_error(&format!("应用技能思考强度失败：{error}"));
        }

        let current_after = self.current_model();
        let thinking_after = self.agent.thinking_level();
        let mut guard = self.skill_state();
        let state = &mut guard.overrides;
        state.applied_model = match resolved_model.as_ref() {
            Some(model) if models_equal(current_after.as_ref(), Some(model)) => current_after,
            _ => None,
        };
        state.applied_effort = resolved_level
            .filter(|_| thinking_after != base_thinking)
            .map(|_| thinking_after);
        if switched {
            state.applied_model_thinking =
                (thinking_after != base_thinking).then_some(thinking_after);
        } else if restored || resolved_model.is_none() {
            state.applied_model_thinking = None;
        }
    }

    /// 恢复技能覆盖前的模型与思考档位，并清空基线。
    fn restore_skill_overrides(&self) {
        let state = {
            let mut guard = self.skill_state();
            std::mem::take(&mut guard.overrides)
        };
        let Some(base) = state.base else {
            return;
        };
        let current_model = self.current_model();
        let current_thinking = self.agent.thinking_level();
        let restore_model = state
            .applied_model
            .as_ref()
            .filter(|applied| models_equal(current_model.as_ref(), Some(applied)))
            .and_then(|_| base.model.clone())
            .filter(|model| !models_equal(current_model.as_ref(), Some(model)));
        let thinking_changed = state
            .applied_effort
            .is_some_and(|applied| current_thinking == applied)
            || state
                .applied_model_thinking
                .is_some_and(|applied| current_thinking == applied);
        if let Some(model) = restore_model {
            let previous_model = current_model;
            self.agent.set_model(model.clone());
            self.rebuild_builtin_tool_definitions();
            if let Err(error) = self
                .with_session_mut(|manager| manager.append_model_change(&model.provider, &model.id))
            {
                self.emit_skill_runtime_error(&format!("恢复技能前的模型后写入会话失败：{error}"));
            }
            if let Some(runner) = self.runner() {
                spawn_local_event(
                    runner,
                    ExtensionEvent::ModelSelect(ModelSelectEvent {
                        event_type: ModelSelectEventType::ModelSelect,
                        model,
                        previous_model,
                        source: ModelSelectSource::Restore,
                    }),
                );
            }
            if current_thinking != base.thinking_level || thinking_changed {
                if let Err(error) = self
                    .set_thinking_level_impl(base.thinking_level, ModelMutationOptions::default())
                {
                    self.emit_skill_runtime_error(&format!("恢复技能前的思考强度失败：{error}"));
                }
            }
        } else if thinking_changed && current_thinking != base.thinking_level {
            if let Err(error) =
                self.set_thinking_level_impl(base.thinking_level, ModelMutationOptions::default())
            {
                self.emit_skill_runtime_error(&format!("恢复技能前的思考强度失败：{error}"));
            }
        }
    }

    /// 会话结束时静默恢复覆盖状态（不写会话、不发事件）。
    pub(super) fn reset_skill_runtime_state(&self) {
        let state = {
            let mut guard = self.skill_state();
            std::mem::take(&mut guard.overrides)
        };
        if let Some(base) = state.base {
            let current_model = self.current_model();
            if let Some(model) = base.model
                && !models_equal(current_model.as_ref(), Some(&model))
            {
                self.agent.set_model(model);
                self.rebuild_builtin_tool_definitions();
            }
            if self.agent.thinking_level() != base.thinking_level {
                self.agent.set_thinking_level(base.thinking_level);
            }
        }
        let hooks_changed = {
            let mut state = self.skill_state();
            let changed = state
                .hooks_fingerprint
                .as_deref()
                .is_some_and(|value| value != "[]");
            state.hooks_fingerprint = None;
            changed
        };
        if hooks_changed {
            let runner = self.rebuild_hooks_from_settings();
            *lock(&self.hook_runner) = runner;
        }
    }

    /// 技能附带 hooks 变化时重建 hook runner；未变化时不重复重建。
    fn sync_skill_hooks(&self) {
        let hooks = self.active_skill_hooks();
        let fingerprint = hooks
            .iter()
            .map(|(event, value)| format!("{event}:{}", kiana_json::stringify_native(value)))
            .collect::<Vec<_>>()
            .join("|");
        let should_rebuild = {
            let mut state = self.skill_state();
            if state.hooks_fingerprint.as_deref() == Some(fingerprint.as_str()) {
                false
            } else if state.hooks_fingerprint.is_none() && hooks.is_empty() {
                state.hooks_fingerprint = Some(fingerprint);
                false
            } else {
                state.hooks_fingerprint = Some(fingerprint);
                true
            }
        };
        if should_rebuild {
            let runner = self.rebuild_hooks_from_settings();
            *lock(&self.hook_runner) = runner;
        }
    }

    /// 上报技能执行失败：既发扩展错误（若有 runner），也发用户可见的警告通知。
    pub(super) fn emit_skill_failure(&self, extension_path: &str, message: String) {
        self.emit_skill_expansion_error(extension_path, message.clone());
        self.emit_skill_runtime_error(&message);
    }

    /// 在事件流里发一条技能相关的警告（`HookNotification`，`hook_event = "Skill"`）。
    pub(super) fn emit_skill_runtime_error(&self, message: &str) {
        self.emit(AgentSessionEvent::HookNotification {
            message: message.to_string(),
            level: "warning".to_string(),
            hook_event: "Skill".to_string(),
        });
    }

    /// 解析技能 `model:` 引用（`id`、`provider/id` 或显示名）；找不到显式报错。
    pub(super) fn resolve_skill_model(&self, skill: &str, raw: &str) -> Result<Model, String> {
        let models = self.model_runtime.get_models(None);
        if let Some(model) = models.iter().find(|model| {
            model.id == raw
                || format!("{}/{}", model.provider, model.id) == raw
                || model.name == raw
        }) {
            return Ok(model.clone());
        }
        let available = models
            .iter()
            .map(|model| format!("{}/{}", model.provider, model.id))
            .collect::<Vec<_>>();
        let list = if available.is_empty() {
            "（当前没有可用模型）".to_string()
        } else {
            available.join("、")
        };
        Err(format!(
            "技能 {skill} 指定的模型 `{raw}` 找不到；可用模型：{list}。请换成可用的模型，或从技能里去掉 model"
        ))
    }

    /// 激活前校验技能声明的 `model`/`effort` 是否可执行。
    pub(super) fn validate_skill_overrides(
        &self,
        definition: &SkillDefinition,
    ) -> Result<(), String> {
        let name = definition.name();
        if let Some(raw) = definition.metadata.model.as_deref() {
            self.resolve_skill_model(name, raw)?;
        }
        if let Some(raw) = definition.metadata.effort.as_deref() {
            match definition.metadata.context {
                SkillContext::Fork => {
                    skill_agent_effort(name, raw)?;
                }
                SkillContext::Inline => {
                    skill_effort_level(name, raw)?;
                }
            }
        }
        Ok(())
    }

    /// 收集会话侧支持检查的上下文（可用模型、可用助手、hooks 是否已同意）。
    fn skill_support_inputs(&self, metadata: &SkillMetadata) -> SkillSupportInputs {
        let models = {
            let mut seen = IndexSet::new();
            for model in self.model_runtime.get_models(None) {
                seen.insert(model.id.clone());
                seen.insert(format!("{}/{}", model.provider, model.id));
                if !model.name.is_empty() {
                    seen.insert(model.name.clone());
                }
            }
            seen.into_iter().collect()
        };
        let agents = AgentDefinitionLoader::with_configured_roots(
            Path::new(&self.cwd),
            &self.settings_manager.agent_dir(),
            self.settings_manager.is_project_trusted(),
        )
        .with_cli_definitions(lock(&self.cli_agent_definitions).clone())
        .load()
        .definitions
        .into_iter()
        .map(|definition| definition.name)
        .collect();
        let hooks_approved = {
            let resolved = self.settings_manager.resolved();
            let approved: Vec<&str> = resolved.value()["hookTrust"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(JsonValue::as_str)
                .collect();
            skill_hooks_approval(metadata.hooks.as_ref(), &approved)
        };
        SkillSupportInputs {
            models,
            agents,
            hooks_approved,
        }
    }

    /// 执行前把技能里不会生效或无法执行的写法提示一次（`HookNotification`）。
    pub(super) fn emit_skill_support_notice(&self, definition: &SkillDefinition) {
        let inputs = self.skill_support_inputs(&definition.metadata);
        let context = SkillSupportContext {
            available_models: Some(&inputs.models),
            available_agents: Some(&inputs.agents),
            hooks_approved: inputs.hooks_approved,
        };
        let report = analyze_skill_definition(definition, &context);
        if report.is_clean() && report.ignored_fields.is_empty() {
            return;
        }
        let mut parts = report.issue_lines();
        for field in &report.ignored_fields {
            parts.push(format!("未知字段 `{field}` 会被忽略，不会生效"));
        }
        if parts.is_empty() {
            return;
        }
        self.emit_skill_runtime_error(&format!("技能 {}：{}", definition.name(), parts.join("；")));
    }

    /// 技能命令展开的异步入口：`context: fork` 交给子代理单独执行，其余走同步展开。
    pub(super) async fn expand_skill_command_async(&self, text: &str) -> String {
        if !text.starts_with("/skill:") {
            return text.to_string();
        }
        self.refresh_command_sources_from_loader();
        for prefix in ["/skill:deactivate", "/skill:off"] {
            if let Some(name) = text.strip_prefix(prefix).map(str::trim)
                && !name.is_empty()
            {
                return self.expand_skill_command(text);
            }
        }
        let (skill_name, args) = match text.find(' ') {
            Some(index) => (&text[7..index], js_trim(&text[index + 1..]).to_string()),
            None => (&text[7..], String::new()),
        };
        let definition = lock(&self.skill_definitions)
            .iter()
            .find(|definition| definition.name() == skill_name)
            .cloned();
        let Some(definition) = definition else {
            return self.expand_skill_command(text);
        };
        if definition.metadata.context != SkillContext::Fork {
            return self.expand_skill_command(text);
        }
        self.expand_fork_skill(&definition, &args).await
    }
}
