use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kiana_agent_core::agent_loop::{AgentEventSink, AgentLoopError, run_agent_loop};
use kiana_agent_core::budget::{BudgetConfig, BudgetController};
use kiana_agent_core::loop_guard::{LoopDetection, LoopGuard, LoopGuardConfig};
use kiana_agent_core::types::{AgentContext, AgentEvent, AgentLoopConfig, AgentMessage};
use kiana_ai::types::{
    AssistantContentBlock, Message, StopReason, UserContent, UserMessage, UserRole,
};

use super::filesystem::WorkspaceFiles;
use super::model::AttemptModel;
use super::verification::{TestTruth, VerificationError, VerificationWorkspace, reset_workspace};
use super::{
    AttemptResult, CommandOutput, NativeError, NativeRunner, TaskSpec, TrialResult, TrialStatus,
    build_prompt, native_tools, now_unix_ms, tail_preview, truncate_for_prompt,
};

impl NativeRunner {
    pub(super) async fn run_trial(
        &self,
        task: &TaskSpec,
        model: &AttemptModel,
        trial: u32,
    ) -> Result<(TrialResult, u64), NativeError> {
        let workspace = self.workspace_path(&task.id, trial);
        archive_workspace(&workspace)?;
        fs::create_dir_all(&workspace)?;
        let workspace = Arc::new(WorkspaceFiles::open(&workspace)?);
        let truth = reset_workspace(task, &workspace)?;
        let verification_root = VerificationWorkspace::create(
            workspace.root().parent().expect("workspace has a parent"),
        )?;
        let suite_source = self
            .options
            .suite_root
            .join(&self.options.suite)
            .canonicalize()?;
        let unreadable_paths = vec![suite_source, verification_root.path.clone()];

        let started = Instant::now();
        let max_attempts = self.options.max_attempts.unwrap_or(task.max_attempts);
        let timeout = task.timeout.min(self.options.command_timeout);
        let starting_calls = model.calls.load(Ordering::Relaxed);
        let mut attempts = Vec::new();
        let mut feedback = String::new();
        let mut status = TrialStatus::Failed;

        for attempt in 1..=max_attempts {
            if matches!(self.options.backend, super::ModelBackend::Mock) {
                let _ = self.admin.reset(&task.id);
            }
            let prompt = build_prompt(task, workspace.root(), &self.options.tools, &feedback);
            let (mut result, failure) = self
                .run_agent_attempt(
                    model,
                    workspace.clone(),
                    unreadable_paths.clone(),
                    &prompt,
                    timeout,
                )
                .await;
            result.attempt = attempt;
            if let Some(failure) = failure {
                status = failure.record(&mut result);
                attempts.push(result);
                break;
            }

            match self
                .grade(task, &truth, &workspace, &verification_root, timeout)
                .await
            {
                Ok(test) => {
                    status = if test.success() {
                        TrialStatus::Passed
                    } else {
                        feedback = failure_feedback(&test, workspace.root(), attempt, max_attempts);
                        TrialStatus::Failed
                    };
                    result.test = Some(test);
                }
                Err(failure) => status = failure.record(&mut result),
            }
            attempts.push(result);
            if status != TrialStatus::Failed {
                break;
            }
        }

        let duration_ms = started.elapsed().as_millis() as u64;
        let calls = model.calls.load(Ordering::Relaxed) - starting_calls;
        let result = TrialResult {
            task: task.id.clone(),
            trial,
            status,
            pass: status == TrialStatus::Passed,
            tokens: attempts.iter().map(|attempt| attempt.tokens).sum(),
            cost: attempts.iter().map(|attempt| attempt.cost).sum(),
            cost_unknown: attempts.iter().any(|attempt| attempt.cost_unknown),
            malformed: attempts.iter().map(|attempt| attempt.malformed).sum(),
            context_exhausted: attempts.iter().any(|attempt| attempt.context_exhausted),
            error: attempts.last().and_then(|attempt| attempt.error.clone()),
            attempts,
            duration_ms,
            workspace: workspace.root().display().to_string(),
        };
        Ok((result, calls))
    }

