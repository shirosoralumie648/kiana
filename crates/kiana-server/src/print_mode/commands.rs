//! Local and registered commands run before building a model request.

use super::*;

#[path = "goal.rs"]
mod goal;

fn normalize_init_command_text(text: &mut String) {
    let is_init_command = text
        .trim()
        .strip_prefix('/')
        .and_then(|slash| slash.split_whitespace().next())
        .is_some_and(|name| name == "init");
    if is_init_command {
        // Command recognition trims surrounding whitespace, and template expansion
        // requires the slash to be the first character.
        *text = text.trim_start().to_owned();
    }
}

impl PrintRun {
    /// Suppress the previous assistant projection, including on local errors.
    fn mark_local(&self) {
        self.last_was_local_command.store(true, Ordering::SeqCst);
        self.shared.clear_projection_failed();
    }

    fn command_error(&self, session: &dyn PrintSession, message: String) -> i32 {
        if self.mode == PrintOutputMode::JsonResult {
            let mut result = panel_result(session.session_id(), message, self.shared.query_id());
            result.subtype = ResultSubtype::ErrorDuringExecution;
            self.io.write_raw(&result.to_json_line());
        } else {
            self.errors.write_line(&message);
        }
        2
    }

    async fn try_headless_command(
        &self,
        session: &dyn PrintSession,
        metadata: &CommandMetadata,
        args: &str,
        interrupt: Option<&CancellationToken>,
    ) -> Option<Result<i32, String>> {
        if metadata.headless_policy == HeadlessPolicy::Host {
            return Some(self.try_doctor(session, args).await);
        }
        if metadata.name == "goal" {
            return Some(Box::pin(self.goal_command(session, args, interrupt)).await);
        }
        if self.mode == PrintOutputMode::Json {
            return None;
        }
        let name = metadata.name;
        if name == "work" {
            let workbench_enabled = session
                .agent_session()
                .settings_manager()
                .get_workbench_settings()
                .enabled;
            if let Some(subcommand) = work_write_subcommand(args, workbench_enabled) {
                let message = format!(
                    "/work {subcommand} is not available in non-interactive mode. Use TUI or Desktop."
                );
                return Some(Ok(self.command_error(session, message)));
            }
        }
        if self.mode != PrintOutputMode::Text {
            return None;
        }
        let unavailable = || {
            self.errors
                .write_line(&format!("/{name} is not available in non-interactive mode"));
            Some(Ok(2))
        };
        let output = match metadata.headless_policy {
            // `/init` 在文本模式仍需展开提示模板，供脚本生成 AGENTS.md；其他 Prompt
            // 命令仍在这里拦截，只有集成命令交给后续处理。
            HeadlessPolicy::Prompt if name == "init" => return None,
            HeadlessPolicy::Prompt if is_integration_command(name) => return None,
            HeadlessPolicy::Prompt => return unavailable(),
            HeadlessPolicy::Unsupported => return unavailable(),
            HeadlessPolicy::Host => unreachable!("host commands are handled before text commands"),
            HeadlessPolicy::Text if name == "work" => {
                let session = session.agent_session();
                if !session.settings_manager().get_workbench_settings().enabled {
                    return None;
                }
                let cancel = interrupt.cloned().unwrap_or_default();
                workbench_snapshot(session, args, &cancel)
                    .await
                    .map(|snapshot| kiana_json::js_object::stringify(&snapshot))
                    .map_err(|error| kiana_json::js_object::stringify(&json!(error)))
            }
            // Panel commands (including `/context` and `/agents`) delegate to `panel_commands::execute_headless`.
            HeadlessPolicy::Text if metadata.is_panel => {
                return None;
            }
            HeadlessPolicy::Text => readonly_text_command(session, name, args),
        };
        if self.shared.signal_triggered.load(Ordering::SeqCst) {
            return Some(Ok(0));
        }
        Some(output.map(|text| {
            self.io.write_raw(&format!("{text}\n"));
            0
        }))
    }

