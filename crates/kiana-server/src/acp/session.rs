//! Tracks ACP sessions, request dispatch, and outstanding turns.

use std::{
    collections::{HashSet, VecDeque},
    future::Future,
    path::PathBuf,
    sync::Arc,
};

use agent_client_protocol::{Client, ConnectionTo, Error, Responder, Result, UntypedMessage};
use agent_client_protocol_schema::v1::{Error as SchemaError, SessionId};
use futures::{StreamExt, stream::FuturesUnordered};
use indexmap::IndexMap;
use kiana_ext_api::types::ExtensionMode;
use kiana_session::agent_session::{AgentSession, ExtensionBindings};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{
    projection::{Publisher, message_id},
    turn::run_turn,
    wire::{
        self, ListSessions, Prompt, SessionSetup, SessionTarget, Turn, Version, invalid, parse,
    },
};

pub(super) enum Command {
    Request(Box<IncomingRequest>),
    Cancel(SessionId),
}

pub(super) struct IncomingRequest {
    pub message: UntypedMessage,
    pub response: Responder,
    pub connection: ConnectionTo<Client>,
}

const MAX_INSERTED_TURNS: usize = 4096;

struct Session {
    agent: AgentSession,
    cwd: PathBuf,
    publisher: Arc<Publisher>,
    attached: bool,
    active_turn: Option<CancellationToken>,
    waiting: VecDeque<WaitingTurn>,
    closing: Vec<Responder>,
    inserted: IndexMap<String, InsertedTurn>,
}

struct InsertedTurn {
    message_id: String,
    digest: [u8; 32],
}

struct WaitingTurn {
    turn: Turn,
    responses: Vec<Responder>,
}

impl WaitingTurn {
    fn reject(self) -> Result<()> {
        for response in self.responses {
            response.respond_with_error(Error::request_cancelled())?;
        }
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.agent.request_abort();
        self.agent.set_external_permission_handler(None);
        self.agent.dispose();
    }
}

impl Session {
    fn cancel(&mut self) -> Result<()> {
        if let Some(cancel) = &self.active_turn {
            cancel.cancel();
        } else {
            self.agent.request_abort();
        }
        for waiting in self.waiting.drain(..) {
            waiting.reject()?;
        }
        Ok(())
    }

    fn submit(&mut self, turn: Turn, response: Responder, jobs: &Jobs) -> Result<()> {
        if !self.attached {
            return response.respond_with_error(
                SchemaError::session_not_found(self.publisher.id.clone()).into(),
            );
        }
        if self.publisher.version == Version::V1 && self.active_turn.is_some() {
            return response.respond_with_error(invalid("a prompt is already active"));
        }
        if let Some(key) = &turn.idempotency_key {
            if let Some(inserted) = self.inserted.get(key) {
                if inserted.digest != turn.digest {
                    return response.respond_with_error(invalid(
                        "idempotencyKey was used with a different prompt",
                    ));
                }
                return response.respond(json!({"messageId": inserted.message_id}));
            }
            if let Some(waiting) = self
                .waiting
                .iter_mut()
                .find(|waiting| waiting.turn.idempotency_key.as_ref() == Some(key))
            {
                if waiting.turn.digest != turn.digest {
                    return response.respond_with_error(invalid(
                        "idempotencyKey was used with a different prompt",
                    ));
                }
                if waiting.responses.len() >= 64 {
                    return response.respond_with_error(
                        Error::request_cancelled().data("prompt retry queue full"),
                    );
                }
                waiting.responses.push(response);
                return Ok(());
            }
        }
        if self.waiting.len() >= 64 {
            return response
                .respond_with_error(Error::request_cancelled().data("session prompt queue full"));
        }
        self.waiting.push_back(WaitingTurn {
            turn,
            responses: vec![response],
        });
        self.start_next(jobs)
    }