    async fn grade(
        &self,
        task: &TaskSpec,
        truth: &TestTruth,
        workspace: &WorkspaceFiles,
        verification_root: &VerificationWorkspace,
        timeout: Duration,
    ) -> Result<CommandOutput, AttemptFailure> {
        let verification = truth
            .stage(workspace, verification_root)
            .map_err(AttemptFailure::from)?;
        let result = self
            .command_runner
            .run_verification(&task.test_command, &verification.path, timeout)
            .await;
        truth.verify(&verification).map_err(AttemptFailure::from)?;
        result.map_err(|error| AttemptFailure::Infra(error.to_string()))
    }

    async fn run_agent_attempt(
        &self,
        model: &AttemptModel,
        workspace: Arc<WorkspaceFiles>,
        unreadable_paths: Vec<std::path::PathBuf>,
        prompt: &str,
        timeout: Duration,
    ) -> (AttemptResult, Option<AttemptFailure>) {
        let started = Instant::now();
        let mut attempt = AttemptResult {
            prompt_preview: tail_preview(prompt, 1200),
            ..AttemptResult::default()
        };
        let tools = native_tools(
            workspace,
            unreadable_paths,
            self.command_runner.clone(),
            timeout,
            &self.options.tools,
        );
        let context = AgentContext {
            messages: Vec::new(),
            tools: Some(tools),
        };
        let budget = Arc::new(Mutex::new(BudgetController::new(
            BudgetConfig::new()
                .with_max_turns(8)
                .with_max_wall_clock(timeout),
            &model.config,
        )));
        let guard = Arc::new(Mutex::new(LoopGuard::new(LoopGuardConfig {
            stop_on_detection: true,
            ..LoopGuardConfig::default()
        })));
        let mut config = AgentLoopConfig {
            model: model.config.clone(),
            budget: Some(budget.clone()),
            loop_guard: Some(guard.clone()),
            ..Default::default()
        };
        config.options.reasoning = model.thinking;
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink_events = events.clone();
        let emit: AgentEventSink = Arc::new(move |event| {
            sink_events
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .push(event);
            Box::pin(async {})
        });
        let result = run_agent_loop(
            vec![AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text(prompt.to_string()),
                timestamp: now_unix_ms(),
            }))],
            context,
            config,
            emit,
            None,
            Some(model.stream.clone()),
        )
        .await;
        let events = events.lock().unwrap_or_else(|error| error.into_inner());
        let stopped = guard
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .snapshot()
            .stopped;
        let failure = classify_result(&result, stopped.as_ref());
        summarize_events(&mut attempt, &events);
        attempt.cost_unknown = budget
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .cost_unknown();
        attempt.duration_ms = started.elapsed().as_millis() as u64;
        (attempt, failure)
    }
}

