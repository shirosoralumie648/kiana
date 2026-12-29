//! Refresh between-turn tool declarations and prompt context.

use super::*;

impl Core {
    /// `prepareNextTurn` 钩子：turn 之间先做阈值压缩检查，再跑前一层 prepare 钩子，
    /// 然后按当前激活工具重建 run 级系统提示选项并生成增量 system 消息（追加到
    /// `messages` 返回，供 agent-core 插入下一轮上下文）。
    pub(in crate::agent_session) async fn prepare_next_turn(
        &self,
        turn: PrepareNextTurnContext,
        signal: Option<CancellationToken>,
        previous: Option<kiana_agent_core::agent::AgentPrepareNextTurnWithContextFn>,
    ) -> Option<AgentLoopTurnUpdate> {
        self.sync_skill_runtime();
        let context = self
            .compact_before_next_assistant_response(turn.context)
            .await;
        let previous_snapshot = match &previous {
            Some(previous) => {
                previous(
                    PrepareNextTurnContext {
                        context: context.clone(),
                        ..turn
                    },
                    signal,
                )
                .await
            }
            None => None,
        };
        let next_context = previous_snapshot
            .as_ref()
            .and_then(|update| update.context.clone())
            .unwrap_or(context);
        let run_options = lock(&self.run_system_prompt_options)
            .clone()
            .or_else(|| lock(&self.base_system_prompt_options).clone());
        let Some(run_options) = run_options else {
            return previous_snapshot;
        };
        let options = self.normalize_build_options(&run_options, self.get_active_tool_names());
        let update_message = self.prepare_prompt_and_tool_loadout(&options, &next_context.messages);
        *lock(&self.run_system_prompt_options) = Some(options);
        let (tools, model, thinking_level) = self.agent.with_state(|state| {
            (
                state.tools.clone(),
                state.model.clone(),
                state.thinking_level,
            )
        });
        Some(AgentLoopTurnUpdate {
            context: Some(AgentContext {
                messages: next_context.messages,
                tools: Some(tools),
            }),
            messages: match update_message {
                Some(message) => {
                    let mut messages = previous_snapshot
                        .as_ref()
                        .and_then(|update| update.messages.clone())
                        .unwrap_or_default();
                    messages.push(AgentMessage::Standard(Message::System(message)));
                    Some(messages)
                }
                None => previous_snapshot
                    .as_ref()
                    .and_then(|update| update.messages.clone()),
            },
            model,
            thinking_level: Some(thinking_level),
        })
    }

    /// `transformContext` 投影一：把 `hidden_declarations`（loadout hook 标记为隐藏的工具）
    /// 从 system 消息的 `tools_added`/`tools_removed` 里剔除，列表变空时键整体移除。
    pub(in crate::agent_session) async fn transform_hidden_declarations(
        &self,
        messages: Vec<AgentMessage>,
        signal: Option<CancellationToken>,
        previous: Option<kiana_agent_core::types::TransformContextFn>,
    ) -> Vec<AgentMessage> {
        let transformed = match &previous {
            Some(previous) => previous(messages, signal).await,
            None => messages,
        };
        self.visible_declarations(transformed)
    }

    /// Keep provider-visible schemas consistent between the main conversation
    /// and any summary request which reuses its prefix.
    pub(in crate::agent_session) fn visible_declarations(
        &self,
        transformed: Vec<AgentMessage>,
    ) -> Vec<AgentMessage> {
        let hidden = lock(&self.hidden_declarations).clone();
        let host_only = lock(&self.host_only_tool_names).clone();
        let structured_output_description = self
            .structured_output_schema
            .as_ref()
            .map(structured_output::structured_output_description);
        let pm = self.is_pm();
        let visible = |name: &str| {
            !hidden.contains(name)
                && !host_only.contains(name)
                && !self.is_host_only_tool(name)
                && (!pm || self.pm_allows(name))
        };
        transformed
            .into_iter()
            .map(|message| match message {
                AgentMessage::Standard(Message::System(mut system))
                    if system.tools_added.is_some() || system.tools_removed.is_some() =>
                {
                    if let Some(added) = system.tools_added.as_mut() {
                        added.retain(|tool| visible(&tool.name));
                        // The provider reconstructs declarations from system
                        // messages. Keep these schemas separate from runtime
                        // validation and the persisted session entries.
                        for tool in added.iter_mut() {
                            self.apply_dynamic_tool_declaration(tool);
                            if self.is_builtin_plan_tool(&tool.name) {
                                crate::agent_session::plan_tools::describe_steps(tool);
                            }
                        }
                        if let Some(description) = &structured_output_description {
                            for tool in added
                                .iter_mut()
                                .filter(|tool| self.is_reserved_tool(&tool.name))
                            {
                                tool.description.clone_from(description);
                            }
                        }
                    }
                    if let Some(removed) = system.tools_removed.as_mut() {
                        removed.retain(|tool| visible(&tool.name));
                    }
                    if system.tools_added.as_ref().is_some_and(Vec::is_empty) {
                        system.tools_added = None;
                    }
                    if system.tools_removed.as_ref().is_some_and(Vec::is_empty) {
                        system.tools_removed = None;
                    }
                    AgentMessage::Standard(Message::System(system))
                }
                other => other,
            })
            .collect()
    }
}
