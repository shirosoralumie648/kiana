use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use kiana_json::js_object::{stringify, stringify_pretty};
use kiana_session_core::work_protocol::commands::*;
use kiana_session_core::work_protocol::envelope::*;
use kiana_session_core::work_protocol::errors::*;
use kiana_session_core::work_protocol::foreground::*;
use kiana_session_core::work_protocol::framing::*;
use kiana_session_core::work_protocol::hello::*;
use kiana_session_core::work_protocol::partitions::*;
use kiana_session_core::work_protocol::sanitize::*;
use kiana_session_core::work_protocol::{
    MAX_SAFE_SEQ, SCHEMA_VERSION, TRANSPORT_VERSION, manifest,
};
use pretty_assertions::assert_eq;
use serde_json::{Value, json};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol")
}

fn definitions() -> &'static Value {
    &manifest()["types"]
}

fn reference(name: &str) -> Value {
    json!({"$ref": format!("#/$defs/{name}")})
}

fn property_schema(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required})
}

fn entries(value: &Value) -> impl Iterator<Item = (&str, &Value)> {
    value
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| (key.as_str(), value))
}

fn reference_name(schema: &Value) -> Option<&str> {
    schema["$ref"].as_str()?.strip_prefix("#/$defs/")
}

fn ts(schema: &Value) -> String {
    if let Some(name) = reference_name(schema) {
        return name.into();
    }
    if let Some(value) = schema.get("const") {
        return stringify(value);
    }
    if let Some(values) = schema["enum"].as_array() {
        return values.iter().map(stringify).collect::<Vec<_>>().join(" | ");
    }
    if schema["x-open-enum"] == true {
        return format!("{} | (string & {{}})", ts(&schema["anyOf"][0]));
    }
    if let Some(shapes) = schema["oneOf"]
        .as_array()
        .or_else(|| schema["anyOf"].as_array())
    {
        return shapes.iter().map(ts).collect::<Vec<_>>().join(" | ");
    }
    match schema["type"].as_str() {
        Some("object") => {
            let Some(properties) = schema["properties"].as_object() else {
                return "Record<string, unknown>".into();
            };
            if properties.is_empty() {
                return "Record<string, unknown>".into();
            }
            let required = schema["required"].as_array().unwrap();
            let fields = properties
                .iter()
                .map(|(key, schema)| {
                    let optional = if required.iter().any(|field| field == key) {
                        ""
                    } else {
                        "?"
                    };
                    format!("  {key}{optional}: {};", ts(schema))
                })
                .collect::<Vec<_>>()
                .join("\n");
            format!("{{\n{fields}\n}}")
        }
        Some("array") => format!("Array<{}>", ts(&schema["items"])),
        Some("integer" | "number") => "number".into(),
        Some("boolean") => "boolean".into(),
        Some("string") => "string".into(),
        Some("null") => "null".into(),
        None => "unknown".into(),
        Some(other) => panic!("unsupported schema type {other}"),
    }
}

fn schemas() -> (Value, Value) {
    let methods: Vec<_> = entries(&manifest()["methods"])
        .filter(|(_, method)| method["legacy"] != true)
        .map(|(name, method)| {
            property_schema(
                json!({
                    "v":{"const":TRANSPORT_VERSION},
                    "id":{"type":"string"},
                    "method":{"const":name},
                    "params":reference(method["request"].as_str().unwrap())
                }),
                &["v", "id", "method", "params"],
            )
        })
        .collect();
    let events: Vec<_> = entries(&manifest()["events"])
        .map(|(name, event)| {
            let mut schema = definitions()["EventEnvelope"].clone();
            schema["properties"]["type"] = json!({"const":name});
            schema["properties"]["payload"] = reference(event["payload"].as_str().unwrap());
            schema
        })
        .collect();
    (
        json!({
            "$schema":"https://json-schema.org/draft/2020-12/schema",
            "title":"Kiana JSONL transport",
            "$defs":definitions(),
            "oneOf":[reference("Request"), reference("Response"), reference("EventEnvelope")]
        }),
        json!({
            "$schema":"https://json-schema.org/draft/2020-12/schema",
            "title":"Kiana registered v3 messages",
            "$defs":definitions(),
            "oneOf": methods.into_iter().chain(events).collect::<Vec<_>>()
        }),
    )
}

fn declarations() -> String {
    use std::fmt::Write as _;
    let mut output =
        String::from("// Generated from manifest.json by the work_protocol_contract test.\n\n");
    for (name, body) in entries(definitions()) {
        writeln!(output, "export type {name} = {};\n", ts(body)).unwrap();
    }
    for (name, selector, fields) in [
        ("ProtocolMethods", "methods", &["request", "response"][..]),
        ("ProtocolEvents", "events", &["payload"][..]),
        ("ForegroundEvents", "foreground_events", &["payload"][..]),
    ] {
        writeln!(output, "export interface {name} {{").unwrap();
        for (key, spec) in entries(&manifest()[selector]) {
            write!(output, "  {}: {{", stringify(&json!(key))).unwrap();
            for field in fields {
                write!(output, " {field}: {};", spec[*field].as_str().unwrap()).unwrap();
            }
            writeln!(output, " }};").unwrap();
        }
        writeln!(output, "}}\n").unwrap();
    }
    output.push_str(
        "export type ProtocolMethod = keyof ProtocolMethods;\n\
         export type ProtocolEventType = keyof ProtocolEvents;\n\
         export type RequestFor<M extends ProtocolMethod> = Omit<Request, \"method\" | \"params\"> & {\n  method: M;\n  params: ProtocolMethods[M][\"request\"];\n};\n\
         export type ResponseFor<M extends ProtocolMethod> = (Omit<ResultResponse, \"result\"> & { result: ProtocolMethods[M][\"response\"] }) | ErrorResponse;\n\
         export type EventFor<E extends ProtocolEventType> = Omit<EventEnvelope, \"type\" | \"payload\"> & {\n  type: E;\n  payload: ProtocolEvents[E][\"payload\"];\n};\n",
    );
    output
}

fn check_generated(path: &str, contents: &str) {
    let file = root().join(path);
    if std::env::var_os("KIANA_REGENERATE_PROTOCOL").is_some() {
        fs::write(file, contents).unwrap();
    } else {
        assert_eq!(fs::read_to_string(&file).unwrap(), contents, "{path}");
    }
}

fn pretty(value: &Value) -> String {
    format!("{}\n", stringify_pretty(value, 2))
}