    fn start_next(&mut self, jobs: &Jobs) -> Result<()> {
        if self.active_turn.is_some() || !self.attached {
            return Ok(());
        }
        while let Some(waiting) = self.waiting.pop_front() {
            if waiting
                .responses
                .iter()
                .any(|response| response.cancellation().is_cancelled())
            {
                waiting.reject()?;
                continue;
            }
            let WaitingTurn {
                mut turn,
                responses,
            } = waiting;
            let response = if self.publisher.version == Version::V2 {
                let id = message_id();
                for response in responses {
                    response.respond(json!({"messageId": id}))?;
                }
                if let Some(key) = turn.idempotency_key.take() {
                    if self.inserted.len() == MAX_INSERTED_TURNS {
                        self.inserted.shift_remove_index(0);
                    }
                    self.inserted.insert(
                        key,
                        InsertedTurn {
                            message_id: id.clone(),
                            digest: turn.digest,
                        },
                    );
                }
                self.publisher.record(json!({
                    "sessionUpdate": "user_message", "messageId": id, "content": turn.content,
                }))?;
                None
            } else {
                responses.into_iter().next()
            };
            self.publisher.state("running", None)?;
            let cancel = CancellationToken::new();
            self.active_turn = Some(cancel.clone());
            let agent = self.agent.clone();
            let publisher = self.publisher.clone();
            let session_id = publisher.id.clone();
            jobs.push(Box::pin(async move {
                let wire_result = run_turn(agent, publisher, turn, cancel, response).await;
                Finished::Turn {
                    session_id,
                    wire_result,
                }
            }));
            break;
        }
        Ok(())
    }

    fn replay(&self) -> Result<()> {
        let history = crate::lock_unpoisoned(&self.publisher.history);
        let mut messages = HashSet::new();
        for update in history.replay_updates()? {
            if update["sessionUpdate"] == "agent_message_chunk"
                && let Some(id) = update["messageId"].as_str()
                && messages.insert(id)
            {
                self.publisher.update(json!({
                    "sessionUpdate": "agent_message", "messageId": id, "content": []
                }))?;
            }
            self.publisher.update(update.clone())?;
        }
        self.publisher
            .update(json!({"sessionUpdate": "replay_complete"}))
    }

    fn resume(&mut self, setup: SessionSetup) -> Result<Value> {
        if self.cwd != setup.cwd || self.active_turn.is_some() {
            return Err(invalid(
                "session working directory does not match or work is active",
            ));
        }
        if let Some(cursor) = setup.replay_from {
            if cursor["type"] != "start" {
                return Err(invalid("unsupported replay cursor"));
            }
            self.replay()?;
        }
        self.attached = true;
        self.publisher.state("idle", None)?;
        Ok(json!({}))
    }
}

struct CreatedSession {
    cwd: PathBuf,
    agent: std::result::Result<AgentSession, String>,
    version: Version,
    connection: ConnectionTo<Client>,
    response: Responder,
}

enum Finished {
    New(Box<CreatedSession>),
    Turn {
        session_id: SessionId,
        wire_result: Result<()>,
    },
}

type Jobs = FuturesUnordered<futures::future::LocalBoxFuture<'static, Finished>>;

#[derive(Default)]
struct Sessions {
    version: Option<Version>,
    sessions: IndexMap<SessionId, Session>,
}

pub(super) async fn run<F, Fut>(
    mut commands: mpsc::Receiver<Command>,
    create_session: &F,
) -> Result<()>
where
    F: Fn(PathBuf) -> Fut,
    Fut: Future<Output = std::result::Result<AgentSession, String>> + 'static,
{
    let mut state = Sessions::default();
    let mut jobs = Jobs::new();
    loop {
        let result = tokio::select! {
            command = commands.recv() => {
                let Some(command) = command else { break };
                state.command(command, &jobs, create_session)
            }
            finished = jobs.next(), if !jobs.is_empty() => {
                state.finish(finished.expect("jobs was nonempty"), &jobs)
            }
        };
        result?;
    }
    Ok(())
}

impl Sessions {
    fn command<F, Fut>(&mut self, command: Command, jobs: &Jobs, create_session: &F) -> Result<()>
    where
        F: Fn(PathBuf) -> Fut,
        Fut: Future<Output = std::result::Result<AgentSession, String>> + 'static,
    {
        let Command::Request(request) = command else {
            if let Command::Cancel(id) = command
                && let Some(session) = self.sessions.get_mut(&id)
            {
                session.cancel()?;
            }
            return Ok(());
        };
        let IncomingRequest {
            message,
            response,
            connection,
        } = *request;
        let (method, params) = message.into_parts();
        if method == "initialize" {
            let result = if self.version.is_some() {
                Err(Error::invalid_request().data("ACP connection is already initialized"))
            } else {
                wire::initialize(params).map(|(version, value)| {
                    self.version = Some(version);
                    value
                })
            };
            return response.respond_with_result(result);
        }
        let Some(version) = self.version else {
            return response
                .respond_with_error(Error::invalid_request().data("initialize is required"));
        };
        match method.as_str() {
            "session/new" => {
                let cwd = match parse::<SessionSetup>(params).and_then(|setup| {
                    setup.validate()?;
                    Ok(setup.cwd)
                }) {
                    Ok(cwd) => cwd,
                    Err(error) => return response.respond_with_error(error),
                };
                let future = create_session(cwd.clone());
                jobs.push(Box::pin(async move {
                    let agent = future.await;
                    if let Ok(agent) = &agent
                        && !response.cancellation().is_cancelled()
                    {
                        agent
                            .bind_extensions(ExtensionBindings {
                                mode: Some(ExtensionMode::Rpc),
                                ..Default::default()
                            })
                            .await;
                    }
                    Finished::New(Box::new(CreatedSession {
                        cwd,
                        agent,
                        version,
                        connection,
                        response,
                    }))
                }));
                Ok(())
            }
            "session/prompt" => match self.prepare_prompt(params, version) {
                Ok((session, turn)) => session.submit(turn, response, jobs),
                Err(error) => response.respond_with_error(error),
            },
            "session/list" if version == Version::V2 => {
                response.respond_with_result(self.list(params))
            }
            "session/resume" if version == Version::V2 => {
                response.respond_with_result(self.resume(params))
            }
            "session/close" if version == Version::V2 => self.close(params, response),
            _ => response.respond_with_error(Error::method_not_found()),
        }
    }

