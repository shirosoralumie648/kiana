//! Projects context, tool activity, and steering information into the cockpit view.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use hyper::StatusCode;
use kiana_ext_api::events::InputSource;
use kiana_session::agent_session::{
    AgentSession, AgentSessionEvent, AgentSessionUnsubscribe, QueuedInputDisposition,
};
use kiana_session::approval_broker::parse_decision;
use kiana_session_core::work_protocol::{
    SCHEMA_VERSION, TRANSPORT_VERSION, commands::ConversationScope, envelope::Frame,
    errors::ErrorCode,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::daemon::gateway::local_control::LocalControl;
use crate::event_feed::{EventChannel, EventFeed};
use crate::v3_control::Connection;
use crate::v3_control::dispatcher::error_frame;
use crate::v3_control::traits::wire_error;

use super::LocalHttp;

#[path = "cockpit_events.rs"]
mod cockpit_events;
#[path = "context_feed.rs"]
mod context_feed;
use cockpit_events::{EvidenceRef, TouchEvents};
use context_feed::ContextFeed;

#[derive(Clone)]
pub(in crate::daemon) struct Cockpit {
    session: AgentSession,
    space_id: String,
    feed: EventFeed,
    local: Arc<LocalHttp>,
    projection: Arc<Mutex<Projection>>,
    context: Arc<Mutex<ContextFeed>>,
}

#[derive(Default)]
struct Projection {
    last_accepted_seq: u64,
    next_run: Option<String>,
    run: Option<String>,
    tools: HashMap<String, Instant>,
    touches: TouchEvents,
}

impl Cockpit {
    pub(in crate::daemon) fn new(
        session: AgentSession,
        space_id: String,
        feed: EventFeed,
        local: Arc<LocalHttp>,
    ) -> Self {
        let context = Arc::new(Mutex::new(ContextFeed::default()));
        if let Ok(controls) = local.ide.context_controls(&space_id) {
            let pinned_space = space_id.clone();
            let files = Arc::clone(&local.ide);
            ContextFeed::bind(
                &context,
                controls,
                &session.agent(),
                space_id.clone(),
                feed.clone(),
                move |path| files.read_pinned(&pinned_space, path),
            );
        }
        Self {
            session,
            space_id,
            feed,
            local,
            projection: Arc::default(),
            context,
        }
    }

    pub(in crate::daemon) fn subscribe(&self) -> AgentSessionUnsubscribe {
        let projection = Arc::clone(&self.projection);
        let space = self.space_id.clone();
        let feed = self.feed.clone();
        let session = self.session.clone();
        let ide = Arc::clone(&self.local.ide);
        let context = Arc::clone(&self.context);
        self.session.subscribe(Arc::new(move |event| {
            let mut projection = crate::lock_unpoisoned(&projection);
            let host_run_id = session.current_run_id();
            projection.observe(event, &space, Some(&host_run_id), &feed);
            let run = projection.run.clone();
            projection
                .touches
                .observe(event, &session, &ide, &space, run.as_deref(), &feed);
            if let AgentSessionEvent::TurnEnd { message, .. } = event
                && let Some(assistant) = message.as_assistant()
            {
                crate::lock_unpoisoned(&context).finish(&assistant.usage, &space, &feed);
            }
        }))
    }

    pub(in crate::daemon) async fn dispatch(
        &self,
        dispatcher: &LocalControl,
        client: &Connection,
        request: Value,
        cancel: &CancellationToken,
    ) -> Value {
        let host_bearer = client.expires_at_ms().is_none();
        if request["method"] == "steer" && host_bearer {
            return self.steer(dispatcher, client, request, cancel).await;
        }
        let prompt = request["method"] == "session.prompt";
        let reply = dispatcher.dispatch(client, request, cancel).await;
        if prompt
            && let (Some(id), Some(seq)) = (
                reply["result"]["turn_id"].as_str(),
                reply["result"]["accepted_seq"].as_u64(),
            )
        {
            let mut projection = crate::lock_unpoisoned(&self.projection);
            if seq > projection.last_accepted_seq {
                projection.last_accepted_seq = seq;
                projection.next_run = Some(id.to_owned());
            }
        }
        reply
    }

    async fn steer(
        &self,
        dispatcher: &LocalControl,
        client: &Connection,
        input: Value,
        cancel: &CancellationToken,
    ) -> Value {
        let id = input["id"].as_str().unwrap_or_default();
        let failure = |code| error_frame(id, wire_error(code));
        let Ok(Frame::Request(request)) = Frame::decode(input.clone()) else {
            return failure(ErrorCode::InvalidParams);
        };
        let mut auth = input.clone();
        auth["method"] = json!("auth.status");
        auth["params"] = json!({});
        let auth = dispatcher.dispatch(client, auth, cancel).await;
        if auth.get("error").is_some() {
            return auth;
        }
        if client.schema() != SCHEMA_VERSION
            || input["schema_version"] != SCHEMA_VERSION
            || auth["result"]["work_ledger_schema"]
                .as_u64()
                .is_none_or(|schema| schema > SCHEMA_VERSION.into())
        {
            return failure(ErrorCode::UnsupportedSchema);
        }
        let Ok(params) = request.decode_params::<Steer>() else {
            return failure(ErrorCode::InvalidParams);
        };
        if params.text.trim().is_empty() || params.anchors.iter().any(|anchor| !anchor.valid()) {
            return failure(ErrorCode::InvalidParams);
        }
        if params.session_id != self.session.session_id() {
            return failure(ErrorCode::NotFound);
        }
        if params
            .expected_turn_id
            .as_deref()
            .is_some_and(|id| dispatcher.active_turn_id().as_deref() != Some(id))
            || params
                .expected_scope
                .as_ref()
                .is_some_and(|scope| self.session.marked_conversation().as_ref() != Some(scope))
        {
            return failure(ErrorCode::Conflict);
        }
        for path in params.anchors.iter().filter_map(Anchor::path) {
            if let Err(error) = self.local.ide.validate_anchor_path(&self.space_id, path) {
                return match error.into_response().status() {
                    StatusCode::FORBIDDEN => {
                        let mut response = failure(ErrorCode::InvalidParams);
                        response["error"]["code"] = json!("E_PATH_OUTSIDE_WORKSPACE");
                        response["error"]["message"] =
                            json!("Steering anchor is outside the workspace");
                        response
                    }
                    StatusCode::NOT_FOUND => failure(ErrorCode::NotFound),
                    _ => failure(ErrorCode::InvalidParams),
                };
            }
        }
        let mut text = params.text;
        if !params.anchors.is_empty() {
            let anchors = kiana_json::js_object::stringify(&input["params"]["anchors"]);
            text.push_str("\n\nSteering references from the user\n");
            text.push_str(&anchors);
        }
        let result = tokio::select! {
            biased;
            () = cancel.cancelled() => return failure(ErrorCode::Invalid),
            result = self.session.steer(text, None, Some(InputSource::Rpc)) => result,
        };
        let Ok(result) = result else {
            return failure(ErrorCode::InvalidParams);
        };
        let queued = result == QueuedInputDisposition::Queued;
        if queued {
            let projection = crate::lock_unpoisoned(&self.projection);
            if let Some(run) = &projection.run {
                publish_decision(
                    &self.feed,
                    &self.space_id,
                    run,
                    &Uuid::new_v4().to_string(),
                    "User steering instruction queued",
                    true,
                    projection.touches.evidence(),
                );
            }
        }
        json!({"v": TRANSPORT_VERSION, "id": id, "result": {"accepted": true, "queued": queued,
            "anchors": input["params"].get("anchors").cloned().unwrap_or_else(|| json!([]))}})
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Steer {
    session_id: String,
    text: String,
    expected_turn_id: Option<String>,
    expected_scope: Option<ConversationScope>,
    #[serde(default)]
    anchors: Vec<Anchor>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Anchor {
    Decision {
        decision_id: String,
    },
    PlanStep {
        step_id: String,
    },
    DiffHunk {
        path: String,
        hunk_id: String,
    },
    FileRange {
        path: String,
        start_line: u64,
        end_line: u64,
    },
}

impl Anchor {
    fn valid(&self) -> bool {
        match self {
            Self::Decision { decision_id } => !decision_id.is_empty(),
            Self::PlanStep { step_id } => !step_id.is_empty(),
            Self::DiffHunk { path, hunk_id } => !path.is_empty() && !hunk_id.is_empty(),
            Self::FileRange {
                path,
                start_line,
                end_line,
            } => !path.is_empty() && *start_line > 0 && end_line >= start_line,
        }
    }

    fn path(&self) -> Option<&str> {
        match self {
            Self::DiffHunk { path, .. } | Self::FileRange { path, .. } => Some(path),
            Self::Decision { .. } | Self::PlanStep { .. } => None,
        }
    }
}

impl Projection {
    fn observe(
        &mut self,
        event: &AgentSessionEvent,
        space: &str,
        host_run_id: Option<&str>,
        feed: &EventFeed,
    ) {
        if matches!(event, AgentSessionEvent::AgentStart) {
            self.tools.clear();
            self.run = self
                .next_run
                .take()
                .or_else(|| host_run_id.filter(|id| !id.is_empty()).map(str::to_owned));
            return;
        }
        let Some(run) = self.run.as_deref() else {
            return;
        };
        let (call, tool, status, elapsed) = match event {
            AgentSessionEvent::ToolExecutionStart {
                tool_call_id,
                tool_name,
                ..
            } => {
                self.tools.insert(tool_call_id.clone(), Instant::now());
                (tool_call_id, tool_name, "running", 0)
            }
            AgentSessionEvent::ToolExecutionUpdate {
                tool_call_id,
                tool_name,
                ..
            } => (
                tool_call_id,
                tool_name,
                "running",
                elapsed_ms(self.tools.get(tool_call_id)),
            ),
            AgentSessionEvent::ToolExecutionEnd {
                tool_call_id,
                tool_name,
                is_error,
                ..
            } => {
                let start = self.tools.remove(tool_call_id);
                (
                    tool_call_id,
                    tool_name,
                    if *is_error { "failed" } else { "ok" },
                    elapsed_ms(start.as_ref()),
                )
            }
            AgentSessionEvent::EntryAppended { entry } => {
                if let Some(decision) = parse_decision(entry) {
                    let summary = format!("Tool approval {}", decision.decision.as_str());
                    publish_decision(
                        feed,
                        space,
                        run,
                        &decision.approval_id,
                        &summary,
                        false,
                        self.touches.evidence(),
                    );
                }
                return;
            }
            AgentSessionEvent::AgentSettled { .. } => {
                self.run = None;
                self.tools.clear();
                return;
            }
            _ => return,
        };
        publish_tool(
            feed,
            space,
            run,
            call,
            tool,
            status,
            elapsed,
            !matches!(event, AgentSessionEvent::ToolExecutionUpdate { .. }),
        );
    }
}

fn elapsed_ms(start: Option<&Instant>) -> u64 {
    start.map_or(0, |start| {
        u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
    })
}

#[expect(clippy::too_many_arguments, reason = "wire fields for one tool cell")]
fn publish_tool(
    feed: &EventFeed,
    space: &str,
    run: &str,
    call: &str,
    tool: &str,
    status: &str,
    elapsed: u64,
    durable: bool,
) {
    let (category, phase) = match tool {
        "read" | "ls" => ("read", "Read workspace"),
        "find" | "grep" | "search" => ("search", "Search workspace"),
        "write" | "edit" | "apply_patch" => ("write", "Edit workspace"),
        "test" | "verify" => ("verify", "Verify changes"),
        _ => ("exec", "Run tools"),
    };
    let data = json!({"space_id": space, "run_id": run, "phase_id": format!("{run}:{category}"),
        "phase_title": phase, "cell_id": call, "category": category, "status": status,
        "counts": {"files_read": u8::from(tool == "read"), "searches": u8::from(category == "search"), "lsp_queries": 0},
        "elapsed_ms": elapsed, "items": [{"tool": tool, "status": status, "ms": elapsed}]});
    let channel = if durable {
        EventChannel::Durable
    } else {
        EventChannel::Volatile
    };
    let _ = feed.publish(channel, "cockpit.exec_cell", &data);
}

fn publish_decision(
    feed: &EventFeed,
    space: &str,
    run: &str,
    id: &str,
    summary: &str,
    steerable: bool,
    evidence: &[EvidenceRef],
) {
    let _ = feed.publish(
        EventChannel::Durable,
        "cockpit.decision",
        &json!({
            "decision_id": id, "space_id": space, "run_id": run, "summary": summary,
            "evidence_refs": evidence, "steerable": steerable,
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_tool_lifecycle_and_decision_as_flat_replay_frames() {
        let feed = EventFeed::new();
        let mut projection = Projection {
            next_run: Some("run-1".into()),
            ..Default::default()
        };
        projection.observe(&AgentSessionEvent::AgentStart, "space-1", None, &feed);
        projection.observe(
            &AgentSessionEvent::ToolExecutionStart {
                tool_call_id: "read-1".into(),
                tool_name: "read".into(),
                args: json!({"path":"secret-argument"}),
                parent_tool_call_id: None,
            },
            "space-1",
            None,
            &feed,
        );
        projection.observe(
            &AgentSessionEvent::ToolExecutionEnd {
                tool_call_id: "read-1".into(),
                tool_name: "read".into(),
                result: json!({"text":"secret-result"}),
                is_error: false,
                duration_ms: None,
                parent_tool_call_id: None,
            },
            "space-1",
            None,
            &feed,
        );
        publish_decision(
            &feed,
            "space-1",
            "run-1",
            "decision-1",
            "Steering queued",
            true,
            &[],
        );
        let page = feed.latest_page(10);
        assert_eq!(page.events.len(), 3);
        for (event, status) in page.events.iter().take(2).zip(["running", "ok"]) {
            let data = super::super::local_event(event).unwrap();
            crate::daemon::assert_local_ide_event_contract(&data);
            assert_eq!(data["type"], "cockpit.exec_cell");
            assert_eq!(data["cell_id"], "read-1");
            assert_eq!(data["run_id"], "run-1");
            assert_eq!(data["status"], status);
            assert_eq!(data["seq"], event.seq());
            assert!(!event.json().contains("secret"));
        }
        let decision = super::super::local_event(&page.events[2]).unwrap();
        crate::daemon::assert_local_ide_event_contract(&decision);
        assert_eq!(decision["type"], "cockpit.decision");
        assert_eq!(decision["decision_id"], "decision-1");
        assert_eq!(decision["steerable"], true);
    }

    #[test]
    fn agent_start_uses_host_issued_run_id_without_fabricating_random_uuids() {
        let feed = EventFeed::new();
        let mut projection = Projection::default();
        // Without next_run or a host-issued run ID, Projection must NOT fabricate a random UUID.
        projection.observe(&AgentSessionEvent::AgentStart, "space-1", None, &feed);
        assert!(projection.run.is_none());

        // With a host-issued run ID from the session, Projection binds to that exact ID.
        projection.observe(
            &AgentSessionEvent::AgentStart,
            "space-1",
            Some("sess-42:3"),
            &feed,
        );
        assert_eq!(projection.run.as_deref(), Some("sess-42:3"));
        projection.observe(
            &AgentSessionEvent::ToolExecutionStart {
                tool_call_id: "call-1".into(),
                tool_name: "read".into(),
                args: json!({"path": "README.md"}),
                parent_tool_call_id: None,
            },
            "space-1",
            Some("sess-42:3"),
            &feed,
        );
        let events = feed.latest_page(10).events;
        assert_eq!(events.len(), 1);
        let frame = super::super::local_event(&events[0]).unwrap();
        assert_eq!(frame["run_id"], "sess-42:3");
    }
}
