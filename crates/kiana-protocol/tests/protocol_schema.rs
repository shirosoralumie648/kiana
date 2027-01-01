use std::{collections::HashSet, fmt::Write};

use kiana_json::{canonical::stringify_canonical_lexical, js_parse::parse_native};
use kiana_protocol::jsonl::serialize_json_line;
use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_protocol::result::ResultObject;
use kiana_protocol::{
    PROTOCOL_VERSION, SCHEMA_VERSION, export_protocol_schema, export_typescript_types,
    export_versioned_schema,
};
use serde_json::{Value, json};

#[test]
fn schema_exports_core_contracts_with_resolvable_references() {
    let schema = export_versioned_schema();
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert_eq!(schema["x-kiana-protocol-version"], PROTOCOL_VERSION);
    assert_eq!(schema["protocol_version"], PROTOCOL_VERSION);
    assert_eq!(schema["schema_version"], SCHEMA_VERSION);
    assert_eq!(
        schema["anyOf"],
        json!([
            {"$ref": "#/$defs/ClientWireMessage"},
            {"$ref": "#/$defs/ServerWireMessage"}
        ])
    );
    assert_eq!(
        schema["$defs"]["ClientWireMessage"]["$ref"],
        "#/$defs/StreamInputFrame"
    );
    let defs = schema["$defs"]
        .as_object()
        .expect("the core schema must expose a definitions object");
    for name in [
        "ResultObject",
        "ResultUsage",
        "ResultBudget",
        "PermissionDenial",
        "ProtocolStopReason",
        "ResultSubtype",
        "BudgetKind",
        "PermissionPromptRequest",
        "PermissionPromptOutcome",
        "ControlRequest",
        "ControlRequestPayload",
        "ControlResponse",
        "ControlCancelRequest",
        "InitializeRequest",
        "InitializeResponse",
        "VersionRange",
        "ClientInfo",
        "ProtocolCapabilities",
        "StreamInputMessage",
        "StreamInputFrame",
        "UserContent",
        "StreamEvent",
        "KnownStreamEvent",
        "KnownAssistantStreamEvent",
        "KnownServerWireMessage",
        "ErrorInfo",
        "ProtocolErrorCode",
    ] {
        assert!(defs.contains_key(name), "missing definition {name}");
    }

    let legacy = export_protocol_schema();
    assert!(legacy.get("anyOf").is_none());
    assert_eq!(legacy["x-kiana-protocol-version"], PROTOCOL_VERSION);

    for bundle in [&schema, &legacy] {
        assert_resolvable_references(bundle);
    }
}

fn assert_resolvable_references(schema: &Value) {
    let mut pending = vec![schema];
    while let Some(value) = pending.pop() {
        if let Some(node) = value.as_object() {
            if let Some(reference) = node.get("$ref").and_then(Value::as_str) {
                let path = reference
                    .strip_prefix('#')
                    .expect("bundle reference is local");
                assert!(schema.pointer(path).is_some(), "unresolved {reference}");
            }
            pending.extend(node.values());
        } else if let Some(nodes) = value.as_array() {
            pending.extend(nodes);
        }
    }
}

#[test]
fn stream_event_schemas_document_each_variant_and_its_fields() {
    let schema = export_protocol_schema();
    let mut descriptions = HashSet::new();
    for name in ["StreamEvent", "AssistantStreamEvent"] {
        let variants = schema["$defs"][name]["anyOf"]
            .as_array()
            .expect("stream event unions must list variants in anyOf");
        let mut known_tags = HashSet::new();
        let mut excluded_tags = None;
        for variant in variants {
            let description = variant["description"]
                .as_str()
                .expect("each event variant must have a string description");
            assert!(!description.is_empty() && description.is_ascii());
            let properties = variant["properties"]
                .as_object()
                .expect("each event variant needs a properties object");
            let Some(tag) = properties["type"]["const"].as_str() else {
                assert!(excluded_tags.is_none(), "duplicate future branch in {name}");
                excluded_tags = properties["type"]["not"]["enum"].as_array();
                continue;
            };
            assert!(known_tags.insert(tag), "duplicate tag {name}.{tag}");
            assert!(
                descriptions.insert(description),
                "duplicate description on {name}.{tag}: {description}"
            );
            assert_ne!(
                description,
                "Optional correlation and timing shared by all known event types."
            );
            for (field, property) in properties {
                if field != "type" {
                    assert!(
                        property["description"]
                            .as_str()
                            .is_some_and(|text| !text.is_empty() && text.is_ascii()),
                        "missing English description on {name}.{tag}.{field}"
                    );
                }
            }
        }
        assert_eq!(
            known_tags,
            excluded_tags
                .expect("the future event branch must exclude known tags")
                .iter()
                .map(|tag| tag
                    .as_str()
                    .expect("each excluded event tag must be a string"))
                .collect()
        );
    }
}

#[test]
fn protocol_schema_snapshot() {
    let schema = export_versioned_schema();
    assert_eq!(
        stringify_canonical_lexical(&schema),
        stringify_canonical_lexical(&export_versioned_schema()),
    );
    let mut header = schema
        .as_object()
        .expect("the versioned schema must have an object root")
        .clone();
    let definitions = header
        .shift_remove("$defs")
        .expect("the snapshot header must contain $defs before extraction");
    let mut snapshot = stringify_canonical_lexical(&Value::Object(header));
    snapshot.push('\n');
    for (name, definition) in definitions
        .as_object()
        .expect("snapshot definitions must be keyed by name")
    {
        writeln!(
            snapshot,
            "{name} {}",
            stringify_canonical_lexical(definition)
        )
        .expect("writing a schema definition to the snapshot string must succeed");
    }
    insta::assert_snapshot!(snapshot);
}

