//! Fleet execution through the native Kiana subagent loop.

mod tools;

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use futures::future::LocalBoxFuture;
use kiana_agent_core::agent::WeakAgent;
use kiana_agent_core::types::{AgentEvent, AgentMessage, StreamFn};
use kiana_ai::models::thinking::clamp_thinking_level;
use kiana_ai::types::{
    Message, Model, ModelThinkingLevel, StopReason, UserContent, UserMessage, UserRole,
};
use kiana_ext_api::system_prompt::BuildSystemPromptOptions;
use kiana_resources::system_prompt::{OutputLanguage, PromptMode, build_delegated_system_prompt};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::agent_definition::{AgentDefinition, AgentDefinitionSource, AgentModel};
use crate::agent_session::AgentSession;
use crate::subagent::{
    IsolationMode, SubagentRunOptions, SubagentRunOutcome, SubagentRuntime, SubagentRuntimeOptions,
    SubagentTerminal, ToolSelection, run_subagent,
};

use super::registry::{RoleHarness, RoleRegistry};
use super::{
    AgentConfiguration, AgentId, ExecCell, Fleet, FleetAuthority, FleetContext, FleetError,
    FleetExecutor, FleetMessage, FleetProgress, FleetRead, FleetReceipt, MessageKind,
};

/// Runs Kiana roles with an AgentSession's provider, tools, permission rules, and lifecycle hooks.
pub struct SessionFleetExecutor {
    session: AgentSession,
    stream: StreamFn,
    paused: RefCell<BTreeMap<AgentId, History>>,
}

#[derive(Default)]
struct History {
    messages: Vec<AgentMessage>,
    turns: u32,
    pending: VecDeque<FleetMessage>,
}

#[derive(Clone, Default)]
struct Observation {
    current_tool: Option<String>,
    latest_exec: Option<ExecCell>,
    ready: bool,
    turns: u32,
    tokens: u64,
    cost: f64,
}

impl AgentSession {
    /// Construct the native fleet for this session with the caller's authorized ceiling.
    pub fn fleet(&self, authority: FleetAuthority) -> Fleet {
        let cwd = self.subagent_parent_context().cwd;
        let settings = self.settings_manager();
        let registry = RoleRegistry::for_workspace(&cwd, true).with_session_trust(settings);
        let executor = std::rc::Rc::new(SessionFleetExecutor::new(self.clone()));
        Fleet::new(registry, cwd, authority, executor)
    }
}

impl SessionFleetExecutor {
    /// Binds native Fleet execution to an originating session and its services.
    pub fn new(session: AgentSession) -> Self {
        let models = session.model_runtime().clone();
        let stream: StreamFn = Arc::new(move |model, context, options| {
            let stream = models.stream_simple(
                &model,
                context.as_context(),
                options.unwrap_or_default().into(),
            );
            Box::pin(async move { Ok(stream) })
        });
        Self::with_stream(session, stream)
    }

    /// Host-provided Kiana model transport, such as a locally configured test provider.
    pub fn with_stream(session: AgentSession, stream: StreamFn) -> Self {
        Self {
            session,
            stream,
            paused: RefCell::new(BTreeMap::new()),
        }
    }

