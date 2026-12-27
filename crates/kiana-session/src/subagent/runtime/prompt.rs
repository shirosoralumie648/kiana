//! 将父会话允许的技能、角色提示和生命周期钩子上下文带入子代理运行。

use kiana_resources::system_prompt::{DYNAMIC_BOUNDARY, OutputLanguage};

use super::*;

impl SubagentRuntimeOptions {
    /// Choose the execution instructions from the final, merged criteria.
    /// A family name changes guidance only. The verifier still parses and
    /// evaluates every condition, including unrecognized or malformed ones.
    pub(in crate::subagent) fn file_checks_only(&self) -> bool {
        !self.acceptance_criteria.is_empty()
            && self.acceptance_criteria.iter().all(|condition| {
                condition.trim().split_once(':').is_some_and(|(kind, _)| {
                    kind.eq_ignore_ascii_case("file") || kind.eq_ignore_ascii_case("file_written")
                })
            })
    }
}

impl SubagentParentContext {
    /// Supply the trusted skill definitions available for profile preloading.
    pub fn with_skills(mut self, skills: Vec<kiana_resources::skills::SkillDefinition>) -> Self {
        self.skills = skills;
        self
    }

    /// 共享父会话的私人内容触碰状态，让子代理和父会话互相看到。
    pub(crate) fn with_private_content(mut self, state: Arc<Mutex<PrivateTouchState>>) -> Self {
        self.private_content = state;
        self
    }

    /// 共享父会话「用户明确拒绝过的稳定效果」记忆。
    pub(crate) fn with_denied_effects(
        mut self,
        state: Arc<Mutex<crate::denied_effects::DeniedEffectStore>>,
    ) -> Self {
        self.denied_effects = state;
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

    pub(in crate::subagent) fn output_language(&self) -> Option<&str> {
        self.parent.output_language.as_deref()
    }

    /// 依次拼接环境信息、定义提示词、预加载技能和允许继承的项目指令。
    pub fn system_prompt(&self) -> String {
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let mut prompt = prompt_with_environment(&self.definition.prompt, &self.parent.cwd, &today);
        if self.options.pm_assignment {
            prompt.push_str(
                "\n\nYou are the worker for a project PM assignment. Implement the brief within the authorized scope. ",
            );
            prompt.push_str(if self.options.file_checks_only() {
                "The host verifies the file checks after your reply. Do not run extra verification commands, \
                 wrap file tools in a shell, or probe permissions. A permission denial stops this assignment. \
                 Follow the requested output format. When asked for only one value, return that value alone \
                 without labels, line numbers or commentary. Otherwise briefly report the result and any limits. \
                 Leave the acceptance decision to the host."
            } else {
                "The shell starts in your assigned working directory. For verification use only the agreed test \
                 commands, exactly as listed, once after the last edit. Do not prefix them with cd, add wrappers, \
                 run auxiliary scripts, or probe permissions. Once the required checks pass, report the change and \
                 evidence to your PM immediately. A permission denial stops this assignment."
            });
        }
        if let Some(language) = self.output_language() {
            bind_output_language(&mut prompt, OutputLanguage::from(language));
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

/// A layered definition already has an output-language slot beside its role charter.
fn bind_output_language(prompt: &mut String, language: OutputLanguage<'_>) {
    let rule = language.system_rule();
    let boundary = prompt.find(DYNAMIC_BOUNDARY).unwrap_or(0);
    let open = "<output_language>\n";
    let top_level_open = "\n<output_language>\n";
    let close = "\n</output_language>";
    let start = if prompt[boundary..].starts_with(open) {
        Some(boundary + open.len())
    } else {
        prompt[boundary..]
            .find(top_level_open)
            .map(|offset| boundary + offset + top_level_open.len())
    };
    if let Some(start) = start
        && let Some(end) = prompt[start..].find(close)
    {
        prompt.replace_range(start..start + end, &rule);
        return;
    }
    if !prompt.is_empty() {
        prompt.push_str("\n\n");
    }
    prompt.push_str(open);
    prompt.push_str(&rule);
    prompt.push_str(close);
}

fn prompt_with_environment(role_prompt: &str, cwd: &std::path::Path, date: &str) -> String {
    format!(
        "<environment>\nWorking directory: {}\nCurrent date: {date}\nOperating system: {}\nArchitecture: {}\n</environment>\n\n{role_prompt}",
        cwd.display(),
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_block_precedes_custom_prompt_unchanged() {
        let cwd = std::path::Path::new("/tmp/work dir");
        let date = chrono::Local::now().format("%Y-%m-%d").to_string();
        let custom = "CUSTOM PROMPT: 保留原文，不做删改。\n第二行原样保留。";
        let prompt = prompt_with_environment(custom, cwd, &date);
        assert!(prompt.starts_with("<environment>\n"));
        assert!(prompt.contains("Working directory: /tmp/work dir\n"));
        assert!(prompt.contains(&format!("Current date: {date}\n")));
        assert!(prompt.contains(&format!("Operating system: {}\n", std::env::consts::OS)));
        assert!(prompt.contains(&format!("Architecture: {}\n", std::env::consts::ARCH)));
        assert!(prompt.ends_with(&format!("</environment>\n\n{custom}")));
        assert!(!prompt.contains("<output_language>"));
        assert_eq!(prompt.matches("CUSTOM PROMPT").count(), 1);
    }

    #[test]
    fn worker_hints_require_an_explicit_wholly_file_based_contract() {
        let mut options = SubagentRuntimeOptions::default();
        assert!(!options.file_checks_only());
        options.acceptance_criteria = vec![
            " FILE:manifest.json json-exact:{\"name\":\"tests_passed:x\"}".into(),
            "file_written:manifest.json".into(),
        ];
        assert!(options.file_checks_only());
        for other in [
            "tests_passed:cargo test",
            "Tests_Passed:npm test",
            "file",
            "review",
        ] {
            options.acceptance_criteria[1] = other.to_owned();
            assert!(!options.file_checks_only());
        }
    }
}
