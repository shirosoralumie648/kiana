use std::cell::{Cell, RefCell};

use async_trait::async_trait;
use kiana_rpc_print::v3_control::traits::{
    Clock, DispatchStage, Mutation, ProtocolResult, ReadData, RequestContext, check_cancelled,
    wire_error,
};
use kiana_rpc_print::v3_control::{
    AcceptanceSink, ApprovalSink, Connection, ForegroundSource, V3Dispatcher, WorkCommandSink,
};
use kiana_session_core::work_protocol::{
    SCHEMA_VERSION,
    commands::{ApprovalCas, ApprovalDecide, WorkCommandRequest},
    envelope::{EVENT_FIELDS, Frame, Request},
    errors::{EmptyReason, ErrorCode, UiError},
    foreground::ForegroundSnapshot,
    hello::Limits,
    manifest,
    partitions::{
        BudgetThreshold, READ_METHOD_COUNT, READ_PARTITION_COUNT, WorkHeader, evidence_path,
    },
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct FakeClock(Cell<u64>);

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.get()
    }
}

struct Domain {
    schema: u32,
    cancel_at: Cell<Option<DispatchStage>>,
    writes: Cell<usize>,
    stages: RefCell<Vec<DispatchStage>>,
}

impl Domain {
    fn new(schema: u32) -> Self {
        Self {
            schema,
            cancel_at: Cell::new(None),
            writes: Cell::new(0),
            stages: RefCell::new(Vec::new()),
        }
    }
}

fn header() -> WorkHeader {
    serde_json::from_value(json!({
        "work_uid":"w", "revision":1, "owner_epoch":1, "contract_hash":"contract",
        "lifecycle":"Open", "reference":"w",
        "goal_contract":{"objective":"goal","intent_revision":2,"must_not":[
            {"constraint_id":"c","intent_revision":2,"change":"active","constraint":"frozen"}
        ]},
    }))
    .unwrap()
}

#[async_trait(?Send)]
impl ForegroundSource for &Domain {
    fn session_id(&self) -> String {
        "s".into()
    }

    async fn ledger_schema(&self) -> ProtocolResult<u32> {
        Ok(self.schema)
    }

    async fn checkpoint(
        &self,
        stage: DispatchStage,
        token: &CancellationToken,
    ) -> ProtocolResult<()> {
        self.stages.borrow_mut().push(stage);
        if self.cancel_at.get() == Some(stage) {
            token.cancel();
        }
        check_cancelled(token)
    }

    async fn snapshot(&self, _: &CancellationToken) -> ProtocolResult<ForegroundSnapshot> {
        Ok(serde_json::from_value(json!({
            "schema_version": 3, "session_id":"s", "watermark_seq":0, "focus":{"resolution":"none"},
            "candidates":[], "inbox_counts":{"receipt":0,"failure":0,"needs_user":0,"approval":0,"unread":0}, "work_views":[], "incomplete":false,
        })).unwrap())
    }

    async fn work_header(&self, uid: &str, _: &CancellationToken) -> ProtocolResult<WorkHeader> {
        if uid == "w" {
            Ok(header())
        } else {
            Err(wire_error(ErrorCode::NotFound))
        }
    }

    async fn read(
        &self,
        request: &Request,
        _: u64,
        _: &CancellationToken,
    ) -> ProtocolResult<ReadData> {
        let result = match request.method.as_str() {
            "work.header" => ReadData::View(json!(header())),
            "inbox.list" => ReadData::Inbox(vec![
                (
                    "b".into(),
                    json!({"id":"b","dedup_key":"shared","kind":"approval","read":false}),
                ),
                (
                    "a".into(),
                    json!({"id":"a","dedup_key":"shared","kind":"approval","read":false}),
                ),
            ]),
            "facts.list" => ReadData::Page(
                ["d", "a", "c", "b"]
                    .into_iter()
                    .map(|id| (id.into(), json!({"fact_id":id})))
                    .collect(),
            ),
            "return_view.get" => ReadData::View(json!({
                "work":{"work_uid":"w","evidence_staleness":[]},"objective":"goal","acceptance":[],
                "last_decision":null,"unseen_receipts":[],"stale_facts":[],"generated_at_ms":0,
            })),
            "budget.get" => ReadData::View(
                json!({"work_uid":"w","root":{"threshold":BudgetThreshold::for_usage(80,Some(100))}}),
            ),
            "compile.report" => ReadData::View(
                json!({"strategy":"C2_ReFold","items":[{"id":"u","state":"Unknown"}],"concord":{"fresh":2,"patched":1,"suppressed":1},"invalidation_counts":{"checked":4,"invalidated":1}}),
            ),
            "sub_pm.tree" => ReadData::View(json!({"work_uid":"w","children":[]})),
            "config.get" => ReadData::View(
                json!({"work_ledger_schema":self.schema,"schema_version":3,"version":0,"values":{}}),
            ),
            _ => ReadData::View(json!({})),
        };
        Ok(result)
    }

    fn earliest_seq(&self, watermark: u64) -> u64 {
        watermark
    }
}

