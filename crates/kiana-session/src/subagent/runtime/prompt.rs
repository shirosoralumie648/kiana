use super::*;

impl SubagentParentContext {
    /// Supply the trusted skill definitions available for profile preloading.
    pub fn with_skills(mut self, skills: Vec<kiana_resources::skills::SkillDefinition>) -> Self {
        self.skills = skills;
        self
    }
}

impl SubagentRuntime {
    pub(in crate::subagent) async fn start_hook_context(
        &self,
        cancel: &CancellationToken,
    ) -> Option<String> {
        let hooks = self.tool_hooks.as_ref()?;
        let mut input = hooks.input.clone();
        input.hook_event_name = HookEvent::SubagentStart;
        let mut outcome = hooks.run_lifecycle(input, cancel).await?;

        if outcome.runs.iter().any(|run| run.exit_code == Some(2)) {
            // 共享执行器也聚合 exit 2 的 JSON 上下文。启动事件只注入成功的输出。
            outcome.additional_context = outcome
                .runs
                .iter()
                .filter(|run| {
                    !run.asynchronous
                        && (run.exit_code == Some(0) || matches!(run.http_status, Some(200..=299)))
                })
                .filter_map(|run| match parse_stdout(&run.stdout) {
                    ParsedStdout::Plain(text) if run.exit_code == Some(0) => Some(text),
                    ParsedStdout::Json(json) => json
                        .hook_specific_output
                        .filter(|output| {
                            output
                                .hook_event_name
                                .as_deref()
                                .is_none_or(|name| name == HookEvent::SubagentStart.as_str())
                        })
                        .and_then(|output| output.additional_context),
                    _ => None,
                })
                .collect();
        }
        outcome.additional_context_xml()
    }

    pub(in crate::subagent) async fn stop_hook_feedback(
        &self,
        active: bool,
        last_assistant_message: Option<&str>,
        cancel: &CancellationToken,
    ) -> Option<String> {
        let hooks = self.tool_hooks.as_ref()?;
        let mut input = hooks.input.clone().with_stop_hook_active(active);
        input.hook_event_name = HookEvent::SubagentStop;
        input.agent_transcript_path = self.session_file();
        input.last_assistant_message = last_assistant_message.map(str::to_owned);
        let outcome = hooks.run_lifecycle(input, cancel).await?;
        outcome.blocking_error().map(str::to_owned)
    }

    /// 依次拼接定义提示词、预加载技能和允许继承的项目指令。
    pub fn system_prompt(&self) -> String {
        let mut prompt = self.definition.prompt.clone();
        if let Some(language) = &self.parent.output_language {
            crate::work_pm_v2::roles::bind_output_language(&self.definition, &mut prompt, language);
        }
        for name in &self.definition.skills {
            if let Some(skill) = self.parent.skills.iter().find(|skill| skill.name() == name)
                && !skill.content.is_empty()
            {
                prompt.push_str(&format!(
                    "\n\nPreloaded skill: {}\n\n{}",
                    skill.name(),
                    skill.content
                ));
            }
        }
        if !self.omit_claude_md()
            && let Some(context) = &self.parent.project_context
        {
            prompt.push_str("\n\n");
            prompt.push_str(context);
        }
        prompt
    }
}
