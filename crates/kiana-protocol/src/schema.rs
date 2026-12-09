//! Machine-readable wire contracts for headless protocol consumers.

use kiana_json::{canonical::stringify_canonical_lexical, js_parse::parse_native};
use schemars::{JsonSchema, SchemaGenerator, generate::SchemaSettings};
use serde_json::{Map, Value, json};

use crate::PROTOCOL_VERSION;
use crate::control::{
    ClientInfo, ControlCancelRequest, ControlRequest, ControlRequestPayload, ControlResponse,
    InitializeRequest, InitializeResponse, ProtocolCapabilities, VersionRange,
};
use crate::error::{ErrorInfo, ProtocolErrorCode};
use crate::event::StreamEvent;
use crate::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use crate::result::ResultObject;
use crate::stream_input::{StreamInputFrame, StreamInputMessage, UserContent};

mod typescript;

/// Revision of the exported schema document, independent of the wire protocol version.
pub const SCHEMA_VERSION: u32 = 1;

/// Returns a deterministic JSON Schema Draft 2020-12 bundle of wire contracts.
/// Select the definition for the message being validated, such as
/// `#/$defs/ResultObject` or `#/$defs/StreamInputMessage`.
pub fn export_protocol_schema() -> Value {
    canonical_schema(protocol_schema())
}

/// Returns a versioned JSON Schema that validates one JSONL frame in either direction.
/// Use `#/$defs/ClientWireMessage` for stdin or `#/$defs/ServerWireMessage` for stdout.
pub fn export_versioned_schema() -> Value {
    let mut schema = protocol_schema();
    schema["schema_version"] = SCHEMA_VERSION.into();
    schema["protocol_version"] = PROTOCOL_VERSION.into();
    schema["description"] = "One headless JSONL frame. Field names match the wire: snake_case is used on protocol envelopes, and legacy payloads preserve spellings such as toolCallId and updatedInput. Control frames accept requestId when request_id is absent.".into();
    schema["anyOf"] = json!([
        reference("ClientWireMessage"),
        reference("ServerWireMessage")
    ]);
    let definitions = schema["$defs"]
        .as_object_mut()
        .expect("protocol definitions");

    let server_event_tags = separate_known_events(definitions, "StreamEvent", "KnownStreamEvent");
    separate_known_events(
        definitions,
        "AssistantStreamEvent",
        "KnownAssistantStreamEvent",
    );

    let controls = [
        ("control_request", "ControlRequest"),
        ("control_response", "ControlResponse"),
        ("control_cancel_request", "ControlCancelRequest"),
    ];
    let mut non_event_tags = controls
        .iter()
        .map(|(tag, _)| Value::from(*tag))
        .collect::<Vec<_>>();
    non_event_tags.extend(["result".into(), "user".into(), "keep_alive".into()]);
    let mut client_excluded = server_event_tags
        .into_iter()
        .filter(|tag| !controls.iter().any(|(shared, _)| tag == shared))
        .collect::<Vec<_>>();
    client_excluded.push("result".into());
    definitions.insert(
        "ClientWireMessage".into(),
        json!({
            "description": "A JSONL frame sent by the client to Kiana on stdin.",
            "$ref": reference_path("StreamInputFrame"),
            "not": has_type_tag(client_excluded),
        }),
    );
    let mut output_frames = Vec::from(controls.map(|(_, name)| reference(name)));
    output_frames.push(reference("ResultObject"));
    let mut server_alternatives = output_frames.clone();
    server_alternatives.push(json!({
        "$ref": reference_path("StreamEvent"),
        "not": has_type_tag(non_event_tags),
    }));
    definitions.insert(
        "ServerWireMessage".into(),
        json!({
            "description": "A JSONL frame sent by Kiana to the client on stdout.",
            "anyOf": server_alternatives,
        }),
    );
    let mut known_server_alternatives = output_frames;
    known_server_alternatives.push(reference("KnownStreamEvent"));
    definitions.insert(
        "KnownServerWireMessage".into(),
        json!({
            "description": "Server frames with a type recognized by this protocol version.",
            "anyOf": known_server_alternatives,
        }),
    );
    canonical_schema(schema)
}

/// Returns standalone TypeScript declarations generated from the versioned wire schema.
/// Use the `KnownStreamEvent` or `KnownServerWireMessage` unions to narrow recognized tags.
pub fn export_typescript_types() -> String {
    typescript::render(&export_versioned_schema())
}

fn protocol_schema() -> Value {
    let settings = SchemaSettings::draft2020_12();
    let meta_schema = settings.meta_schema.clone();
    let mut generator = settings.into_generator();
    include_schema::<ResultObject>(&mut generator);
    include_schema::<ControlRequest>(&mut generator);
    include_schema::<ControlRequestPayload>(&mut generator);
    include_schema::<ControlResponse>(&mut generator);
    include_schema::<ControlCancelRequest>(&mut generator);
    include_schema::<InitializeRequest>(&mut generator);
    include_schema::<InitializeResponse>(&mut generator);
    include_schema::<VersionRange>(&mut generator);
    include_schema::<ClientInfo>(&mut generator);
    include_schema::<ProtocolCapabilities>(&mut generator);
    include_schema::<PermissionPromptRequest>(&mut generator);
    include_schema::<PermissionPromptOutcome>(&mut generator);
    include_schema::<StreamInputMessage>(&mut generator);
    include_schema::<StreamInputFrame>(&mut generator);
    include_schema::<UserContent>(&mut generator);
    include_schema::<StreamEvent>(&mut generator);
    include_schema::<ErrorInfo>(&mut generator);
    include_schema::<ProtocolErrorCode>(&mut generator);
    json!({
        "$schema": meta_schema,
        "title": "Kiana Headless Protocol",
        "x-kiana-protocol-version": PROTOCOL_VERSION,
        "$defs": generator.take_definitions(true),
    })
}

fn canonical_schema(schema: Value) -> Value {
    parse_native(&stringify_canonical_lexical(&schema)).expect("generated schema is valid JSON")
}

fn reference_path(name: &str) -> String {
    format!("#/$defs/{name}")
}

fn reference(name: &str) -> Value {
    json!({ "$ref": reference_path(name) })
}

fn has_type_tag(tags: Vec<Value>) -> Value {
    json!({ "properties": { "type": { "enum": tags } }, "required": ["type"] })
}

// Keep the known alternatives addressable so TypeScript clients can narrow their discriminators.
fn separate_known_events(
    definitions: &mut Map<String, Value>,
    name: &str,
    known_name: &str,
) -> Vec<Value> {
    let alternatives = definitions.get_mut(name).expect("event definition")["anyOf"]
        .as_array_mut()
        .expect("event schema alternatives");
    let future_index = alternatives
        .iter()
        .position(|variant| variant.pointer("/properties/type/not/enum").is_some())
        .expect("future event alternative");
    let future = alternatives.remove(future_index);
    let tags = future["properties"]["type"]["not"]["enum"]
        .as_array()
        .expect("known event tags")
        .clone();
    let known = std::mem::replace(alternatives, vec![reference(known_name), future]);
    definitions.insert(
        known_name.into(),
        json!({ "anyOf": known, "description": "Events with a type recognized by this protocol version." }),
    );
    tags
}

fn include_schema<T: JsonSchema>(generator: &mut SchemaGenerator) {
    let schema = generator.subschema_for::<T>();
    if T::inline_schema() {
        generator
            .definitions_mut()
            .insert(T::schema_name().into_owned(), schema.to_value());
    }
}