#[test]
fn protocol_manifest_matches_committed_files() {
    let manifest = manifest();
    let (transport, methods) = schemas();
    check_generated("schema.d.ts", &declarations());
    check_generated("schemas/wire.schema.json", &pretty(&transport));
    check_generated("schemas/messages.schema.json", &pretty(&methods));
    check_generated(
        "schemas/message-keys.json",
        &pretty(&manifest["message_keys"]),
    );
    assert_eq!(manifest["schema_version"], SCHEMA_VERSION);
    assert_eq!(manifest["transport_version"], TRANSPORT_VERSION);
    assert_eq!(manifest["envelope_event_fields"], json!(EVENT_FIELDS));
    assert_eq!(manifest["read_partition_count"], READ_PARTITION_COUNT);
    assert_eq!(manifest["read_method_count"], READ_METHOD_COUNT);
    let partitions = manifest["read_partitions"].as_object().unwrap();
    assert_eq!(partitions.len(), READ_PARTITION_COUNT);
    let read_methods: BTreeSet<_> = partitions
        .values()
        .flat_map(|entries| {
            entries
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| entry.as_str().unwrap())
        })
        .collect();
    assert_eq!(read_methods.len(), READ_METHOD_COUNT);
    assert_eq!(
        read_methods,
        [
            "work.header",
            "plan.frontier",
            "plan.diff",
            "receipts.list",
            "receipts.get",
            "evidence.preview",
            "acceptance.get",
            "decisions.list",
            "facts.list",
            "budget.get",
            "compile.report",
            "sub_pm.tree",
            "handoff.get",
            "return_view.get",
            "inbox.list",
            "inbox.list.counts",
            "memory_candidates.list",
            "portfolio.list",
            "detail.read",
        ]
        .into_iter()
        .collect()
    );
    for (partition, names) in partitions {
        for name in names.as_array().unwrap() {
            assert_eq!(
                manifest["methods"][name.as_str().unwrap()]["partition"],
                *partition
            );
        }
    }
    let limits = &manifest["limits"];
    assert_eq!(limits["max_line_bytes"], MAX_LINE_BYTES);
    assert_eq!(limits["max_in_flight"], MAX_IN_FLIGHT);
    assert_eq!(limits["max_delta_events"], MAX_DELTA_EVENTS);
    assert_eq!(limits["max_delta_bytes"], MAX_DELTA_BYTES);
    assert_eq!(limits["approval_ttl_ms"], json!(APPROVAL_TTL_MS));
    assert_eq!(limits["heartbeat_ms"], HEARTBEAT_MS);
    assert_eq!(limits["snapshot_max_works"], SNAPSHOT_MAX_WORKS);
    assert_eq!(
        limits["event_retention"],
        json!(Limits::default().event_retention)
    );
    assert_eq!(limits["preview"], json!(Limits::default().preview));
    assert_eq!(limits["attachment_bytes"], ATTACHMENT_BYTES);
    assert_eq!(limits["diff_bytes"], DIFF_BYTES);
    assert_eq!(limits["max_page_limit"], MAX_PAGE_LIMIT);
    assert_eq!(limits["max_safe_seq"], MAX_SAFE_SEQ);
    assert_eq!(limits["coalesce_window_ms"], COALESCE_WINDOW_MS);
    assert_eq!(limits["coalesce_max_entries"], COALESCE_MAX_ENTRIES);
    assert_eq!(limits["focus_ttl_ms"], FOCUS_TTL_MS);
    assert_eq!(limits["focus_renew_ms"], FOCUS_RENEW_MS);
    assert_eq!(limits["attention_ttl_ms"], ATTENTION_TTL_MS);
    assert_eq!(limits["attention_heartbeat_ms"], ATTENTION_HEARTBEAT_MS);
    assert_eq!(limits["idempotency_retention_ms"], IDEMPOTENCY_RETENTION_MS);
    assert_eq!(limits["offline_after_ms"], OFFLINE_AFTER_MS);
    assert_eq!(limits["reconnect_backoff_ms"], json!(RECONNECT_BACKOFF_MS));
    assert_eq!(
        manifest["legacy_surface"]["typed_methods"]
            .as_array()
            .unwrap()
            .len(),
        36
    );
    assert_eq!(
        manifest["legacy_surface"]["work_dispatch"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
    for key in ["typed_methods", "work_dispatch"] {
        for value in manifest["legacy_surface"][key].as_array().unwrap() {
            let spec = &manifest["methods"][value.as_str().unwrap()];
            assert_eq!(spec["legacy"], true);
            assert_eq!(spec["deprecated"], true);
            assert!(spec.get("replaced_by").is_some());
        }
    }
    assert_eq!(manifest["error_codes"], json!(ErrorCode::ALL));
    assert_eq!(
        manifest["foreground_events"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ForegroundEventType::ALL
            .iter()
            .map(|kind| kind.as_str())
            .collect::<Vec<_>>()
    );
}

fn sample(schema: &Value) -> Value {
    if let Some(name) = reference_name(schema) {
        return sample(&definitions()[name]);
    }
    if let Some(value) = schema.get("const") {
        return value.clone();
    }
    if let Some(value) = schema.get("enum") {
        return value[0].clone();
    }
    if let Some(shapes) = schema["oneOf"]
        .as_array()
        .or_else(|| schema["anyOf"].as_array())
    {
        return sample(&shapes[0]);
    }
    match schema["type"].as_str() {
        Some("object") => Value::Object(
            schema["required"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|name| {
                    let name = name.as_str().unwrap();
                    (name.into(), sample(&schema["properties"][name]))
                })
                .collect(),
        ),
        Some("array") if schema["minItems"].as_u64() == Some(1) => {
            json!([sample(&schema["items"])])
        }
        Some("array") => json!([]),
        Some("integer" | "number") => schema.get("minimum").cloned().unwrap_or(json!(0)),
        Some("boolean") => json!(false),
        Some("string") => json!("example"),
        Some("null") | None => Value::Null,
        Some(other) => panic!("invalid schema type {other}"),
    }
}

fn conforms(value: &Value, schema: &Value) -> bool {
    if let Some(name) = reference_name(schema) {
        return conforms(value, &definitions()[name]);
    }
    if schema.get("not").is_some_and(|not| conforms(value, not)) {
        return false;
    }
    if let Some(expected) = schema.get("const") {
        return value == expected;
    }
    if let Some(values) = schema["enum"].as_array() {
        return values.contains(value);
    }
    if let Some(shapes) = schema["oneOf"].as_array() {
        return shapes
            .iter()
            .filter(|schema| conforms(value, schema))
            .count()
            == 1;
    }
    if let Some(shapes) = schema["anyOf"].as_array() {
        return shapes.iter().any(|schema| conforms(value, schema));
    }
    let required = schema["required"].as_array().into_iter().flatten();
    if !required
        .filter_map(Value::as_str)
        .all(|key| value.get(key).is_some())
    {
        return false;
    }
    match schema["type"].as_str() {
        Some("object") => value.as_object().is_some_and(|fields| {
            fields.iter().all(|(key, value)| {
                schema["properties"].get(key).map_or_else(
                    || schema["additionalProperties"] != false,
                    |shape| conforms(value, shape),
                )
            })
        }),
        Some("array") => value.as_array().is_some_and(|items| {
            items.len() >= schema["minItems"].as_u64().unwrap_or(0) as usize
                && items.len() <= schema["maxItems"].as_u64().unwrap_or(u64::MAX) as usize
                && items.iter().all(|item| conforms(item, &schema["items"]))
        }),
        Some("integer") => value.as_u64().is_some_and(|n| {
            n >= schema["minimum"].as_u64().unwrap_or(0)
                && n <= schema["maximum"].as_u64().unwrap_or(u64::MAX)
        }),
        Some("number") => value.is_number(),
        Some("string") => value.is_string(),
        Some("boolean") => value.is_boolean(),
        Some("null") => value.is_null(),
        None => true,
        Some(other) => panic!("invalid schema type {other}"),
    }
}

fn assert_rust_wire<T>(value: &Value, name: &str)
where
    T: serde::de::DeserializeOwned + serde::Serialize,
{
    let decoded: T = serde_json::from_value(value.clone())
        .unwrap_or_else(|error| panic!("{name} rejects its manifest fixture: {error}"));
    let encoded = serde_json::to_value(decoded).unwrap();
    assert!(
        conforms(&encoded, &definitions()[name]),
        "{name}: {encoded}"
    );
    if let Some(fields) = definitions()[name]["required"].as_array() {
        for field in fields {
            let mut missing = value.clone();
            missing
                .as_object_mut()
                .unwrap()
                .shift_remove(field.as_str().unwrap());
            assert!(
                serde_json::from_value::<T>(missing).is_err(),
                "Rust accepted {name} without required field {field}"
            );
        }
    }
}

fn assert_rust_shape(name: &str, value: &Value) {
    macro_rules! shapes {
        ($($name:ident => $ty:ty),+ $(,)?) => {
            match name {
                $(stringify!($name) => assert_rust_wire::<$ty>(value, name),)+
                _ => panic!("missing Rust schema contract for {name}"),
            }
        };
    }
    shapes! {
        AcceptanceResponse => AcceptanceResponse,
        AcceptanceSnapshot => AcceptanceSnapshot,
        AcceptanceView => AcceptanceView,
        Accepted => Accepted,
        ApprovalBatchResults => Vec<ApprovalBatchOutcome>,
        ApprovalBinding => ApprovalBinding,
        ApprovalCas => ApprovalCas,
        ApprovalDecide => ApprovalDecide,
        ApprovalDecideBatch => ApprovalDecideBatch,
        ApprovalDecided => ApprovalDecided,
        ApprovalGrantRevoked => ApprovalGrantRevoked,
        ApprovalRequest => ApprovalRequest,
        ApprovalRevokeGrant => ApprovalRevokeGrant,
        AttentionAnswered => AttentionAnswered,
        AttentionAsk => AttentionAsk,
        AttentionClaim => AttentionClaim,
        AttentionClaimed => AttentionClaimed,
        AttentionResponse => AttentionResponse,
        AttentionTimedOut => AttentionTimedOut,
        AttentionTimeout => AttentionTimeout,
        AuthRenewed => AuthRenewed,
        AuthRevoke => AuthRevoke,
        AuthStatus => AuthStatus,
        BudgetResponse => BudgetResponse,
        CommandAccepted => CommandAccepted,
        CompileReadParams => CompileReadParams,
        CompileReport => CompileReport,
        CompileReportResponse => CompileReportResponse,
        ConfigChanged => ConfigChanged,
        ConfigGet => ConfigGet,
        ConfigResponse => ConfigResponse,
        ConfigSet => ConfigSet,
        DeadlockDetected => DeadlockDetected,
        DecisionsListResponse => DecisionsListResponse,
        DetailReadParams => DetailReadParams,
        DetailReadResponse => DetailReadResponse,
        DynamicRouting => DynamicRouting,
        EmptyParams => serde_json::Map<String, Value>,
        EvidencePreviewParams => EvidencePreviewParams,
        EvidencePreviewResponse => EvidencePreviewResponse,
        ExtensionUiRequest => ExtensionUiRequest,
        ExtensionUiResponse => ExtensionUiResponse,
        FactsListParams => FactsListParams,
        FactsListResponse => FactsListResponse,
        FailureEvent => FailureEvent,
        FocusRelease => FocusRelease,
        FocusReleased => FocusReleased,
        FocusRenew => FocusRenew,
        FocusResolution => FocusResolution,
        FocusSlot => FocusSlot,
        FocusUse => FocusUse,
        ForegroundDelta => ForegroundDelta,
        ForegroundSnapshot => ForegroundSnapshot,
        GoalContract => GoalContract,
        GrantRevoked => GrantRevoked,
        HandoffResponse => HandoffResponse,
        Heartbeat => Heartbeat,
        HelloRequest => HelloRequest,
        InboxAck => InboxAck,
        InboxCountsResponse => InboxCountsResponse,
        InboxListResponse => InboxListResponse,
        InboxRead => InboxRead,
        InboxReadParams => InboxReadParams,
        InboxReadResult => InboxReadResult,
        Interrupted => Interrupted,
        LegacyParams => Value,
        LegacyResult => Value,
        LocalRepair => LocalRepair,
        MemoryCandidatesParams => MemoryCandidatesParams,
        MemoryCandidatesResponse => MemoryCandidatesResponse,
        NegotiatedHello => NegotiatedHello,
        NotifyAck => NotifyAck,
        Overflow => Overflow,
        PlanDiffParams => PlanDiffParams,
        PlanDiffResponse => PlanDiffResponse,
        PlanFrontierResponse => PlanFrontierResponse,
        PortfolioParams => PortfolioParams,
        PortfolioResponse => PortfolioResponse,
        PromptAccepted => PromptAccepted,
        ReadParams => ReadParams,
        ReceiptReadParams => ReceiptReadParams,
        ReceiptResponse => ReceiptResponse,
        ReceiptsListParams => ReceiptsListParams,
        ReceiptsListResponse => ReceiptsListResponse,
        RecoveryProposal => RecoveryProposal,
        ReturnViewResponse => ReturnViewResponse,
        ServerRevoked => ServerRevoked,
        SessionAck => SessionAck,
        SessionCompact => SessionCompact,
        SessionCompacted => SessionCompacted,
        SessionGetResponse => SessionGetResponse,
        SessionHandoff => SessionHandoff,
        SessionHandoffResult => SessionHandoffResult,
        SessionInterrupt => SessionInterrupt,
        SessionMessagesResponse => SessionMessagesResponse,
        SessionPrompt => SessionPrompt,
        SessionRecover => SessionRecover,
        SessionRecoverResult => SessionRecoverResult,
        SessionReadParams => SessionReadParams,
        SessionsListResponse => SessionsListResponse,
        Shutdown => Shutdown,
        SubPmTreeResponse => SubPmTreeResponse,
        SubscribeParams => SubscribeParams,
        UiError => UiError,
        VersionApplied => VersionApplied,
        WorkCommandRequest => WorkCommandRequest,
        WorkForegroundView => WorkForegroundView,
        WorkHeaderResponse => WorkHeaderResponse,
        WorkReadParams => WorkReadParams,
    }
}

fn example_event(name: &str, payload: Value, work: bool) -> Value {
    let work_uid = if work { "w_01" } else { "" };
    let contract = if work { "contract_01" } else { "" };
    json!({
        "v":1,"schema_version":3,"kind":"event","type":name,"work_uid":work_uid,
        "contract_hash":contract,"revision":0,"owner_epoch":0,"seq":0,"watermark":0,
        "origin":"srv","ids":[],"invalidates":[],"evidence_refs":[],"payload":payload,
        "trace_id":"tr_example"
    })
}

fn method_examples() -> Vec<Value> {
    let mut frames = Vec::new();
    for (i, (name, spec)) in entries(&manifest()["methods"]).enumerate() {
        let id = if spec["access"] == "server" {
            format!("srv-{i}")
        } else {
            format!("c-{i}")
        };
        let legacy = spec["legacy"] == true;
        let mut params = sample(&definitions()[spec["request"].as_str().unwrap()]);
        match name {
            "hello" => {
                params["protocol"] = json!({"min":1,"max":1});
                params["protocol_schema"] = json!({"min":3,"max":3});
            }
            "evidence.preview" => params["view"]["max_bytes"] = json!(4096),
            _ => {}
        }
        let request = if legacy && spec["disabled"] != true {
            json!({"type":name,"id":id})
        } else {
            json!({"v":1,"id":id,"method":name,"params":params})
        };
        frames.push(request);
        let response = if spec["disabled"] == true {
            json!({"v":1,"id":id,"error":ProtocolError::with_data(
                ErrorCode::DeprecatedMethod,
                json!({"replaced_by":spec["replaced_by"]})
            )})
        } else if spec["deferred"] == true {
            json!({"v":1,"id":id,"error":ProtocolError::new(ErrorCode::FeatureDeferred)})
        } else if legacy {
            json!({"type":"response","command":name,"success":true,"id":id})
        } else {
            let result = if name == "hello" {
                let mut result = sample(&definitions()["HelloResponse"]);
                result["limits"] = json!(Limits::default());
                result["effective_limits"] = json!(Limits::default());
                result
            } else {
                sample(&definitions()[spec["response"].as_str().unwrap()])
            };
            json!({"v":1,"id":id,"result":result})
        };
        frames.push(response);
    }
    frames
}

fn jsonl(frames: &[Value]) -> String {
    frames
        .iter()
        .map(|frame| encode_frame(frame).unwrap())
        .collect()
}

#[test]
fn protocol_methods_and_events_have_fixtures() {
    let frames = method_examples();
    let methods = manifest()["methods"].as_object().unwrap();
    check_generated("fixtures/methods/methods.jsonl", &jsonl(&frames));
    assert_eq!(frames.len(), methods.len() * 2);
    let access = unrestricted_access();
    let (pairs, _) = frames.as_chunks::<2>();
    for ((name, spec), [request, response]) in methods.iter().zip(pairs) {
        assert_eq!(&request["id"], &response["id"]);
        if request.get("v").is_none() {
            assert_eq!(&request["type"], name);
            assert_eq!(&response["command"], name);
            continue;
        }
        assert!(matches!(
            Frame::decode(request.clone()).unwrap(),
            Frame::Request(_)
        ));
        assert_eq!(&request["method"], name);
        let request_name = spec["request"].as_str().unwrap();
        assert!(
            conforms(&request["params"], &definitions()[request_name]),
            "{name}"
        );
        assert_rust_shape(request_name, &request["params"]);
        if response.get("error").is_some() {
            assert!(matches!(
                Frame::decode(response.clone()).unwrap(),
                Frame::Response(Response::Error(_))
            ));
            let error = access.authorize(name).unwrap_err();
            assert_eq!(json!(error), response["error"]);
        } else {
            assert!(matches!(
                Frame::decode(response.clone()).unwrap(),
                Frame::Response(Response::Result(_))
            ));
            let name = spec["response"].as_str().unwrap();
            assert!(
                conforms(&response["result"], &definitions()[name]),
                "{name}"
            );
            assert_rust_shape(name, &response["result"]);
        }
    }
    let frames: Vec<_> = entries(&manifest()["events"])
        .map(|(name, entry)| {
            let payload = sample(&definitions()[entry["payload"].as_str().unwrap()]);
            example_event(name, payload, entry["scope"] == "work")
        })
        .collect();
    check_generated("fixtures/methods/events.jsonl", &jsonl(&frames));
    for event in frames {
        let spec = &manifest()["events"][event["type"].as_str().unwrap()];
        let name = spec["payload"].as_str().unwrap();
        assert!(conforms(&event["payload"], &definitions()[name]));
        assert_rust_shape(name, &event["payload"]);
        assert!(matches!(Frame::decode(event).unwrap(), Frame::Event(_)));
    }
}

#[test]
fn envelope_event_required_fields() {
    let good = example_event("future.unknown", json!(null), false);
    assert_eq!(ENVELOPE_EVENT_FIELDS, 15);
    assert_eq!(good.as_object().unwrap().len(), ENVELOPE_EVENT_FIELDS + 1);
    for name in EVENT_FIELDS.into_iter().chain(["v"]) {
        let mut missing = good.clone();
        missing.as_object_mut().unwrap().shift_remove(name);
        assert!(
            !conforms(&missing, &definitions()["EventEnvelope"]),
            "{name}"
        );
        assert_eq!(
            Frame::decode(missing),
            Err(ErrorCode::InvalidParams),
            "{name}"
        );
    }
    let mut huge = good.clone();
    huge["seq"] = json!(MAX_SAFE_SEQ);
    assert!(Frame::decode(huge.clone()).is_ok());
    huge["seq"] = json!(MAX_SAFE_SEQ + 1);
    assert_eq!(Frame::decode(huge), Err(ErrorCode::UnsupportedSchema));
    let mut unknown_kind = good.clone();
    unknown_kind["kind"] = json!("other");
    assert_eq!(
        Frame::decode(unknown_kind),
        Err(ErrorCode::UnsupportedSchema)
    );
    let mut bad = good;
    bad["contract_hash"] = json!("wrong_scope");
    assert_eq!(Frame::decode(bad), Err(ErrorCode::InvalidParams));
}

#[test]
fn command_result_error_envelope_shapes() {
    let request = json!({"v":1,"id":"a","method":"read","params":{}});
    let result = json!({"v":1,"id":"a","result":null});
    let error = json!({"v":1,"id":"a","error":ProtocolError::new(ErrorCode::InvalidParams)});
    for (frame, shape) in [
        (&request, "Request"),
        (&result, "ResultResponse"),
        (&error, "ErrorResponse"),
    ] {
        let definition = &definitions()[shape];
        assert!(conforms(frame, definition));
        assert!(Frame::decode(frame.clone()).is_ok());
        for field in definition["required"].as_array().unwrap() {
            let mut missing = frame.clone();
            missing
                .as_object_mut()
                .unwrap()
                .shift_remove(field.as_str().unwrap());
            assert_eq!(Frame::decode(missing), Err(ErrorCode::InvalidParams));
        }
    }
    assert_eq!(
        Frame::decode(json!({"v":1,"id":"x","kind":"result","result":0,"error":error["error"]})),
        Err(ErrorCode::InvalidParams)
    );
    for code in ErrorCode::ALL {
        let frame = json!({"v":1,"id":"x","error":ProtocolError::new(*code)});
        let Frame::Response(Response::Error(response)) = Frame::decode(frame).unwrap() else {
            panic!("expected error");
        };
        assert_eq!(&response.error.code, code);
    }
}

#[test]
fn framing_edge_cases_and_byte_stability() {
    let mut parser = FramingParser::default();
    assert!(parser.push(b"\n\r\n").is_empty());
    assert!(parser.push(b"{\"x\":\"\xe4").is_empty());
    assert_eq!(parser.push(b"\xb8\xad\"}\r"), []);
    assert_eq!(
        parser.push(b"\n{}\n{\"b\":2}\n"),
        [Ok(json!({"x":"中"})), Ok(json!({})), Ok(json!({"b":2}))]
    );
    assert_eq!(
        parser.push(b"{\"x\":\"\xff\"}\n{\0}\nnull\n"),
        [const { Err(ErrorCode::InvalidParams) }; 3]
    );
    assert!(parser.push(b"{\"incomplete\":").is_empty());
    assert_eq!(parser.finish(), Err(ErrorCode::InvalidParams));
    assert_eq!(parser.finish(), Ok(()));
    let bytes =
        encode_frame(&json!({"b":1e21,"10":-0.0,"2":1e-7,"01":MAX_SAFE_SEQ,"x":"中"})).unwrap();
    assert_eq!(
        bytes,
        "{\"2\":1e-7,\"10\":0,\"b\":1e+21,\"01\":9007199254740991,\"x\":\"中\"}\n"
    );
}

#[test]
fn framing_boundaries_and_recovery() {
    for bytes in [
        MAX_LINE_BYTES - 1,
        MAX_LINE_BYTES,
        MAX_LINE_BYTES + 1,
        9 * 1024 * 1024,
    ] {
        let mut parser = FramingParser::default();
        let mut line = b"{\"x\":\"".to_vec();
        line.resize(bytes - 2, b'x');
        line.extend_from_slice(b"\"}\r\n{}\n");
        let frames = parser.push(&line);
        assert_eq!(frames.len(), 2);
        if bytes <= MAX_LINE_BYTES {
            assert!(frames[0].is_ok());
        } else {
            assert_eq!(frames[0], Err(ErrorCode::LineTooLong));
        }
        assert_eq!(frames[1], Ok(json!({})));
        assert_eq!(parser.finish(), Ok(()));
    }
}

fn unrestricted_access() -> MethodAccess<'static> {
    MethodAccess {
        ledger_schema: 3,
        negotiated_schema: 3,
        capabilities: &[
            Capability::Read,
            Capability::Control,
            Capability::Administer,
        ],
        contract_matches: true,
        legacy_write: false,
    }
}

#[test]
fn schema_v4_is_read_only() {
    let access = MethodAccess {
        ledger_schema: 4,
        ..unrestricted_access()
    };
    for (name, spec) in entries(&manifest()["methods"]) {
        if ["control", "administer"]
            .iter()
            .any(|kind| &spec["access"] == kind)
            && spec["deprecated"] != true
        {
            assert_eq!(
                access.authorize(name).unwrap_err().code,
                ErrorCode::UnsupportedSchema,
                "{name}"
            );
        }
    }
    for name in [
        "work.header",
        "sessions.list",
        "config.get",
        "auth.status",
        "auth.renew",
    ] {
        access.authorize(name).unwrap();
    }
    let mismatch = MethodAccess {
        contract_matches: false,
        ..unrestricted_access()
    };
    assert_eq!(
        mismatch.authorize("work.command").unwrap_err().code,
        ErrorCode::UnsupportedSchema
    );
    assert!(mismatch.authorize("work.header").is_ok());
    let read_only = MethodAccess {
        capabilities: &[Capability::Read],
        ..unrestricted_access()
    };
    assert_eq!(
        read_only.authorize("session.prompt").unwrap_err().code,
        ErrorCode::CapabilityDenied
    );
    assert_eq!(
        read_only.authorize("missing").unwrap_err().code,
        ErrorCode::MethodNotFound
    );
}

#[test]
fn legacy_surface_and_deprecated_methods() {
    let legacy = MethodAccess {
        negotiated_schema: 1,
        ..unrestricted_access()
    };
    for method in ["work.accept", "work.reject", "work.verify"] {
        for access in [legacy, unrestricted_access()] {
            let error = access.authorize(method).unwrap_err();
            assert_eq!(error.code, ErrorCode::DeprecatedMethod);
            assert_eq!(
                error.data.unwrap()["replaced_by"],
                manifest()["methods"][method]["replaced_by"]
            );
        }
    }
    assert_eq!(
        legacy.authorize("foreground.snapshot").unwrap_err().code,
        ErrorCode::UnsupportedSchema
    );
    assert!(legacy.authorize("get_messages").is_ok());
    for method in ["list_checkpoints", "preview_checkpoint"] {
        assert!(legacy.authorize(method).is_ok());
    }
    assert_eq!(
        legacy.authorize("restore_checkpoint").unwrap_err().code,
        ErrorCode::UnsupportedSchema
    );
    assert_eq!(
        legacy.authorize("prompt").unwrap_err().code,
        ErrorCode::UnsupportedSchema
    );
}

#[test]
fn hello_negotiation_and_limit_clamping() {
    let mut request: HelloRequest = serde_json::from_value(json!({
        "protocol":{"min":1,"max":1},"protocol_schema":{"min":3,"max":4},
        "client":{"purpose":"test","locale":"es"},"features":["foreground.v3","unknown"],
        "limits":{"max_line_bytes":1000,"max_in_flight":128,"heartbeat_ms":5000,
                  "approval_ttl_ms":{"min":60000,"default":120000,"max":300000}}
    }))
    .unwrap();
    let mut server: HelloResponse =
        serde_json::from_value(sample(&definitions()["HelloResponse"])).unwrap();
    server.limits = Limits::default();
    server.features = vec!["foreground.v3".into(), "detail.read".into()];
    server.capabilities = Capability::ALL.to_vec();
    server.work_ledger_schema = 4;
    let mut handshake = Handshake::default();
    assert_eq!(
        handshake.require_initialized(),
        Err(ErrorCode::NotInitialized)
    );
    let NegotiatedHello::Current(result) = handshake.negotiate(&request, server.clone()).unwrap()
    else {
        panic!("expected v3 hello");
    };
    assert_eq!(result.protocol_schema, 3);
    assert_eq!(result.effective_limits.max_line_bytes, 1000);
    assert_eq!(result.effective_limits.max_in_flight, 64);
    assert_eq!(result.effective_limits.heartbeat_ms, 5000);
    assert_eq!(result.effective_limits.approval_ttl_ms.default, 120_000);
    assert_eq!(
        result.effective_limits.event_retention,
        Limits::default().event_retention
    );
    assert_eq!(result.locale, "en");
    assert_eq!(result.features, ["foreground.v3"]);
    assert_eq!(result.capabilities, [Capability::Read]);
    assert!(handshake.require_initialized().is_ok());
    assert_eq!(
        handshake
            .negotiate(&request, server.clone())
            .unwrap_err()
            .code,
        ErrorCode::AlreadyInitialized
    );
    request.protocol_schema = Some(VersionRange { min: 4, max: 4 });
    assert_eq!(
        Handshake::default()
            .negotiate(&request, server.clone())
            .unwrap_err()
            .code,
        ErrorCode::ProtocolVersion
    );
    request.protocol_schema = None;
    let NegotiatedHello::Legacy(legacy) = Handshake::default().negotiate(&request, server).unwrap()
    else {
        panic!("expected legacy hello");
    };
    assert_eq!(legacy.schema_version, 1);
    assert!(legacy.legacy_projection);
    let line = encode_frame(&legacy).unwrap();
    assert_eq!(
        line,
        concat!(
            "{\"protocol\":1,\"server\":{\"name\":\"example\",\"version\":\"example\",\"build\":\"example\"},",
            "\"limits\":{\"max_line_bytes\":1000,\"max_in_flight\":64,\"heartbeat_ms\":5000,\"approval_ttl_ms\":120000},",
            "\"schema_version\":1,\"legacy_projection\":true}\n"
        )
    );
}

#[test]
fn focus_params_are_required_and_identity_is_connection_owned() {
    for method in ["focus.use", "focus.renew", "focus.release"] {
        for params in [
            json!({"work_uid":"w"}),
            json!({"work_uid":"w","expected_focus_epoch":null}),
            json!({"work_uid":"w","expectedFocusEpoch":0}),
            json!({"work_uid":"w","expected_focus_epoch":0,"client_id":"spoof"}),
        ] {
            let request = Request {
                v: 1,
                id: "1".into(),
                method: method.into(),
                params: params.as_object().unwrap().clone(),
            };
            let result = match method {
                "focus.use" => request.decode_params::<FocusUse>().map(|_| ()),
                "focus.renew" => request.decode_params::<FocusRenew>().map(|_| ()),
                _ => request.decode_params::<FocusRelease>().map(|_| ()),
            };
            assert_eq!(result, Err(ErrorCode::InvalidParams));
        }
    }
}

#[test]
fn four_leases_are_independent() {
    let mut focus = FocusLease::default();
    let first = focus
        .apply(
            "a",
            &FocusUse {
                work_uid: "w".into(),
                expected_focus_epoch: 0,
                idempotency_key: None,
            },
            true,
            0,
        )
        .unwrap();
    let conflict = focus
        .apply(
            "b",
            &FocusUse {
                work_uid: "x".into(),
                expected_focus_epoch: first.focus_epoch,
                idempotency_key: None,
            },
            true,
            1,
        )
        .unwrap_err();
    assert_eq!(conflict.code, ErrorCode::Conflict);
    assert_eq!(conflict.data.unwrap()["current"]["owner_client_id"], "a");
    let mut attention = AttentionLease::new("att".into());
    let mut claim = AttentionClaim {
        request_id: "att".into(),
        claim_epoch: None,
        idempotency_key: None,
    };
    let initial = attention.claim("b", &claim, 0).unwrap();
    claim.claim_epoch = Some(initial.claim_epoch);
    let renewed = attention
        .claim("b", &claim, ATTENTION_HEARTBEAT_MS)
        .unwrap();
    assert_eq!(
        renewed.expires_at_ms,
        ATTENTION_HEARTBEAT_MS + ATTENTION_TTL_MS
    );

    let mut approval = ApprovalGate::new("ap".into(), 100_000);
    let mut decision = ApprovalDecide {
        approval_id: "ap".into(),
        decision_seq: 0,
        decision: ApprovalDecision::Deny,
        scope: None,
        reason: None,
        idempotency_key: None,
    };
    let result = approval.decide(&decision, 1).unwrap();
    assert_eq!(result.decision_seq, 1);
    assert_eq!(result.status, ApprovalState::Denied);
    assert_eq!(approval.decide(&decision, 2).unwrap(), result);
    decision.decision = ApprovalDecision::AllowOnce;
    assert_eq!(
        approval.decide(&decision, 3).unwrap_err().code,
        ErrorCode::Conflict
    );
    let mut expected: AcceptanceKey =
        serde_json::from_value(sample(&definitions()["AcceptanceKey"])).unwrap();
    let current = expected.clone();
    expected.epoch += 1;
    assert_eq!(
        check_acceptance_key(&expected, &current)
            .unwrap_err()
            .data
            .unwrap()["current_key"],
        json!(current)
    );
    assert!(check_acceptance_key(&current, &current).is_ok());

    assert_eq!(
        focus
            .release(
                "a",
                &FocusRelease {
                    expected_focus_epoch: first.focus_epoch,
                    idempotency_key: None
                },
                50_000
            )
            .unwrap()
            .focus_epoch,
        first.focus_epoch
    );
    let response = AttentionResponse {
        request_id: "att".into(),
        claim_epoch: initial.claim_epoch,
        outcome: AttentionOutcome::Answer,
        answer: Some("answer".into()),
        idempotency_key: None,
    };
    assert_eq!(
        attention.respond("a", &response, 51_000),
        Err(ErrorCode::StaleClaim)
    );
    assert!(attention.respond("b", &response, 51_000).is_ok());
    assert_eq!(
        attention.respond("b", &response, 52_000),
        Err(ErrorCode::StaleClaim)
    );
    let second = focus
        .apply(
            "b",
            &FocusUse {
                work_uid: "w".into(),
                expected_focus_epoch: first.focus_epoch,
                idempotency_key: None,
            },
            true,
            52_000,
        )
        .unwrap();
    assert_eq!(second.focus_epoch, first.focus_epoch + 1);
    assert_eq!(second.lease_expires_at_ms, 52_000 + FOCUS_TTL_MS);
    assert_eq!(
        focus
            .check("b", second.focus_epoch, second.lease_expires_at_ms)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
}

#[test]
fn independent_acknowledgements_and_read_projections() {
    let mut acks = Acknowledgements::default();
    acks.ack_inbox(InboxAck {
        ids: vec!["a".into()],
        dedup_key: None,
        idempotency_key: None,
    });
    assert_eq!(acks.inbox_status("a"), (false, true));
    assert!(!acks.notification_has("a", NotificationFact::Seen));
    acks.read_inbox(kiana_session_core::work_protocol::commands::InboxRead {
        ids: vec!["b".into()],
        dedup_key: None,
        idempotency_key: None,
    });
    assert_eq!(acks.inbox_status("b"), (true, false));
    let ack = NotifyAck {
        id: "a".into(),
        fact: NotificationFact::Seen,
        idempotency_key: None,
    };
    assert!(acks.ack_notification(ack.clone()));
    assert!(!acks.ack_notification(ack));
    assert!(!acks.notification_has("a", NotificationFact::Dismissed));
    assert_eq!(acks.receipt_read_at("a", "c"), None);
    acks.read_receipt(ReadReceipt {
        receipt_id: "a".into(),
        client_id: "c".into(),
        read_at_ms: 1,
    });
    assert_eq!(acks.receipt_read_at("a", "c"), Some(1));
    assert_eq!(acks.inbox_status("a"), (false, true));

    let read = ReadParams {
        limit: Some(201),
        cursor: Some("opaque".into()),
        etag: None,
        as_of_seq: Some(5),
    };
    assert_eq!(read.effective_limit(20), 200);
    assert_eq!(
        read.check_retention(6).unwrap_err().code,
        ErrorCode::RetentionExpired
    );
    assert!(read.check_retention(5).is_ok());
    assert_eq!(
        BudgetThreshold::for_usage(50, Some(100)),
        BudgetThreshold::Half
    );
    assert_eq!(
        BudgetThreshold::for_usage(80, Some(100)),
        BudgetThreshold::NearLimit
    );
    assert_eq!(
        BudgetThreshold::for_usage(100, Some(100)),
        BudgetThreshold::Exhausted
    );
    let preview = PreviewRequest::Text { max_bytes: 4097 };
    assert_eq!(preview.validate(false), Err(ErrorCode::InvalidParams));
    assert!(preview.validate(true).is_ok());
    assert_eq!(
        PreviewRequest::Pdf { max_pages: 33 }.validate(false),
        Err(ErrorCode::InvalidParams)
    );
    assert_eq!(
        definitions()["ReturnView"]["required"],
        json!([
            "work",
            "objective",
            "acceptance",
            "unseen_receipts",
            "stale_facts",
            "generated_at_ms"
        ])
    );
    assert_eq!(
        definitions()["ReturnView"]["properties"]
            .as_object()
            .unwrap()
            .len(),
        7
    );
    assert_eq!(
        definitions()["Receipt"]["properties"]
            .as_object()
            .unwrap()
            .len(),
        12
    );
    assert_eq!(
        definitions()["ApprovalBinding"]["properties"]
            .as_object()
            .unwrap()
            .len(),
        16
    );
}

#[test]
fn ui_error_eight_fields_and_recovery_actions() {
    let mut errors: Vec<_> = EmptyReason::ALL
        .iter()
        .map(|reason| reason.ui_error("tr_ui".into()))
        .collect();
    let mut commands = HashSet::new();
    for error in &errors {
        assert_eq!(error.state, UiState::Empty);
        assert!(commands.insert(&error.suggested_action.as_ref().unwrap().command));
        assert_eq!(error.message_key, message_key("EmptyReason", &error.reason));
    }
    for (state, reason) in [
        (UiState::Error, "invalid_params"),
        (UiState::Error, "unsupported_state"),
        (UiState::Error, "not_found"),
        (UiState::Offline, "offline"),
        (UiState::Expired, "stale_claim"),
        (UiState::Conflict, "conflict"),
        (UiState::Error, "rate_limited"),
    ] {
        errors.push(UiError {
            state,
            reason: reason.into(),
            message_key: message_key("UiErrorReason", reason).into(),
            message_args: vec![
                MessageArg::Text("w_01".into()),
                MessageArg::Number(1.into()),
                MessageArg::Boolean(false),
                MessageArg::Null(()),
            ],
            doc_url: None,
            trace_id: "tr_ui".into(),
            retry_after_ms: (reason == "rate_limited").then_some(1000),
            suggested_action: Some(SuggestedAction {
                command: "hello".into(),
                label_key: "action.reconnect".into(),
            }),
        });
    }
    assert_eq!(errors.len(), 12);
    let values = json!(errors);
    for value in values.as_array().unwrap() {
        assert_eq!(value.as_object().unwrap().len(), 8);
        assert!(conforms(value, &definitions()["UiError"]));
    }
    check_generated(
        "fixtures/ui-contract/errors.json",
        &format!("{}\n", stringify(&values)),
    );
    let recovery: Vec<_> = RecoveryAction::ALL
        .iter()
        .map(|action| RecoveryProposal {
            action: *action,
            reversibility: match action {
                RecoveryAction::Abandon | RecoveryAction::RestoreWorkspace => {
                    Reversibility::Irreversible
                }
                _ => Reversibility::Unknown,
            },
            scope: vec!["w_01".into()],
            confirmations: if *action == RecoveryAction::RestoreWorkspace {
                2
            } else {
                1
            },
            message_key: message_key("RecoveryAction", action.as_str()).into(),
            message_args: vec![],
        })
        .collect();
    assert_eq!(recovery.len(), 9);
    let values = json!(recovery);
    for value in values.as_array().unwrap() {
        assert!(conforms(value, &definitions()["RecoveryProposal"]));
    }
    check_generated(
        "fixtures/ui-contract/recovery.json",
        &format!("{}\n", stringify(&values)),
    );
}

#[test]
fn security_and_message_key_registry() {
    let text = "plain\x1b[31m red\x1b[0m \x1b]52;c;clipboard\x07title\u{202e} tail";
    assert_eq!(sanitize_text(text, &[]), "plain red title tail");
    assert_eq!(
        sanitize_text(
            "prefix fixture-secret suffix",
            &["fixture-secret", "fixture"]
        ),
        "prefix [redacted] suffix"
    );
    assert_eq!(sanitize_text("Bearer fixture-secret", &[]), "[redacted]");
    assert_eq!(
        sanitize_text("x\u{009d}52;c;hidden\u{009c}y\u{2067}z", &[]),
        "xyz"
    );
    let mut value = json!({"message_args":["token=fixture-secret","value"],"password":"fixture-secret","nested":{"bg_color":"red","safe":"yes"}});
    sanitize_display(&mut value, &[]);
    assert_eq!(
        value,
        json!({"message_args":["[redacted]","value"],"nested":{"safe":"yes"}})
    );
    assert!(has_no_color_fields(manifest()));
    assert_eq!(
        encode_frame(&json!({"color":"bad"})),
        Err(ErrorCode::InvalidParams)
    );
    macro_rules! check_enums {
        ($($kind:ident),+ $(,)?) => {
            $(
                let values = json!($kind::ALL);
                assert_eq!(manifest()["enums"][stringify!($kind)], values);
                assert_eq!(definitions()[stringify!($kind)]["enum"], values);
            )+
        };
    }
    check_enums!(
        AcceptanceDecider,
        AcceptanceReason,
        ApprovalDecision,
        ApprovalState,
        AttentionOutcome,
        BudgetThreshold,
        Capability,
        ClientPurpose,
        CompileItemState,
        CompileStrategy,
        ConnectorState,
        DetailKind,
        EmptyReason,
        ErrorCode,
        EventKind,
        EvidenceStatus,
        EvidenceVerdict,
        FactState,
        FindingSeverity,
        FocusKind,
        ForegroundEventType,
        GateOutcome,
        InboxKind,
        LinkResolution,
        MemoryCandidateState,
        MustNotChangeKind,
        NotificationFact,
        PlanNodeState,
        ReceiptStatus,
        RecoveryAction,
        ReplayEffect,
        ReplayState,
        Reversibility,
        RiskLevel,
        RoutingStrategy,
        RunState,
        TerminalOutcome,
        UiState,
        Verdict,
        WorkCommand,
        WorkLifecycle,
        WriteState,
    );
    for (name, values) in entries(&manifest()["enums"]) {
        let keys = &manifest()["message_keys"][name];
        assert_eq!(
            keys.as_object().unwrap().len(),
            values.as_array().unwrap().len()
        );
        for value in values.as_array().unwrap() {
            let key = message_key(name, value.as_str().unwrap());
            assert_ne!(key, "state.unsupported");
            assert!(key.contains('.'));
        }
    }
    assert_eq!(
        message_key("GateOutcome", "FutureAccept"),
        "state.unsupported"
    );
}

#[test]
fn deep_link_resolution_is_read_only() {
    let uri = "kiana://w/w_01/r/r_01?n=n_01&a=&v=v3&as_of=17";
    for resolution in LinkResolution::ALL {
        let (value, selected) = resolve_link(uri, |link| {
            assert_eq!(link.as_of_seq, Some(17));
            assert_eq!(link.work_uid, "w_01");
            *resolution
        });
        assert_eq!(value, *resolution);
        assert_eq!(selected.is_some(), *resolution == LinkResolution::Valid);
    }
    for invalid in [
        "https://w/w_01/r/r_01",
        "kiana://w/../r/r_01",
        "kiana://w/w/r/r?command=run",
        "kiana://w/w/r/r?as_of=9007199254740992",
        "kiana://w/w/r/r?n=x&n=y",
        "kiana://w/w/r/r?token=x",
        "kiana://w/w/r/r%2fescape",
    ] {
        assert_eq!(
            resolve_link(invalid, |_| panic!("invalid link was looked up")),
            (LinkResolution::NotFound, None)
        );
    }
}

#[test]
fn legacy_manifest_agrees_with_rpc_sources_and_goldens() {
    let rpc_types = include_str!("../../kiana-server/src/rpc_types/command_type.rs");
    let literals: Vec<_> = rpc_types
        .split("impl RpcCommandType {")
        .nth(1)
        .unwrap()
        .split("impl std::fmt::Display")
        .next()
        .unwrap()
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            line.starts_with("RpcCommandType::")
                .then(|| line.split('"').nth(1))
                .flatten()
        })
        .collect();
    let surface = &manifest()["legacy_surface"];
    assert_eq!(surface["typed_methods"], json!(literals));
    let rpc_mode = include_str!("../../kiana-server/src/rpc_mode/server/commands/mod.rs");
    let mut aliases = Vec::new();
    let work_methods: Vec<_> = rpc_mode
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("\"work.") && line.contains("=>"))
        .map(|line| {
            let pattern = line.split("=>").next().unwrap_or(line);
            let mut literals = pattern.split('"').skip(1).step_by(2);
            let primary = literals.next().unwrap();
            aliases.extend(literals.map(|alias| (alias, primary)));
            primary
        })
        .collect();
    let active_work_dispatch: Vec<_> = surface["work_dispatch"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|name| {
            let method = name.as_str().unwrap();
            manifest()["methods"][method]["disabled"].as_bool() != Some(true)
        })
        .cloned()
        .collect();
    assert_eq!(Value::Array(active_work_dispatch), json!(work_methods));
    for disabled in surface["work_dispatch"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|name| {
            let method = name.as_str()?;
            (manifest()["methods"][method]["disabled"].as_bool() == Some(true)).then_some(method)
        })
    {
        assert!(
            !work_methods.contains(&disabled),
            "disabled legacy method {disabled} must not have an active work dispatch arm"
        );
    }
    assert_eq!(aliases, [("work.deny", "work.approve")]);
    for (alias, primary) in aliases {
        assert_eq!(surface["aliases"][alias], primary);
    }

    for goldens in [
        include_str!("../../kiana-server/tests/fixtures/rpc_client/command_bodies.json"),
        include_str!("../../kiana-server/tests/fixtures/rpc_server/records.json"),
    ] {
        let parsed: Value = serde_json::from_str(goldens).unwrap();
        for (_, literal) in entries(&parsed) {
            let raw = literal.as_str().unwrap();
            let frame: Value = serde_json::from_str(raw).unwrap();
            assert_eq!(stringify(&frame), raw);
        }
    }
}