    async fn run_agent(&self, context: FleetContext) -> Result<FleetRead, FleetError> {
        let mut history = self
            .paused
            .borrow_mut()
            .remove(&context.agent_id())
            .unwrap_or_default();
        let cancel = context.cancel_token();
        let mut prompt = initial_prompt(&context, !history.messages.is_empty())?;
        loop {
            let (revision, configuration) = (context.revision(), context.configuration());
            let (runtime, model, thinking) =
                self.prepare(&context, &configuration, &history).await?;
            self.session.record_worker_link(&runtime.transcript_link());
            let attempt_cancel = cancel.child_token();
            let (live, mut observation) = observe(&runtime);
            let transport = self
                .session
                .attested_fleet_stream(self.stream.clone(), runtime.parent().archive.clone());
            let stream = budgeted_stream(transport, &runtime, &context, &configuration);
            let running = run_subagent(
                runtime,
                SubagentRunOptions {
                    model,
                    thinking_level: thinking.as_reasoning(),
                    stream_fn: Some(stream),
                    prompt,
                    cancel: Some(attempt_cancel.clone()),
                    session_id: Some(context.agent_id().to_string()),
                },
            );
            tokio::pin!(running);
            let (mut outcome, latest) = drive(
                &context,
                &mut running,
                &mut observation,
                &live,
                &attempt_cancel,
                revision,
                thinking,
                &mut history.pending,
            )
            .await?;
            history.messages = std::mem::take(&mut outcome.messages);
            history.turns = history.turns.saturating_add(latest.turns);
            if cancel.is_cancelled() && context.is_pausing() {
                self.paused.borrow_mut().insert(context.agent_id(), history);
                return Ok(read_outcome(&outcome, latest.latest_exec, &context).await);
            }
            if !cancel.is_cancelled() && context.revision() != revision {
                prompt = "Continue the assigned task using the revised configuration. Check any interrupted tool work before retrying it.".into();
                continue;
            }
            let read = read_outcome(&outcome, latest.latest_exec, &context).await;
            let terminal = outcome.terminal;
            context.note_stop(terminal.stop_reason);
            if terminal.terminal == SubagentTerminal::Completed || cancel.is_cancelled() {
                return Ok(read);
            }
            let error = terminal
                .error
                .unwrap_or_else(|| terminal.terminal.as_str().into());
            let _ = context.report(FleetProgress {
                read: Some(read),
                ..Default::default()
            });
            return Err(FleetError::Executor(error));
        }
    }

    async fn prepare(
        &self,
        context: &FleetContext,
        configuration: &AgentConfiguration,
        history: &History,
    ) -> Result<(Arc<SubagentRuntime>, Model, ModelThinkingLevel), FleetError> {
        if configuration.harness != RoleHarness::Kiana {
            return Err(FleetError::Executor(
                "ACP roles require a host-provided fleet executor".into(),
            ));
        }
        let requested = if configuration.thinking == "ultra" {
            ModelThinkingLevel::Max
        } else {
            ModelThinkingLevel::deserialize(Value::String(configuration.thinking.clone())).map_err(
                |_| {
                    FleetError::Executor(format!(
                        "native model transport does not expose {:?} thinking",
                        configuration.thinking
                    ))
                },
            )?
        };
        let mut parent = self.session.subagent_parent_context();
        let source_root =
            crate::subagent::repository_root(&parent.cwd).unwrap_or_else(|_| parent.cwd.clone());
        parent.cwd = std::fs::canonicalize(context.cwd())?;
        let root = context.worktree().unwrap_or_else(|| source_root.clone());
        let root = std::fs::canonicalize(root)?;
        parent.thinking_level = Some(requested);
        if let Some(policy) = &mut parent.permission_policy {
            crate::subagent::runtime::bind_permission_root(policy, &source_root, &root);
        }
        parent.tools = tools::scoped_pool(
            &parent,
            &source_root,
            &root,
            &self.session.execution_policy(),
            configuration,
        )
        .await;
        // Fleet tools already carry a narrower execution boundary and write scope.
        parent.sandbox_snapshot = None;
        let definition = definition(
            configuration,
            history.turns,
            parent.tools.names(),
            parent.project_context.take(),
            parent
                .output_language
                .as_deref()
                .map(OutputLanguage::from)
                .unwrap_or_default()
                .system_rule(),
        )?;
        let model = self
            .session
            .resolve_subagent_model(&definition)
            .map_err(executor_error)?;
        context.note_model(&model);
        let thinking = clamp_thinking_level(&model, requested);
        parent.thinking_level = Some(thinking);
        let options = SubagentRuntimeOptions {
            session_id: Some(context.agent_id().to_string()),
            // Fleet owns the workspace and transfers it directly during handoff.
            isolation: Some(IsolationMode::Shared),
            token_budget: configuration
                .max_tokens
                .map(|limit| limit.saturating_sub(context.usage().0)),
            ..Default::default()
        };
        let runtime =
            SubagentRuntime::prepare(definition, parent, options).map_err(executor_error)?;
        for message in &history.messages {
            if message
                .as_assistant()
                .is_none_or(|assistant| assistant.stop_reason != StopReason::Aborted)
            {
                runtime
                    .append_message(message.clone())
                    .map_err(executor_error)?;
            }
        }
        Ok((Arc::new(runtime), model, thinking))
    }
}