#[async_trait(?Send)]
impl WorkCommandSink for &Domain {
    async fn work_command(
        &self,
        _: &WorkCommandRequest,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        check_cancelled(context.cancellation)?;
        self.writes.set(self.writes.get() + 1);
        Ok(Mutation::unchanged(json!({"state":"committed"})))
    }
}

#[async_trait(?Send)]
impl ApprovalSink for &Domain {
    async fn decide(
        &self,
        _: &ApprovalDecide,
        _: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<ApprovalCas>> {
        panic!("approval decisions are outside these cases")
    }
}

#[async_trait(?Send)]
impl AcceptanceSink for &Domain {
    async fn acceptance_command(
        &self,
        _: &WorkCommandRequest,
        _: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        panic!("acceptance decisions are outside these cases")
    }
}

fn frame(method: &str, params: Value) -> Value {
    json!({"v":1,"id":"test","method":method,"params":params})
}

fn hello(schema: Value) -> Value {
    frame(
        "hello",
        json!({
            "protocol":{"min":1,"max":1},"protocol_schema":schema,"client":{"purpose":"test","locale":"xx"},
            "features":["foreground.v3","portfolio.list"],"limits":{"max_line_bytes":999999999,
                "max_in_flight":999,"heartbeat_ms":90000,"approval_ttl_ms":{"min":0,"default":99999999,"max":99999999}},
        }),
    )
}

fn command() -> Value {
    frame(
        "work.command",
        json!({"work_uid":"w","command":"work.archive","expected_revision":1,"payload":{},"idempotency_key":"request"}),
    )
}

async fn initialize(
    dispatcher: &V3Dispatcher<&Domain, FakeClock>,
    connection: &Connection,
    token: &CancellationToken,
) -> Value {
    dispatcher
        .dispatch(connection, hello(json!(3)), token)
        .await
}

#[tokio::test]
async fn handshake_limits_snapshot_and_envelopes() {
    let domain = Domain::new(SCHEMA_VERSION);
    let dispatcher = V3Dispatcher::with_clock(&domain, FakeClock::default(), Limits::default());
    let token = CancellationToken::new();
    let client = Connection::stdio(token.child_token());
    let precondition = dispatcher.dispatch(&client, command(), &token).await;
    assert_eq!(precondition["error"]["code"], "E_NOT_INITIALIZED");
    let reply = initialize(&dispatcher, &client, &token).await;
    let result = &reply["result"];
    assert_eq!(result["features"], json!(["foreground.v3"]));
    assert_eq!(result["locale"], "en");
    assert_eq!(result["effective_limits"], json!(Limits::default()));
    let snapshot = client.take_initial_snapshot().unwrap();
    assert_eq!(snapshot.payload["focus"], json!({"resolution":"none"}));
    assert_eq!(
        snapshot.watermark,
        result["watermark_seq"].as_u64().unwrap()
    );
    for field in EVENT_FIELDS {
        let mut broken = json!(snapshot);
        broken.as_object_mut().unwrap().remove(field);
        assert!(Frame::decode(broken).is_err(), "{field}");
    }
    let mut future = json!(snapshot);
    future["type"] = json!("future.event");
    assert!(Frame::decode(future).is_ok());
    let duplicate = initialize(&dispatcher, &client, &token).await;
    assert_eq!(duplicate["error"]["code"], "E_ALREADY_INITIALIZED");
    let legacy = Connection::stdio(token.child_token());
    let hello = dispatcher
        .dispatch(&legacy, hello(Value::Null), &token)
        .await;
    assert_eq!(hello["result"]["legacy_projection"], true);
    assert_eq!(hello["result"]["schema_version"], 1);
    assert!(hello["result"].get("watermark_seq").is_none());
    assert!(legacy.take_initial_snapshot().is_none());
    let response = dispatcher
        .dispatch(&legacy, frame("foreground.snapshot", json!({})), &token)
        .await;
    assert_eq!(response["error"]["code"], "E_UNSUPPORTED_SCHEMA");
}

#[tokio::test]
async fn partitions_keyset_etag_retention_and_inbox_share_projection() {
    let domain = Domain::new(SCHEMA_VERSION);
    let dispatcher = V3Dispatcher::with_clock(&domain, FakeClock::default(), Limits::default());
    let token = CancellationToken::new();
    let client = Connection::stdio(token.child_token());
    initialize(&dispatcher, &client, &token).await;
    let partitions = manifest()["read_partitions"].as_object().unwrap();
    assert_eq!(partitions.len(), READ_PARTITION_COUNT);
    assert_eq!(
        partitions
            .values()
            .map(|v| v.as_array().unwrap().len())
            .sum::<usize>(),
        READ_METHOD_COUNT
    );
    for method in partitions
        .values()
        .flat_map(|methods| methods.as_array().unwrap())
    {
        let method = method.as_str().unwrap();
        let req = if method == "detail.read" {
            json!({"kind":"fact","id":"f"})
        } else {
            json!({"work_uid":"w"})
        };
        let response = dispatcher
            .dispatch(&client, frame(method, req), &token)
            .await;
        if method == "portfolio.list" {
            assert_eq!(response["error"]["code"], "E_FEATURE_DEFERRED");
        } else {
            assert!(response.get("result").is_some(), "{method}: {response}");
        }
    }
    let first = dispatcher
        .dispatch(&client, frame("facts.list", json!({"limit":2})), &token)
        .await;
    let etag = &first["result"]["etag"];
    let cursor = &first["result"]["next_cursor"];
    assert_eq!(
        first["result"]["items"],
        json!([{"fact_id":"a"},{"fact_id":"b"}])
    );
    let next = dispatcher
        .dispatch(
            &client,
            frame("facts.list", json!({"limit":2,"cursor":cursor})),
            &token,
        )
        .await;
    assert_eq!(
        next["result"]["items"],
        json!([{"fact_id":"c"},{"fact_id":"d"}])
    );
    let same = dispatcher
        .dispatch(
            &client,
            frame("facts.list", json!({"limit":2,"etag":etag,"as_of_seq":0})),
            &token,
        )
        .await;
    assert_eq!(same["result"]["not_modified"], true);
    let inbox = dispatcher
        .dispatch(&client, frame("inbox.list", json!({})), &token)
        .await;
    assert_eq!(inbox["result"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        inbox["result"]["counts"],
        client.take_initial_snapshot().unwrap().payload["inbox_counts"]
    );
    let returned = dispatcher
        .dispatch(&client, frame("return_view.get", json!({})), &token)
        .await;
    assert_eq!(returned["result"]["view"].as_object().unwrap().len(), 7);
    assert_eq!(
        returned["result"]["view"]["work"]["evidence_staleness"],
        json!([])
    );
    let future = dispatcher
        .dispatch(&client, frame("facts.list", json!({"as_of_seq":1})), &token)
        .await;
    assert_eq!(future["error"]["code"], "E_INVALID_PARAMS");
    assert_eq!(dispatcher.fanout().watermark(), 0);
    assert_eq!(domain.writes.get(), 0);
}

#[tokio::test]
async fn newer_schema_and_contract_mismatch_keep_reads_available() {
    let token = CancellationToken::new();
    for schema in [3, 4] {
        let domain = Domain::new(schema);
        let dispatch = V3Dispatcher::with_clock(&domain, FakeClock::default(), Limits::default());
        let client = Connection::stdio(token.child_token());
        initialize(&dispatch, &client, &token).await;
        let mut stale = command();
        stale["params"]["contract_hash"] = json!("wrong");
        for request in [stale, command()] {
            let response = dispatch.dispatch(&client, request, &token).await;
            assert_eq!(response["error"]["code"], "E_UNSUPPORTED_SCHEMA");
        }
        for method in ["auth.status", "config.get"] {
            let response = dispatch
                .dispatch(&client, frame(method, json!({})), &token)
                .await;
            assert_eq!(response["result"]["work_ledger_schema"], schema);
        }
        assert_eq!(domain.writes.get(), 0);
    }
}

#[tokio::test]
async fn cancellation_releases_capacity_at_all_four_stages() {
    let domain = Domain::new(SCHEMA_VERSION);
    let limits = Limits {
        max_in_flight: 1,
        ..Limits::default()
    };
    let dispatcher = V3Dispatcher::with_clock(&domain, FakeClock::default(), limits);
    let connection = Connection::stdio(CancellationToken::new());
    initialize(&dispatcher, &connection, &CancellationToken::new()).await;
    for stage in [
        DispatchStage::Parse,
        DispatchStage::Queue,
        DispatchStage::Execute,
        DispatchStage::Persist,
    ] {
        domain.cancel_at.set(Some(stage));
        let token = CancellationToken::new();
        let response = dispatcher.dispatch(&connection, command(), &token).await;
        assert_eq!(response["error"]["data"]["state"], "Cancelled", "{stage:?}");
        assert_eq!(domain.writes.get(), 0);
    }
    domain.cancel_at.set(None);
    let response = dispatcher
        .dispatch(&connection, command(), &CancellationToken::new())
        .await;
    assert_eq!(response["result"]["state"], "committed");
    assert_eq!(domain.writes.get(), 1);
}

#[test]
fn jailed_evidence_and_structured_empty_states() {
    let root = std::env::temp_dir().join(format!("kiana-evidence-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("work")).unwrap();
    std::fs::write(root.join("private"), "outside").unwrap();
    std::fs::write(root.join("work/evidence"), "inside").unwrap();
    assert!(evidence_path(&root.join("work"), "evidence").is_ok());
    assert_eq!(
        evidence_path(&root.join("work"), "../private"),
        Err(ErrorCode::NotFound)
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("private"), root.join("work/link")).unwrap();
        assert_eq!(
            evidence_path(&root.join("work"), "link"),
            Err(ErrorCode::NotFound)
        );
    }
    std::fs::remove_dir_all(root).unwrap();
    for reason in EmptyReason::ALL {
        let error: UiError = reason.ui_error("trace".into());
        let frame = json!(error);
        assert_eq!(frame.as_object().unwrap().len(), 8);
        assert!(frame["suggested_action"].is_object());
        assert_ne!(frame["message_key"], "state.unsupported");
    }
}