#[test]
fn dynamic_contract_projections_roundtrip_and_validate() {
    let goal = json!({
        "objective":"deliver_01","intent_revision":4,"must_not":[
            {"constraint_id":"rule_01","intent_revision":1,"change":"active","constraint":"protect_01"},
            {"constraint_id":"rule_01","intent_revision":4,"change":"tombstone","constraint":null}
        ]
    });
    assert_rust_shape("GoalContract", &goal);
    let conflict = json!({"verdict":"SpecTestConflict","gate_outcome":"SpecTestConflict",
        "spec_test_conflict":{"frozen_clause_refs":["rule_01"],"reproduction_evidence_refs":["ev_01"]}});
    assert_rust_shape("AcceptanceView", &conflict);
    let view: AcceptanceView = serde_json::from_value(conflict.clone()).unwrap();
    assert!(view.validate().is_ok());
    let mut missing = conflict;
    missing["spec_test_conflict"]["frozen_clause_refs"] = json!([]);
    let view: AcceptanceView = serde_json::from_value(missing).unwrap();
    assert_eq!(view.validate(), Err(ErrorCode::InvalidParams));

    for strategy in CompileStrategy::ALL {
        let report = json!({
            "work_uid":"w_01","run_id":"r_01","strategy":strategy,"cached_input_tokens":100,
            "uncached_input_tokens":22,"thinking_reserve":12,"concord":{"fresh":1,"patched":2,"suppressed":3},
            "invalidation_counts":{"checked":9,"invalidated":2},
            "items":[{"id":"att_01","state":"Unknown","reason":"source_unavailable"}]
        });
        assert_rust_shape("CompileReport", &report);
        let report: CompileReport = serde_json::from_value(report).unwrap();
        assert_eq!(report.items[0].state, CompileItemState::Unknown.into());
    }
    let etag = json!({"not_modified":true,"as_of_seq":7,"etag":"tag_07"});
    let page: ReceiptsListResponse = serde_json::from_value(etag.clone()).unwrap();
    assert!(matches!(page, ReadPageResult::NotModified(_)));
    let view: WorkHeaderResponse = serde_json::from_value(etag).unwrap();
    assert!(matches!(view, ReadResult::NotModified(_)));
}