impl FleetExecutor for SessionFleetExecutor {
    fn run(&self, context: FleetContext) -> LocalBoxFuture<'_, Result<FleetRead, FleetError>> {
        Box::pin(self.run_agent(context))
    }

    fn drains_on_cancel(&self) -> bool {
        true
    }
}

fn definition(
    configuration: &AgentConfiguration,
    used_turns: u32,
    tools: Vec<String>,
    project_context: Option<String>,
    output_language_rule: String,
) -> Result<AgentDefinition, FleetError> {
    let max_turns = configuration
        .max_turns
        .map(|limit| limit.saturating_sub(used_turns));
    if max_turns == Some(0) {
        return Err(FleetError::Executor(
            "fleet agent exhausted its turn limit".into(),
        ));
    }
    let mut sections =
        indexmap::IndexMap::from([("role_template".into(), configuration.instructions.clone())]);
    if let Some(charter) = &configuration.charter_prompt {
        sections.insert("role_charter".into(), charter.clone());
    }
    if !configuration.additional_constraints.is_empty() {
        sections.insert(
            "addendum".into(),
            configuration.additional_constraints.join("\n\n"),
        );
    }
    if let Some(project_context) = project_context {
        sections.insert("project_context".into(), project_context);
    }
    sections.insert("output_language".into(), output_language_rule);
    let mode = PromptMode::for_role(&configuration.role);
    let prompt = build_delegated_system_prompt(
        mode,
        &BuildSystemPromptOptions {
            selected_tools: Some(tools.clone()),
            sections: Some(sections),
            ..Default::default()
        },
    )
    .map_err(executor_error)?;
    Ok(AgentDefinition {
        name: configuration.role.clone(),
        id: Some(configuration.role.clone()),
        revision: None,
        kind: None,
        capabilities: Vec::new(),
        schema_version: None,
        description: configuration.role.clone(),
        prompt: prompt.content,
        tools: Some(ToolSelection::from_items(tools)),
        disallowed_tools: Vec::new(),
        model: AgentModel::parse(&configuration.model),
        effort: None,
        permission_mode: Some(configuration.permission_mode),
        mcp_servers: Vec::new(),
        hooks: None,
        skills: configuration.skills.clone(),
        max_turns,
        memory: None,
        background: false,
        isolation: IsolationMode::Shared,
        initial_prompt: None,
        omit_claude_md: false,
        stages: None,
        source: AgentDefinitionSource::Flag,
        file_path: None,
    })
}

fn initial_prompt(context: &FleetContext, resuming: bool) -> Result<String, FleetError> {
    let mut task = context.task();
    if resuming {
        task.push_str("\n\nResume from the existing transcript and confirm the current state of interrupted work.");
    } else if let Some(handoff) = context.handoff() {
        let handoff = serde_json::to_value(handoff).map_err(executor_error)?;
        task.push_str("\n\nHandoff evidence from the preceding agent:\n");
        task.push_str(&kiana_json::stringify_native(&handoff));
    }
    Ok(task)
}