    pub(super) async fn try_local_command(
        &self,
        session: &dyn PrintSession,
        text: &mut String,
        last_message: Option<&mut LastMessageWriter>,
        interrupt: Option<&CancellationToken>,
    ) -> Option<Result<i32, String>> {
        if self.mode == PrintOutputMode::Text {
            normalize_init_command_text(text);
        }
        if let Some(slash) = text.trim().strip_prefix('/') {
            let (name, args) = slash
                .split_once(char::is_whitespace)
                .map_or((slash, ""), |(name, args)| (name, args.trim()));
            let handled = match lookup_command_metadata(name) {
                Some(metadata) => {
                    self.try_headless_command(session, metadata, args, interrupt)
                        .await
                }
                None => session
                    .agent_session()
                    .unknown_user_command(text)
                    .map(|error| Ok(self.command_error(session, error.to_string()))),
            };
            if let Some(exit) = handled {
                self.mark_local();
                return Some(exit);
            }
        }
        if self.mode == PrintOutputMode::Json {
            return None;
        }
        if panel_commands::is_panel_command_text(text)
            && let Some(output) = run_panel_command(session, text, interrupt).await
        {
            self.mark_local();
            if self.shared.signal_triggered.load(Ordering::SeqCst) {
                return Some(Ok(0));
            }
            let interrupted = interrupt.is_some_and(CancellationToken::is_cancelled)
                || session.permission_interrupted();
            let output = if interrupted {
                String::new()
            } else {
                match output {
                    Ok(output) => output,
                    Err(error) => return Some(Err(error)),
                }
            };
            let mut result = panel_result(session.session_id(), output, self.shared.query_id());
            if interrupted {
                result.subtype = ResultSubtype::ErrorDuringExecution;
                result.stop_reason = Some(ProtocolStopReason::Aborted);
            }
            if self.mode == PrintOutputMode::JsonResult {
                self.io.write_raw(&result.to_json_line());
            } else if !result.is_error() {
                self.io.write_raw(&format!("{}\n", result.result));
            }
            if !result.is_error()
                && let Some(writer) = last_message
                && let Err(error) = write_last_message(
                    writer,
                    session.last_assistant_text().as_deref(),
                    None,
                    self.errors.as_ref(),
                )
            {
                return Some(Err(error));
            }
            return Some(Ok(i32::from(result.is_error())));
        }
        if text
            .split_whitespace()
            .next()
            .and_then(|word| word.strip_prefix('/'))
            .is_some_and(is_integration_command)
        {
            let cancel = interrupt.cloned().unwrap_or_default();
            let outcome = execute_integration_command(
                &session.agent_session(),
                text,
                &SystemGitRunner::default(),
                &cancel,
            )
            .await;
            if self.shared.signal_triggered.load(Ordering::SeqCst) {
                return Some(Ok(0));
            }
            match outcome {
                IntegrationCommandOutcome::Output { text, exit_code } => {
                    self.mark_local();
                    let interrupted = cancel.is_cancelled() || session.permission_interrupted();
                    let output = if interrupted { String::new() } else { text };
                    let mut result =
                        panel_result(session.session_id(), output, self.shared.query_id());
                    if interrupted || exit_code != 0 {
                        result.subtype = ResultSubtype::ErrorDuringExecution;
                    }
                    if interrupted {
                        result.stop_reason = Some(ProtocolStopReason::Aborted);
                    }
                    if self.mode == PrintOutputMode::JsonResult {
                        self.io.write_raw(&result.to_json_line());
                    } else if !interrupted {
                        if result.is_error() {
                            self.errors.write_line(&result.result);
                        } else {
                            self.io.write_raw(&format!("{}\n", result.result));
                        }
                    }
                    return Some(Ok(if interrupted { 1 } else { exit_code }));
                }
                IntegrationCommandOutcome::Prompt { text: prompt } => *text = prompt,
                IntegrationCommandOutcome::NotHandled => {}
            }
        }
        None
    }
}

/// Runs a panel command while also watching the print-mode interrupt token:
/// cancelling stops a `/flow run` between workflow nodes.
async fn run_panel_command(
    session: &dyn PrintSession,
    text: &str,
    interrupt: Option<&CancellationToken>,
) -> Option<Result<String, String>> {
    let cancel = interrupt.cloned().unwrap_or_default();
    // 绑定到局部变量：直接写 &session.agent_session() 时，select! 展开的 future
    // 会借用语句结束就释放的临时值（E0716）。
    let agent_session = session.agent_session();
    let command = Box::pin(panel_commands::execute_headless_with_cancel(
        &agent_session,
        text,
        &cancel,
    ));
    if is_flow_command_text(text) {
        // /flow 自己处理取消（等节点收尾、persist_failure）；外层 select 先赢会直接丢掉它。
        return command.await;
    }
    tokio::select! {
        output = command => output,
        () = cancel.cancelled() => Some(Err("已中断".to_string())),
    }
}

fn is_flow_command_text(text: &str) -> bool {
    let name = text.split_whitespace().next().unwrap_or("");
    matches!(name.strip_prefix('/'), Some("flow" | "workflow"))
}
