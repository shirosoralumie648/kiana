use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use async_trait::async_trait;
use futures::{StreamExt, stream};
use kiana_session_core::work_protocol::{
    TRANSPORT_VERSION,
    envelope::{EventEnvelope, EventKind, Frame, Request, Response},
    errors::{ErrorCode, ProtocolError},
    foreground::ForegroundSnapshot,
    framing::FramingParser,
    manifest,
};
use serde_json::Value;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use super::source::{ForegroundSource, SourceUpdate, Subscription, validate_method};

type Update = Result<SourceUpdate, ProtocolError>;
type Handler = dyn Fn(Request) -> Result<Value, ProtocolError>;

enum Input {
    Live {
        snapshot: Box<RefCell<ForegroundSnapshot>>,
        updates: broadcast::Sender<Update>,
    },
    Replay(Rc<RefCell<VecDeque<Update>>>),
}

/// Single-threaded source for an in-process backend or a finite JSONL recording.
/// A recording has one cursor shared by its subscription and snapshot reloads.
pub struct LocalForegroundSource {
    input: Input,
    reads: Option<Box<Handler>>,
    commands: Option<Box<Handler>>,
    cancellation: CancellationToken,
}

impl LocalForegroundSource {
    pub fn in_memory(snapshot: ForegroundSnapshot) -> Self {
        let (updates, _) = broadcast::channel(64);
        Self {
            input: Input::Live {
                snapshot: Box::new(RefCell::new(snapshot)),
                updates,
            },
            reads: None,
            commands: None,
            cancellation: CancellationToken::new(),
        }
    }

    pub fn from_jsonl(recording: &[u8]) -> Self {
        let mut parser = FramingParser::default();
        let mut frames = VecDeque::new();
        for chunk in recording.chunks(64 * 1024) {
            frames.extend(
                parser
                    .push(chunk)
                    .into_iter()
                    .map(|frame| frame.map(SourceUpdate::Frame).map_err(ProtocolError::new)),
            );
        }
        if let Err(error) = parser.finish() {
            frames.push_back(Err(ProtocolError::new(error)));
        }
        Self {
            input: Input::Replay(Rc::new(RefCell::new(frames))),
            reads: None,
            commands: None,
            cancellation: CancellationToken::new(),
        }
    }

    pub fn with_reads(
        mut self,
        handler: impl Fn(Request) -> Result<Value, ProtocolError> + 'static,
    ) -> Self {
        self.reads = Some(Box::new(handler));
        self
    }

    pub fn with_commands(
        mut self,
        handler: impl Fn(Request) -> Result<Value, ProtocolError> + 'static,
    ) -> Self {
        self.commands = Some(Box::new(handler));
        self
    }

    /// Index request/response pairs by the actual method and parameters.
    /// Mutations from a recording are never made executable.
    pub fn with_recorded_reads(self, recording: &[u8]) -> Result<Self, ProtocolError> {
        let mut parser = FramingParser::default();
        let mut requests = HashMap::new();
        let mut reads = Vec::new();
        for frame in parser.push(recording) {
            let frame = frame.map_err(ProtocolError::new)?;
            // The methods corpus includes v1 frames alongside its v3 examples.
            if frame.get("v").is_none()
                && let Some(method) = if frame["type"] == "response" {
                    frame["command"].as_str()
                } else {
                    frame["type"].as_str()
                }
                && manifest()["methods"][method]["legacy"] == true
            {
                continue;
            }
            match Frame::decode(frame).map_err(ProtocolError::new)? {
                Frame::Request(request) => {
                    requests.insert(request.id.clone(), request);
                }
                Frame::Response(response) => {
                    let (id, result) = match response {
                        Response::Result(response) => (response.id, Ok(response.result)),
                        Response::Error(response) => (response.id, Err(response.error)),
                    };
                    let request = requests
                        .remove(&id)
                        .ok_or_else(|| ProtocolError::new(ErrorCode::InvalidParams))?;
                    if validate_method(&request, false).is_ok() {
                        reads.push((request, result));
                    }
                }
                Frame::Event(_) => {}
            }
        }
        parser.finish().map_err(ProtocolError::new)?;
        Ok(self.with_reads(move |request| {
            reads
                .iter()
                .find(|(recorded, _)| {
                    recorded.method == request.method
                        && same_params(&recorded.params, &request.params)
                })
                .map(|(_, result)| result.clone())
                .unwrap_or_else(|| Err(ProtocolError::new(ErrorCode::NotFound)))
        }))
    }

    pub fn publish_snapshot(&self, next: ForegroundSnapshot) -> Result<(), ProtocolError> {
        let Input::Live { snapshot, updates } = &self.input else {
            return Err(ProtocolError::new(ErrorCode::NotImplemented));
        };
        self.check_cancelled()?;
        let frame = snapshot_frame(&next)?;
        *snapshot.borrow_mut() = next;
        let _ = updates.send(Ok(SourceUpdate::Frame(frame)));
        Ok(())
    }

    pub fn publish(&self, event: EventEnvelope) -> Result<(), ProtocolError> {
        let Input::Live { updates, .. } = &self.input else {
            return Err(ProtocolError::new(ErrorCode::NotImplemented));
        };
        self.check_cancelled()?;
        if event.event_type == "foreground.snapshot" {
            return self.publish_snapshot(decode_snapshot(event)?);
        }
        let frame = serde_json::to_value(event)
            .map_err(|_| ProtocolError::new(ErrorCode::InvalidParams))?;
        let _ = updates.send(Ok(SourceUpdate::Frame(frame)));
        Ok(())
    }