fn budgeted_stream(
    inner: StreamFn,
    runtime: &Arc<SubagentRuntime>,
    context: &FleetContext,
    configuration: &AgentConfiguration,
) -> StreamFn {
    let (previous_tokens, previous_cost) = context.usage();
    let max_cost = configuration.max_budget_usd;
    let max_tokens = configuration.max_tokens;
    let runtime = Arc::downgrade(runtime);
    Arc::new(move |model, context, options| {
        let exhausted = runtime.upgrade().is_some_and(|runtime| {
            let usage = runtime.usage_snapshot();
            max_cost.is_some_and(|max| previous_cost + usage.cost >= max)
                || max_tokens
                    .is_some_and(|max| previous_tokens.saturating_add(usage.total_tokens) >= max)
        });
        if exhausted {
            Box::pin(async {
                Err(kiana_ai::AiError::new(
                    kiana_ai::AiErrorKind::Other,
                    "fleet agent budget exhausted",
                ))
            })
        } else {
            inner(model, context, options)
        }
    })
}

fn observe(
    runtime: &SubagentRuntime,
) -> (Arc<Mutex<Option<WeakAgent>>>, watch::Receiver<Observation>) {
    let (sender, receiver) = watch::channel(Observation::default());
    let live = Arc::new(Mutex::new(None));
    let slot = live.clone();
    runtime.set_on_agent_ready(Arc::new(move |weak| {
        if let Some(agent) = weak.upgrade() {
            let events = sender.clone();
            agent.subscribe(Arc::new(move |event, _cancel| {
                events.send_modify(|snapshot| record_event(snapshot, event));
                Box::pin(async {})
            }));
            *slot.lock().unwrap_or_else(|error| error.into_inner()) = Some(weak);
            sender.send_modify(|snapshot| snapshot.ready = true);
        }
    }));
    (live, receiver)
}

fn record_event(observation: &mut Observation, event: AgentEvent) {
    match event {
        AgentEvent::TurnStart => observation.turns = observation.turns.saturating_add(1),
        AgentEvent::TurnEnd { message, .. } => {
            if let Some(assistant) = message.as_assistant() {
                let mut usage = crate::subagent::SubagentUsage::default();
                usage.add_usage(&assistant.usage);
                observation.tokens = observation.tokens.saturating_add(usage.total_tokens);
                observation.cost += usage.cost;
            }
        }
        AgentEvent::ToolExecutionStart { tool_name, .. } => {
            observation.current_tool = Some(tool_name)
        }
        AgentEvent::ToolExecutionEnd {
            tool_name,
            result,
            is_error,
            ..
        } => {
            observation.current_tool = None;
            let exit_code = result
                .pointer("/details/exitCode")
                .and_then(Value::as_i64)
                .and_then(|code| i32::try_from(code).ok());
            observation.latest_exec = Some(ExecCell {
                tool: tool_name,
                summary: if is_error {
                    "Tool reported an error"
                } else {
                    "Tool finished"
                }
                .into(),
                exit_code,
            });
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
async fn drive(
    context: &FleetContext,
    running: &mut std::pin::Pin<
        &mut impl Future<Output = Result<SubagentRunOutcome, crate::subagent::SubagentError>>,
    >,
    observations: &mut watch::Receiver<Observation>,
    live: &Mutex<Option<WeakAgent>>,
    cancel: &CancellationToken,
    revision: u64,
    thinking: ModelThinkingLevel,
    pending: &mut VecDeque<FleetMessage>,
) -> Result<(SubagentRunOutcome, Observation), FleetError> {
    let thinking = serde_json::to_value(thinking).map_err(executor_error)?;
    let thinking = thinking.as_str().map(str::to_owned);
    let mut reported = Observation::default();
    let mut messages_open = true;
    let mut observations_open = true;
    let outcome = loop {
        tokio::select! {
            biased;
            () = context.revision_changed(revision) => {
                cancel.cancel();
                break running.await.map_err(executor_error)?;
            }
            outcome = &mut *running => break outcome.map_err(executor_error)?,
            changed = observations.changed(), if observations_open => {
                if changed.is_err() {
                    observations_open = false;
                    continue;
                }
                let snapshot = observations.borrow_and_update().clone();
                if snapshot.ready {
                    deliver(live, pending);
                }
                report(context, &snapshot, &reported, thinking.clone())?;
                reported = snapshot;
            }
            message = context.next_message(), if messages_open => {
                if let Some(message) = message {
                    pending.push_back(message);
                    deliver(live, pending);
                } else {
                    messages_open = false;
                }
            }
        }
    };
    let mut latest = observations.borrow().clone();
    latest.current_tool = None;
    report(context, &latest, &reported, thinking)?;
    Ok((outcome, latest))
}

fn report(
    context: &FleetContext,
    latest: &Observation,
    previous: &Observation,
    thinking: Option<String>,
) -> Result<(), FleetError> {
    context.report(FleetProgress {
        current_tool: latest.current_tool.clone(),
        effective_thinking: thinking,
        added_tokens: latest.tokens.saturating_sub(previous.tokens),
        added_cost_usd: (latest.cost - previous.cost).max(0.0),
        read: latest.latest_exec.clone().map(|latest_exec| FleetRead {
            latest_exec: Some(latest_exec),
            ..Default::default()
        }),
        ..Default::default()
    })
}

fn deliver(live: &Mutex<Option<WeakAgent>>, pending: &mut VecDeque<FleetMessage>) {
    let agent = live
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
        .and_then(WeakAgent::upgrade);
    let Some(agent) = agent else { return };
    for message in pending.drain(..) {
        let mut text = message.text;
        for anchor in message.anchors {
            text.push_str(&format!("\n- {}:{}", anchor.path, anchor.line));
        }
        let input = AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(text),
            timestamp: i64::try_from(crate::approval_broker::now_ms()).unwrap_or(i64::MAX),
        }));
        match message.kind {
            MessageKind::Send => agent.follow_up(input),
            MessageKind::Steer => agent.steer(input),
        }
    }
}