    fn list(&self, params: Value) -> Result<Value> {
        let request = parse::<ListSessions>(params)?;
        if request.cursor.is_some() || request.cwd.as_ref().is_some_and(|cwd| !cwd.is_absolute()) {
            return Err(invalid("invalid session/list cursor or working directory"));
        }
        let sessions: Vec<_> = self
            .sessions
            .iter()
            .rev()
            .filter(|(_, session)| request.cwd.as_ref().is_none_or(|cwd| cwd == &session.cwd))
            .map(|(id, session)| json!({"sessionId": id, "cwd": session.cwd}))
            .collect();
        Ok(json!({"sessions": sessions}))
    }

    fn resume(&mut self, params: Value) -> Result<Value> {
        let setup = parse::<SessionSetup>(params)?;
        setup.validate()?;
        let id = setup
            .session_id
            .as_ref()
            .ok_or_else(|| invalid("missing sessionId"))?;
        self.session(id)?.resume(setup)
    }

    fn close(&mut self, params: Value, response: Responder) -> Result<()> {
        let target = match parse::<SessionTarget>(params) {
            Ok(target) => target,
            Err(error) => return response.respond_with_error(error),
        };
        let Some(session) = self.sessions.get_mut(&target.session_id) else {
            return response.respond(json!({}));
        };
        session.attached = false;
        session.cancel()?;
        if session.active_turn.is_some() {
            session.closing.push(response);
            Ok(())
        } else {
            response.respond(json!({}))
        }
    }

    fn session(&mut self, id: &SessionId) -> Result<&mut Session> {
        self.sessions
            .get_mut(id)
            .ok_or_else(|| SchemaError::session_not_found(id.clone()).into())
    }

    fn prepare_prompt(&mut self, params: Value, version: Version) -> Result<(&mut Session, Turn)> {
        let request = parse::<Prompt>(params)?;
        let id = request.session_id.clone();
        let turn = request.into_turn(version)?;
        Ok((self.session(&id)?, turn))
    }

    fn finish(&mut self, finished: Finished, jobs: &Jobs) -> Result<()> {
        match finished {
            Finished::New(created) => {
                let CreatedSession {
                    cwd,
                    agent,
                    version,
                    connection,
                    response,
                } = *created;
                let agent = match agent {
                    Ok(agent) => agent,
                    Err(error) => {
                        return response.respond_with_error(Error::internal_error().data(error));
                    }
                };
                if response.cancellation().is_cancelled() {
                    agent.dispose();
                    return response.respond_with_error(Error::request_cancelled());
                }
                let id = SessionId::new(agent.session_id());
                let publisher = Arc::new(Publisher {
                    version,
                    id: id.clone(),
                    connection,
                    history: Default::default(),
                    cwd: cwd.clone(),
                });
                agent.set_external_permission_handler(Some(publisher.clone()));
                self.sessions.insert(
                    id.clone(),
                    Session {
                        agent,
                        cwd,
                        publisher: publisher.clone(),
                        attached: true,
                        active_turn: None,
                        waiting: VecDeque::new(),
                        closing: Vec::new(),
                        inserted: IndexMap::new(),
                    },
                );
                response.respond(json!({"sessionId": id}))?;
                publisher.state("idle", None)
            }
            Finished::Turn {
                session_id,
                wire_result,
            } => {
                wire_result?;
                let session = self.session(&session_id)?;
                session.active_turn = None;
                for response in session.closing.drain(..) {
                    response.respond(json!({}))?;
                }
                session.start_next(jobs)
            }
        }
    }
}