    pub fn disconnect(&self) {
        if let Input::Live { updates, .. } = &self.input {
            let _ = updates.send(Ok(SourceUpdate::Disconnected));
        }
    }

    fn check_cancelled(&self) -> Result<(), ProtocolError> {
        if self.cancellation.is_cancelled() {
            return Err(ProtocolError::new(ErrorCode::NotInitialized));
        }
        Ok(())
    }
}

#[async_trait(?Send)]
impl ForegroundSource for LocalForegroundSource {
    async fn snapshot(&self) -> Result<ForegroundSnapshot, ProtocolError> {
        self.check_cancelled()?;
        match &self.input {
            Input::Live { snapshot, .. } => Ok(snapshot.borrow().clone()),
            Input::Replay(frames) => {
                let mut frames = frames.borrow_mut();
                let Some(index) = frames.iter().position(|frame| {
                    matches!(frame, Ok(SourceUpdate::Frame(value)) if value["type"] == "foreground.snapshot")
                }) else {
                    return Err(ProtocolError::new(ErrorCode::NotFound));
                };
                let Some(Ok(SourceUpdate::Frame(value))) = frames.drain(..=index).next_back()
                else {
                    unreachable!("matched snapshot frame");
                };
                let Frame::Event(event) = Frame::decode(value).map_err(ProtocolError::new)? else {
                    return Err(ProtocolError::new(ErrorCode::InvalidParams));
                };
                decode_snapshot(event)
            }
        }
    }

    async fn read(&self, request: Request) -> Result<Value, ProtocolError> {
        self.check_cancelled()?;
        validate_method(&request, false)?;
        self.reads
            .as_ref()
            .ok_or_else(|| ProtocolError::new(ErrorCode::NotImplemented))?(request)
    }

    async fn command(&self, request: Request) -> Result<Value, ProtocolError> {
        self.check_cancelled()?;
        validate_method(&request, true)?;
        self.commands
            .as_ref()
            .ok_or_else(|| ProtocolError::new(ErrorCode::NotImplemented))?(request)
    }

    fn subscribe(&self) -> Subscription {
        let token = self.cancellation.clone();
        match &self.input {
            Input::Live { snapshot, updates } => {
                let start = snapshot_frame(&snapshot.borrow()).map(SourceUpdate::Frame);
                let updates = stream::unfold(updates.subscribe(), move |mut receiver| {
                    let token = token.clone();
                    async move {
                        let item = tokio::select! {
                            biased;
                            _ = token.cancelled() => return None,
                            item = receiver.recv() => item,
                        };
                        let item = match item {
                            Ok(item) => item,
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                Err(ProtocolError::new(ErrorCode::ResyncRequired))
                            }
                            Err(broadcast::error::RecvError::Closed) => return None,
                        };
                        Some((item, receiver))
                    }
                });
                stream::iter((!self.cancellation.is_cancelled()).then_some(start))
                    .chain(updates)
                    .boxed_local()
            }
            Input::Replay(frames) => {
                let frames = Rc::clone(frames);
                stream::poll_fn(move |_| {
                    std::task::Poll::Ready(if token.is_cancelled() {
                        None
                    } else {
                        frames.borrow_mut().pop_front()
                    })
                })
                .boxed_local()
            }
        }
    }

    fn cancellation_token(&self) -> CancellationToken {
        self.cancellation.clone()
    }
}

fn decode_snapshot(event: EventEnvelope) -> Result<ForegroundSnapshot, ProtocolError> {
    event.validate().map_err(ProtocolError::new)?;
    let snapshot: ForegroundSnapshot = event.decode_payload().map_err(ProtocolError::new)?;
    if snapshot.schema_version != event.schema_version || snapshot.watermark_seq != event.watermark
    {
        return Err(ProtocolError::new(ErrorCode::InvalidParams));
    }
    Ok(snapshot)
}

fn snapshot_frame(snapshot: &ForegroundSnapshot) -> Result<Value, ProtocolError> {
    let payload =
        serde_json::to_value(snapshot).map_err(|_| ProtocolError::new(ErrorCode::InvalidParams))?;
    let event = EventEnvelope {
        v: TRANSPORT_VERSION,
        schema_version: snapshot.schema_version,
        kind: EventKind::Event,
        event_type: "foreground.snapshot".into(),
        work_uid: String::new(),
        contract_hash: String::new(),
        revision: 0,
        owner_epoch: 0,
        seq: snapshot.watermark_seq,
        watermark: snapshot.watermark_seq,
        origin: "srv".into(),
        ids: vec![],
        invalidates: vec![],
        evidence_refs: vec![],
        payload,
        trace_id: String::new(),
    };
    serde_json::to_value(event).map_err(|_| ProtocolError::new(ErrorCode::InvalidParams))
}

fn same_params(
    left: &serde_json::Map<String, Value>,
    right: &serde_json::Map<String, Value>,
) -> bool {
    left.keys()
        .chain(right.keys())
        .all(|key| left.get(key).unwrap_or(&Value::Null) == right.get(key).unwrap_or(&Value::Null))
}