fn archive_workspace(workspace: &Path) -> io::Result<()> {
    match fs::symlink_metadata(workspace) {
        Ok(_) => {
            let parent = workspace.parent().expect("workspace has a parent");
            let archived = parent.join(format!("previous-{}", uuid::Uuid::new_v4()));
            fs::rename(workspace, archived)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(())
}

enum AttemptFailure {
    ContextExhausted,
    Loop(String),
    Failed(String),
    Infra(String),
    Tampered(String),
}

impl AttemptFailure {
    fn record(self, attempt: &mut AttemptResult) -> TrialStatus {
        let (status, message) = match self {
            Self::ContextExhausted => {
                attempt.context_exhausted = true;
                (TrialStatus::Failed, "context exhausted".to_string())
            }
            Self::Loop(message) => (
                TrialStatus::LoopDetected,
                format!("loop detected: {message}"),
            ),
            Self::Failed(message) => (TrialStatus::Failed, message),
            Self::Infra(message) => (TrialStatus::InfraError, message),
            Self::Tampered(message) => (TrialStatus::Tampered, message),
        };
        attempt.error = Some(message);
        status
    }
}

impl From<VerificationError> for AttemptFailure {
    fn from(error: VerificationError) -> Self {
        match error {
            VerificationError::Tampered(message) => Self::Tampered(message),
            VerificationError::Io(error) => Self::Infra(error.to_string()),
        }
    }
}

fn classify_result(
    result: &Result<Vec<AgentMessage>, AgentLoopError>,
    stopped: Option<&LoopDetection>,
) -> Option<AttemptFailure> {
    if let Some(stopped) = stopped {
        return Some(AttemptFailure::Loop(stopped.message.clone()));
    }
    let messages = match result {
        Ok(messages) => messages,
        Err(error @ AgentLoopError::LoopDetected(_)) => {
            return Some(AttemptFailure::Loop(error.to_string()));
        }
        Err(error) => return Some(classify_error_message(error.to_string())),
    };
    let assistant = messages.iter().rev().find_map(|message| match message {
        AgentMessage::Standard(Message::Assistant(message)) => Some(message),
        _ => None,
    })?;
    if assistant.raw_stop_reason.as_deref() == Some("loopDetected") {
        return Some(AttemptFailure::Loop(
            assistant
                .error_message
                .clone()
                .unwrap_or_else(|| "LoopGuard hard stop".to_string()),
        ));
    }
    match assistant.stop_reason {
        StopReason::Error | StopReason::Aborted => Some(classify_error_message(
            assistant
                .error_message
                .clone()
                .unwrap_or_else(|| "provider request failed".to_string()),
        )),
        StopReason::TurnCapped
        | StopReason::CostCapped
        | StopReason::TokenCapped
        | StopReason::TimeCapped => Some(AttemptFailure::Failed(format!(
            "agent budget exhausted ({:?})",
            assistant.stop_reason
        ))),
        _ => None,
    }
}

fn classify_error_message(message: String) -> AttemptFailure {
    if is_context_error_text(&message) {
        AttemptFailure::ContextExhausted
    } else {
        AttemptFailure::Infra(message)
    }
}

fn summarize_events(attempt: &mut AttemptResult, events: &[AgentEvent]) {
    for event in events {
        if let AgentEvent::ToolExecutionStart { tool_name, .. } = event {
            attempt.tools.push(tool_name.clone());
        }
        let AgentEvent::MessageEnd {
            message: AgentMessage::Standard(Message::Assistant(message)),
        } = event
        else {
            continue;
        };
        attempt.assistant_turns += 1;
        attempt.tokens += if message.usage.total_tokens > 0 {
            message.usage.total_tokens
        } else {
            message.usage.input
                + message.usage.output
                + message.usage.cache_read
                + message.usage.cache_write
        };
        attempt.cost += message.usage.cost.total;
        attempt.malformed += u32::from(message.stop_reason == StopReason::Pending
            || message.content.iter().any(|block| {
                matches!(block, AssistantContentBlock::ToolCall(call) if call.arguments_error.is_some())
            }));
        attempt.context_exhausted |= message
            .error_message
            .as_deref()
            .is_some_and(is_context_error_text);
    }
}

fn is_context_error_text(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    (lower.contains("context") || lower.contains("prompt"))
        && (lower.contains("exceed")
            || lower.contains("overflow")
            || lower.contains("too long")
            || lower.contains("maximum")
            || lower.contains("limit"))
}

fn failure_feedback(
    test: &CommandOutput,
    workspace: &Path,
    attempt: u32,
    max_attempts: u32,
) -> String {
    format!(
        "Test failed (attempt {attempt}/{max_attempts}).\n\
         Exit code: {:?}\n\
         STDOUT:\n{}\n\
         STDERR:\n{}\n\n\
         Fix the solution and try again. The workspace is at `{}`.",
        test.exit_code,
        truncate_for_prompt(test.stdout.trim()),
        truncate_for_prompt(test.stderr.trim()),
        workspace.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_ai::types::AssistantMessage;

    #[test]
    fn normal_loop_completion_with_raw_hard_stop_is_scored_as_loop_detection() {
        let result = Ok(vec![AgentMessage::Standard(Message::Assistant(
            AssistantMessage {
                stop_reason: StopReason::Stop,
                raw_stop_reason: Some("loopDetected".to_string()),
                ..AssistantMessage::default()
            },
        ))]);
        let failure = classify_result(&result, None).expect("hard stop");
        let mut attempt = AttemptResult::default();
        assert_eq!(failure.record(&mut attempt), TrialStatus::LoopDetected);
        assert_eq!(
            attempt.error.as_deref(),
            Some("loop detected: LoopGuard hard stop")
        );
    }
}
