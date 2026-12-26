//! `context: fork` 技能：交给指定助手单独执行，只把结果文本交回主对话。

use super::super::*;
use super::skill_agent_effort;
use crate::agent_definition::AgentModel;
use kiana_resources::skills::{DEFAULT_SKILL_FORK_AGENT, SkillDefinition};

impl Core {
    /// 把 `context: fork` 技能交给指定助手单独执行，只把结果文本交回主对话。
    pub(super) async fn expand_fork_skill(
        &self,
        definition: &SkillDefinition,
        args: &str,
    ) -> String {
        let name = definition.name();
        let tool = self.ensure_skill_tool();
        let prompt = match tool.render_user_fork(name, args) {
            Ok(prompt) => prompt,
            Err(error) => {
                let message = format!("技能 {name} 无法执行：{error}");
                self.emit_skill_failure(definition.file_path(), error);
                return message;
            }
        };
        let agent_name = definition
            .metadata
            .agent
            .as_deref()
            .map(str::trim)
            .filter(|agent| !agent.is_empty())
            .unwrap_or(DEFAULT_SKILL_FORK_AGENT)
            .to_string();
        let Some(resource_loader_id) = self.resource_loader_id else {
            let message = format!("技能 {name} 需要 fork 子代理，但当前会话没有资源加载器");
            self.emit_skill_failure(definition.file_path(), message.clone());
            return message;
        };
        let Some(core) = lock(&self.self_ref).upgrade() else {
            let message = format!("技能 {name} 需要 fork 子代理，但会话已结束");
            self.emit_skill_failure(definition.file_path(), message.clone());
            return message;
        };
        let session = AgentSession {
            core,
            resource_loader_id,
        };
        let mut agent_definition = match session.load_subagent_definition(&agent_name) {
            Ok(loaded) => loaded,
            Err(error) => {
                let message = format!("技能 {name} 指定的助手 `{agent_name}` 不可用：{error}");
                self.emit_skill_failure(definition.file_path(), message.clone());
                return message;
            }
        };
        if let Some(raw) = definition.metadata.model.as_deref() {
            match self.resolve_skill_model(name, raw) {
                Ok(model) => {
                    agent_definition.model =
                        AgentModel::Named(format!("{}/{}", model.provider, model.id));
                }
                Err(error) => {
                    self.emit_skill_failure(definition.file_path(), error.clone());
                    return error;
                }
            }
        }
        if let Some(raw) = definition.metadata.effort.as_deref() {
            match skill_agent_effort(name, raw) {
                Ok(effort) => agent_definition.effort = Some(effort),
                Err(error) => {
                    self.emit_skill_failure(definition.file_path(), error.clone());
                    return error;
                }
            }
        }
        self.emit_skill_support_notice(definition);
        let cancel = self.config_watch_cancel.child_token();
        match session
            .spawn_subagent(
                agent_definition,
                crate::subagent::SubagentRuntimeOptions::default(),
                prompt,
                Some(cancel),
            )
            .await
        {
            Ok(outcome) => {
                if outcome.terminal.terminal == crate::subagent::SubagentTerminal::Completed {
                    if let Some(result) = outcome.terminal.result.clone() {
                        return result;
                    }
                    if let Some(output) = outcome.output {
                        return kiana_json::stringify(&kiana_json::normalize_numbers(output));
                    }
                    String::new()
                } else {
                    let reason = outcome.terminal.error.clone().unwrap_or_else(|| {
                        format!("子代理以 {} 结束", outcome.terminal.terminal.as_str())
                    });
                    self.emit_skill_failure(
                        definition.file_path(),
                        format!("技能 {name} 的助手 `{agent_name}` 失败：{reason}"),
                    );
                    format!("技能 {name} 无法执行：{reason}")
                }
            }
            Err(error) => {
                self.emit_skill_failure(
                    definition.file_path(),
                    format!("技能 {name} 的助手 `{agent_name}` 无法启动：{error}"),
                );
                format!("技能 {name} 无法执行：{error}")
            }
        }
    }
}