#[test]
fn evidence_paths_and_wire_display_sanitization() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let file = workspace.join("sample.txt");
    fs::write(&file, "example").unwrap();
    fs::write(temp.path().join("external.txt"), "example").unwrap();
    assert_eq!(evidence_path(&workspace, "sample.txt"), Ok(file));
    for path in [
        "../external.txt",
        "/external.txt",
        "file://sample.txt",
        "\\\\host\\sample.txt",
        "missing",
    ] {
        assert_eq!(evidence_path(&workspace, path), Err(ErrorCode::NotFound));
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            temp.path().join("external.txt"),
            workspace.join("linked.txt"),
        )
        .unwrap();
        assert_eq!(
            evidence_path(&workspace, "linked.txt"),
            Err(ErrorCode::NotFound)
        );
    }
    let hostile = json!({"id":"a","result":{"message_args":["work-task-card","token: \"two words\"","value\u{202e}"],
                                            "client_secret":"declared_secret","nested_color":"red"},"v":1});
    let encoded = encode_display_frame(&hostile, &["declared_secret"]).unwrap();
    assert_eq!(
        encoded,
        "{\"id\":\"a\",\"result\":{\"message_args\":[\"work-task-card\",\"[redacted]\",\"value\"]},\"v\":1}\n"
    );
}