async fn read_outcome(
    outcome: &SubagentRunOutcome,
    latest_exec: Option<ExecCell>,
    context: &FleetContext,
) -> FleetRead {
    let text = outcome
        .terminal
        .result
        .as_ref()
        .or(outcome.terminal.error.as_ref());
    let encoded = outcome
        .output
        .clone()
        .or_else(|| text.and_then(|text| kiana_json::parse_native(text).ok()));
    let mut receipt = encoded
        .clone()
        .and_then(|value| FleetReceipt::deserialize(value).ok())
        .unwrap_or_else(|| FleetReceipt {
            conclusion: text
                .map(|text| text.chars().take(2048).collect())
                .unwrap_or_else(|| outcome.terminal.terminal.as_str().into()),
            ..Default::default()
        });
    receipt.evidence_refs.extend(
        outcome
            .receipts
            .iter()
            .map(|receipt| format!("tool:{}:{}", receipt.tool, receipt.tool_call_id)),
    );
    let thinking_card = encoded
        .as_ref()
        .and_then(|value| value.get("thinking_card"))
        .and_then(Value::as_str)
        .map(|text| text.chars().take(512).collect());
    FleetRead {
        receipt: Some(receipt),
        latest_exec,
        thinking_card,
        diff_summary: worktree_summary(context).await,
        output: outcome
            .output
            .clone()
            .or(encoded)
            .or_else(|| outcome.terminal.result.clone().map(Value::String)),
    }
}

async fn worktree_summary(context: &FleetContext) -> Option<String> {
    let mut git = tokio::process::Command::new("git");
    git.args([
        "--no-optional-locks",
        "status",
        "--porcelain=v1",
        "--untracked-files=normal",
    ])
    .current_dir(context.worktree()?)
    .kill_on_drop(true);
    let output = tokio::time::timeout(std::time::Duration::from_secs(1), git.output())
        .await
        .ok()?
        .ok()?;
    output.status.success().then(|| {
        String::from_utf8_lossy(&output.stdout)
            .chars()
            .take(4096)
            .collect()
    })
}

fn executor_error(error: impl std::fmt::Display) -> FleetError {
    FleetError::Executor(error.to_string())
}
