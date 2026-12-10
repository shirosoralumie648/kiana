//! Schema types for the tags and envelopes used by the handwritten codecs.

#![allow(dead_code)] // 这些类型仅用于 Schema 生成。

use schemars::{JsonSchema, Schema};
use serde_json::{Value, json};

use crate::ErrorInfo;
use crate::control::{
    ControlCancelRequest, ControlRequest, ControlRequestPayload, ControlResponse,
    ControlResponseFrame, HostToolCall, InitializeRequest,
};
use crate::permission::PermissionPromptRequest;
use crate::stream_input::{UserContent, UserInputContent, UserInputFrame};

#[derive(JsonSchema)]
#[serde(untagged)]
pub(super) enum RequestIdWire {
    Canonical {
        /// Identifier that correlates the request, response, and any cancellation.
        request_id: String,
    },
    Alias(RequestIdAliasWire),
}

#[derive(JsonSchema)]
#[schemars(transform = alias_without_canonical)]
pub(super) struct RequestIdAliasWire {
    /// Compatibility spelling accepted when request_id is absent.
    #[serde(rename = "requestId")]
    request_id: String,
}

fn alias_without_canonical(schema: &mut Schema) {
    schema.insert("not".into(), json!({ "required": ["request_id"] }));
}

#[derive(JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[schemars(rename = "ControlRequest")]
pub(super) enum ControlRequestWire {
    ControlRequest {
        #[serde(flatten)]
        id: RequestIdWire,
        /// Operation and arguments for this control request.
        request: ControlRequestPayload,
    },
}

#[derive(JsonSchema)]
#[serde(untagged)]
#[schemars(rename = "ControlRequestPayload")]
pub(super) enum ControlRequestPayloadWire {
    Known(Box<KnownControlRequestWire>),
    Future(FutureControlRequestWire),
}

#[derive(JsonSchema)]
#[serde(tag = "subtype", rename_all = "snake_case")]
pub(super) enum KnownControlRequestWire {
    CanUseTool(PermissionPromptRequest),
    CallHostTool(HostToolCall),
    Initialize(InitializeRequest),
    /// Interrupt current execution.
    Interrupt,
    /// End the active session.
    EndSession,
}

#[derive(JsonSchema)]
#[schemars(transform = exclude_known_request_subtypes)]
pub(super) struct FutureControlRequestWire {
    /// Operation tag introduced by a newer protocol version.
    subtype: String,
}

fn exclude_known_request_subtypes(schema: &mut Schema) {
    schema.insert(
        "not".into(),
        json!({ "properties": { "subtype": { "enum": [
            "can_use_tool", "call_host_tool", "initialize", "interrupt", "end_session"
        ] } } }),
    );
}

#[derive(JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[schemars(rename = "ControlResponse")]
pub(super) enum ControlResponseWire {
    ControlResponse {
        /// The outcome and request identifier for this control response.
        response: ControlResponseBodyWire,
    },
}

#[derive(JsonSchema)]
#[serde(tag = "subtype", rename_all = "snake_case")]
pub(super) enum ControlResponseBodyWire {
    Success {
        #[serde(flatten)]
        id: RequestIdWire,
        /// Optional result value returned by the requested operation.
        response: Option<serde_json::Value>,
    },
    Error {
        #[serde(flatten)]
        id: RequestIdWire,
        /// Human-readable reason the control request failed.
        error: String,
        /// Optional structured diagnostics for the control failure.
        error_info: Option<ErrorInfo>,
    },
}

#[derive(JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[schemars(rename = "ControlCancelRequest")]
pub(super) enum ControlCancelRequestWire {
    ControlCancelRequest {
        #[serde(flatten)]
        id: RequestIdWire,
    },
}

#[derive(JsonSchema)]
#[serde(untagged)]
#[schemars(rename = "StreamInputMessage")]
pub(super) enum StreamInputWire {
    Message(StreamMessageWire),
    Request(ControlRequest),
    Response(ControlResponse),
    Cancel(ControlCancelRequest),
    Future(FutureStreamInputWire),
}

#[derive(JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum StreamMessageWire {
    /// Keep the connection open without sending a user message.
    KeepAlive,
    User {
        /// User message envelope.
        message: UserMessageWire,
    },
}

#[derive(JsonSchema)]
#[serde(tag = "role", rename_all = "snake_case")]
pub(super) enum UserMessageWire {
    User {
        /// User text supplied as a string or an ordered array of text blocks.
        content: UserContent,
    },
}

#[derive(JsonSchema)]
#[serde(untagged)]
#[schemars(rename = "UserContent")]
pub(super) enum UserContentWire {
    Text(String),
    TextBlocks(Vec<UserTextBlockWire>),
}

#[derive(JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum UserTextBlockWire {
    Text {
        /// Text carried by this block.
        text: String,
    },
}

#[derive(JsonSchema)]
#[schemars(transform = exclude_known_input_types)]
pub(super) struct FutureStreamInputWire {
    /// Message type introduced by a newer protocol version.
    #[serde(rename = "type")]
    msg_type: String,
}

fn exclude_known_input_types(schema: &mut Schema) {
    schema.insert(
        "not".into(),
        json!({ "properties": { "type": { "enum": [
            "keep_alive", "user", "control_request", "control_response", "control_cancel_request"
        ] } } }),
    );
}

#[derive(JsonSchema)]
#[serde(untagged)]
#[schemars(rename = "StreamInputFrame")]
pub(super) enum StreamInputFrameWire {
    KeepAlive(KeepAliveWire),
    User(UserInputFrame),
    Request(ControlRequest),
    Response(ControlResponseFrame),
    Cancel(ControlCancelRequest),
    Future(FutureStreamInputWire),
}

#[derive(JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum KeepAliveWire {
    /// Keep the connection open without sending a user message.
    KeepAlive,
}

#[derive(JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[schemars(rename = "UserInputFrame", extend(
    "if" = { "not": { "required": ["query_id"] } },
    "then" = { "properties": { "queryId": { "type": ["string", "null"] } } }
))]
pub(super) enum UserInputFrameWire {
    User {
        /// Client-defined ID for this input. Input alias: `queryId`.
        query_id: Option<String>,
        /// JSON Schema requested for the response to this turn.
        json_schema: Option<Value>,
        message: RichUserMessageWire,
    },
}

#[derive(JsonSchema)]
#[serde(tag = "role", rename_all = "snake_case")]
pub(super) enum RichUserMessageWire {
    User {
        /// Plain text or an ordered list of text and image blocks.
        content: UserInputContent,
    },
}