#[test]
fn typescript_types_snapshot() {
    let declarations = export_typescript_types();
    assert_eq!(declarations, export_typescript_types());
    assert!(declarations.contains(&format!("export type SchemaVersion = {SCHEMA_VERSION};")));
    assert!(declarations.contains(&format!(
        "export type ProtocolVersion = \"{PROTOCOL_VERSION}\";"
    )));
    assert!(declarations.contains("export type ClientWireMessage = StreamInputFrame;"));
    assert!(declarations.contains("export type KnownStreamEvent ="));
    assert!(declarations.contains("export type KnownAssistantStreamEvent ="));
    assert!(declarations.contains("\"toolCallId\": string;"));
    assert!(declarations.contains("\"query_id\"?: (string | null);"));
    assert!(declarations.contains("[key: string]: JsonValue;"));
    insta::assert_snapshot!(declarations);
}

#[test]
fn result_schema_and_serde_preserve_adr_018() {
    let schema = export_protocol_schema();
    let result_schema = &schema["$defs"]["ResultObject"];
    assert_eq!(result_schema["properties"]["type"]["const"], "result");
    assert_eq!(
        result_schema["properties"]["num_turns"]["maximum"],
        u64::MAX
    );
    let required = result_schema["required"]
        .as_array()
        .expect("ResultObject must list its required fields");
    assert_eq!(required.len(), 11);
    assert!(!required.iter().any(|key| key == "budget"));

    for golden in [
        include_str!("golden/result_success.jsonl"),
        include_str!("golden/result_budget.jsonl"),
    ] {
        let value = parse_native(golden)
            .expect("success and budget result goldens must parse as native JSON");
        assert!(
            required
                .iter()
                .all(|key| value.get(key.as_str().expect("key is a string")).is_some())
        );
        let result = serde_json::from_value::<ResultObject>(value.clone())
            .expect("serde must decode the golden result");
        let encoded =
            serde_json::to_value(result).expect("serde must encode the decoded golden result");
        assert_eq!(
            parse_native(&serialize_json_line(&encoded))
                .expect("the serialized result line must be native JSON"),
            value
        );
        assert_eq!(
            ResultObject::from_json_value(&encoded)
                .expect("the protocol decoder must accept the serde result")
                .to_json_line(),
            golden,
        );
    }

    let mut invalid = parse_native(include_str!("golden/result_success.jsonl"))
        .expect("the success golden must parse before changing is_error");
    invalid["is_error"] = true.into();
    assert!(serde_json::from_value::<ResultObject>(invalid).is_err());
}

#[test]
fn permission_schema_and_serde_use_existing_wire_names() {
    let schema = export_protocol_schema();
    let request_schema = &schema["$defs"]["PermissionPromptRequest"];
    assert_eq!(request_schema["required"], json!(["tool_name", "input"]));
    let request: PermissionPromptRequest = serde_json::from_value(json!({
        "tool_name": "read",
        "input": {"path": "a.txt"},
        "tool_use_id": "tool-7",
    }))
    .expect("serde must decode a read permission request");
    assert_eq!(
        serde_json::to_value(&request).expect("serde must serialize the read permission request"),
        request.to_json_value()
    );
    assert_eq!(
        serde_json::from_value::<PermissionPromptRequest>(request.to_json_value())
            .expect("serde must accept the protocol permission request encoding"),
        request,
    );

    let outcome_schema = &schema["$defs"]["PermissionPromptOutcome"];
    let alternatives = outcome_schema["oneOf"]
        .as_array()
        .expect("permission outcomes must list alternatives in oneOf");
    assert_eq!(alternatives[0]["properties"]["behavior"]["const"], "allow");
    assert_eq!(alternatives[0]["required"], json!(["behavior"]));
    let updated_input = &alternatives[0]["properties"]["updatedInput"];
    assert_eq!(updated_input["type"], json!(["object", "null"]));
    assert_eq!(updated_input.get("default"), Some(&Value::Null));
    assert!(alternatives[0]["properties"].get("toolUseID").is_some());
    assert_eq!(alternatives[1]["properties"]["behavior"]["const"], "deny");
    for wire in [
        json!({"behavior":"allow","updatedInput":{},"updatedPermissions":[],"toolUseID":"tool-7"}),
        json!({"behavior":"deny","message":"blocked","interrupt":true,"toolUseID":null}),
    ] {
        let outcome = serde_json::from_value::<PermissionPromptOutcome>(wire.clone())
            .expect("serde must decode the wire permission outcome");
        assert_eq!(
            serde_json::to_value(&outcome)
                .expect("serde must serialize the decoded permission outcome"),
            wire
        );
        assert_eq!(
            parse_native(
                &outcome
                    .to_json_line()
                    .expect("permission outcome must encode as a JSON line")
            )
            .expect("the permission outcome line must be valid native JSON"),
            wire
        );
    }
    let invalid = json!({"behavior":"allow","updatedInput":[]});
    assert!(serde_json::from_value::<PermissionPromptOutcome>(invalid).is_err());
}
