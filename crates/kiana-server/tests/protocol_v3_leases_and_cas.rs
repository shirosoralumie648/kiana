use std::cell::{Cell, RefCell};

use async_trait::async_trait;
use kiana_server::v3_control::traits::{
    Clock, Fact, Mutation, ProtocolResult, ReadData, RequestContext, check_cancelled, wire_error,
};
use kiana_server::v3_control::{
    AcceptanceSink, ApprovalSink, Connection, ForegroundSource, V3Dispatcher, WorkCommandSink,
};
use kiana_session_core::work_protocol::{
    commands::{ApprovalCas, ApprovalDecide, ApprovalGate, ApprovalState, WorkCommandRequest},
    envelope::Request,
    errors::{ErrorCode, ProtocolError},
    foreground::ForegroundSnapshot,
    hello::Limits,
    partitions::WorkHeader,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct FakeClock(Cell<u64>);

impl Clock for &FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.get()
    }
}

struct Ledger {
    revision: Cell<u64>,
    approval: RefCell<ApprovalGate>,
    approval_status: Cell<ApprovalState>,
    acceptance_writes: Cell<u64>,
    work_writes: Cell<u64>,
}

impl Ledger {
    fn new(ttl: u64) -> Self {
        Self {
            revision: Cell::new(1),
            approval: RefCell::new(ApprovalGate::new("a".into(), ttl)),
            approval_status: Cell::new(ApprovalState::Pending),
            acceptance_writes: Cell::new(0),
            work_writes: Cell::new(0),
        }
    }

    fn header(&self) -> WorkHeader {
        serde_json::from_value(json!({
            "work_uid":"w","revision":self.revision.get(),"owner_epoch":1,"contract_hash":"hash","lifecycle":"Open",
            "reference":"w","goal_contract":{"objective":"finish","intent_revision":0,"must_not":[]},
        })).unwrap()
    }
}

#[async_trait(?Send)]
impl ForegroundSource for &Ledger {
    fn session_id(&self) -> String {
        "s".into()
    }

    async fn snapshot(&self, _: &CancellationToken) -> ProtocolResult<ForegroundSnapshot> {
        Ok(serde_json::from_value(json!({
            "schema_version":3,"session_id":"s","watermark_seq":0,"focus":{"resolution":"none"},
            "candidates":[],"inbox_counts":{"approval":1,"failure":0,"needs_user":0,"receipt":0,"unread":1},"work_views":[],"incomplete":false,
        })).unwrap())
    }

    async fn work_header(&self, id: &str, _: &CancellationToken) -> ProtocolResult<WorkHeader> {
        if id == "w" {
            Ok(self.header())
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
        Ok(match request.method.as_str() {
            "inbox.list" => ReadData::Inbox(vec![(
                "i".into(),
                json!({
                    "id":"i","kind":"approval","dedup_key":"i","read":false,"acknowledged":false,
                }),
            )]),
            "acceptance.get" => {
                ReadData::View(json!({"submission_count":self.acceptance_writes.get()}))
            }
            _ => ReadData::View(json!({})),
        })
    }
}

#[async_trait(?Send)]
impl WorkCommandSink for &Ledger {
    async fn work_command(
        &self,
        _: &WorkCommandRequest,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        check_cancelled(context.cancellation)?;
        self.work_writes.set(self.work_writes.get() + 1);
        self.revision.set(self.revision.get() + 1);
        Ok(Mutation::unchanged(
            json!({"state":"committed","revision":self.revision.get()}),
        ))
    }

    async fn session_command(
        &self,
        _: &Request,
        _: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        Ok(Mutation::unchanged(json!({"accepted":true})))
    }
}

#[async_trait(?Send)]
impl ApprovalSink for &Ledger {
    async fn decide(
        &self,
        request: &ApprovalDecide,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<ApprovalCas>> {
        check_cancelled(context.cancellation)?;
        if self.approval_status.get() == ApprovalState::OutcomeUnknown {
            return Err(ProtocolError::with_data(
                ErrorCode::Conflict,
                json!({"current":{"status":"OutcomeUnknown","decision_seq":1}}),
            ));
        }
        let result = self.approval.borrow_mut().decide(request, context.now_ms)?;
        let fact = (self.approval_status.replace(result.status) != result.status).then(|| Fact {
            event_type: "approval.decided",
            work: Some(self.header()),
            payload: json!({"decision_seq":result.decision_seq}),
        });
        Ok(Mutation { result, fact })
    }
}

#[async_trait(?Send)]
impl AcceptanceSink for &Ledger {
    async fn acceptance_command(
        &self,
        _: &WorkCommandRequest,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        check_cancelled(context.cancellation)?;
        if self.approval_status.get() == ApprovalState::OutcomeUnknown {
            return Err(ProtocolError::with_data(
                ErrorCode::Conflict,
                json!({"current":{"gate_outcome":"NeedsManualReconciliation"}}),
            ));
        }
        self.acceptance_writes.set(self.acceptance_writes.get() + 1);
        self.revision.set(self.revision.get() + 1);
        Ok(Mutation {
            result: json!({"state":"committed"}),
            fact: Some(Fact {
                event_type: "acceptance.submitted",
                work: Some(self.header()),
                payload: json!({}),
            }),
        })
    }
}

type Server<'a> = V3Dispatcher<&'a Ledger, &'a FakeClock>;

async fn call(server: &Server<'_>, client: &Connection, method: &str, params: Value) -> Value {
    server
        .dispatch(
            client,
            json!({"v":1,"id":"test","method":method,"params":params}),
            &client.cancellation().child_token(),
        )
        .await
}

async fn connect(server: &Server<'_>) -> Connection {
    let client = Connection::stdio(CancellationToken::new());
    let ready = call(server, &client, "hello", json!({
        "protocol":{"min":1,"max":1},"protocol_schema":{"min":3,"max":3},"client":{"purpose":"test"}
    })).await;
    assert!(ready.get("result").is_some(), "{ready}");
    client
}

fn command(action: &str, revision: u64, key: &str) -> Value {
    json!({"work_uid":"w","command":action,"expected_revision":revision,"expected_owner_epoch":1,"payload":{},"idempotency_key":key})
}

fn decide(decision: &str) -> Value {
    json!({"approval_id":"a","decision_seq":0,"decision":decision})
}

fn focus(epoch: u64) -> Value {
    json!({"work_uid":"w","expected_focus_epoch":epoch})
}

fn assert_single_winner(left: &Value, right: &Value) {
    assert_eq!(
        [left, right]
            .iter()
            .filter(|r| r.get("result").is_some())
            .count(),
        1,
        "{left} {right}"
    );
    let loser = if left.get("error").is_some() {
        left
    } else {
        right
    };
    assert_eq!(loser["error"]["code"], "E_CONFLICT");
    assert!(loser["error"]["data"]["current"].is_object());
}

#[tokio::test]
async fn deterministic_dual_client_races_have_one_write_and_fact_each() {
    for round in 0..100 {
        let ledger = Ledger::new(600_000);
        let clock = FakeClock::default();
        let server = V3Dispatcher::with_clock(&ledger, &clock, Limits::default());
        let a = connect(&server).await;
        let b = connect(&server).await;
        let (first, second) = if round % 2 == 0 { (&a, &b) } else { (&b, &a) };
        let (left, right) = tokio::join!(
            call(&server, first, "approval.decide", decide("allow_once")),
            call(&server, second, "approval.decide", decide("deny")),
        );
        assert_single_winner(&left, &right);
        let (left, right) = tokio::join!(
            call(
                &server,
                first,
                "work.command",
                command("acceptance.submit", 1, "left")
            ),
            call(
                &server,
                second,
                "work.command",
                command("acceptance.submit", 1, "right")
            ),
        );
        assert_single_winner(&left, &right);
        assert_eq!(ledger.acceptance_writes.get(), 1);
        let (left, right) = tokio::join!(
            call(&server, first, "focus.use", focus(0)),
            call(&server, second, "focus.use", focus(0)),
        );
        assert_single_winner(&left, &right);
        let fast = a.subscription().unwrap();
        let other = b.subscription().unwrap();
        for kind in [
            "approval.decided",
            "acceptance.submitted",
            "foreground.delta",
        ] {
            let event = fast.try_recv().unwrap();
            assert_eq!(event.event_type, kind);
            assert_eq!(event, other.try_recv().unwrap());
        }
        assert!(fast.try_recv().is_none());
        assert!(other.try_recv().is_none());
    }
}

#[tokio::test]
async fn idempotency_cas_and_closed_commands() {
    let ledger = Ledger::new(600_000);
    let clock = FakeClock::default();
    let server = V3Dispatcher::with_clock(&ledger, &clock, Limits::default());
    let client = connect(&server).await;
    let request = command("work.archive", 1, "same");
    let first = call(&server, &client, "work.command", request.clone()).await;
    assert_eq!(first["result"]["revision"], 2);
    assert_eq!(call(&server, &client, "work.command", request).await, first);
    for (request, error) in [
        (command("work.archive", 2, "same"), "E_IDEMPOTENCY_MISMATCH"),
        (command("work.archive", 1, "other"), "E_CONFLICT"),
        (command("made.up", 2, "unknown"), "E_INVALID_PARAMS"),
    ] {
        assert_eq!(
            call(&server, &client, "work.command", request).await["error"]["code"],
            error
        );
    }
    clock.0.set(86_400_000);
    assert_eq!(
        call(
            &server,
            &client,
            "work.command",
            command("work.archive", 1, "same")
        )
        .await["error"]["code"],
        "E_IDEMPOTENCY_EXPIRED"
    );
    assert_eq!(ledger.work_writes.get(), 1);
}

#[tokio::test]
async fn approval_ttl_batch_and_unknown_recovery_use_server_clock() {
    for ttl in [60_000, 600_000, 3_600_000] {
        let ledger = Ledger::new(ttl);
        let clock = FakeClock::default();
        let server = V3Dispatcher::with_clock(&ledger, &clock, Limits::default());
        let a = connect(&server).await;
        clock.0.set(ttl);
        let late = call(&server, &a, "approval.decide", decide("allow_once")).await;
        assert_eq!(late["error"]["data"]["current"]["status"], "Expired");
    }
    let ledger = Ledger::new(600_000);
    let clock = FakeClock::default();
    let server = V3Dispatcher::with_clock(&ledger, &clock, Limits::default());
    let a = connect(&server).await;
    let items = json!([{"approval_id":"a","decision_seq":0}]);
    let wrong = call(
        &server,
        &a,
        "approval.decide_batch",
        json!({"items":items,"reason":"test","decision":"allow_once"}),
    )
    .await;
    assert_eq!(wrong["error"]["code"], "E_INVALID_PARAMS");
    let result = call(
        &server,
        &a,
        "approval.decide_batch",
        json!({"items":items,"reason":"test"}),
    )
    .await;
    assert_eq!(result["result"]["results"][0]["result"]["status"], "Denied");
    assert_eq!(result["result"]["results"][0]["result"]["decision_seq"], 1);
    let replay = call(&server, &a, "approval.decide", decide("deny")).await;
    assert_eq!(replay["result"]["decision_seq"], 1);
    assert_eq!(server.fanout().watermark(), 1);

    ledger.approval_status.set(ApprovalState::OutcomeUnknown);
    let unknown = call(&server, &a, "approval.decide", decide("allow_once")).await;
    assert_eq!(
        unknown["error"]["data"]["current"]["status"],
        "OutcomeUnknown"
    );
    let reconcile = call(
        &server,
        &a,
        "work.command",
        command("acceptance.submit", 1, "replay"),
    )
    .await;
    assert_eq!(
        reconcile["error"]["data"]["current"]["gate_outcome"],
        "NeedsManualReconciliation"
    );
    assert_eq!(ledger.acceptance_writes.get(), 0);
    assert_eq!(server.fanout().watermark(), 1);
}

#[tokio::test]
async fn focus_attention_approval_acceptance_and_acks_are_independent() {
    let ledger = Ledger::new(600_000);
    let clock = FakeClock::default();
    let server = V3Dispatcher::with_clock(&ledger, &clock, Limits::default());
    let a = connect(&server).await;
    let b = connect(&server).await;
    let held = call(&server, &a, "focus.use", focus(0)).await;
    assert_eq!(held["result"]["lease_expires_at_ms"], 600_000);
    server.register_attention("q".into(), 60_000, None, true);
    let claim = call(&server, &b, "attention.claim", json!({"request_id":"q"})).await;
    assert_eq!(claim["result"]["expires_at_ms"], 60_000);
    let ack = call(&server, &b, "inbox.ack", json!({"ids":["i"]})).await;
    assert_eq!(ack["result"]["unread_count"], 1);
    assert_eq!(ledger.approval_status.get(), ApprovalState::Pending);
    assert_eq!(ledger.acceptance_writes.get(), 0);
    let decided = call(&server, &b, "approval.decide", decide("deny")).await;
    assert_eq!(decided["result"]["status"], "Denied");
    assert_eq!(ledger.acceptance_writes.get(), 0);
    let inbox = call(&server, &a, "inbox.list", json!({})).await;
    assert_eq!(inbox["result"]["items"][0]["read"], false);
    assert_eq!(inbox["result"]["items"][0]["acknowledged"], true);
    assert!(
        call(
            &server,
            &b,
            "work.command",
            command("acceptance.submit", 1, "accept")
        )
        .await["result"]
            .is_object()
    );
    assert_eq!(ledger.approval_status.get(), ApprovalState::Denied);
    let inbox = call(&server, &b, "inbox.list", json!({})).await;
    assert_eq!(inbox["result"]["counts"]["unread"], 1);
    assert_eq!(inbox["result"]["items"][0]["acknowledged"], true);
    let prompt = json!({"text":"hello","attachments":[],"expected_focus_epoch":1,"idempotency_key":"prompt"});
    assert_eq!(
        call(&server, &b, "session.prompt", prompt.clone()).await["error"]["code"],
        "E_CONFLICT"
    );
    assert!(call(&server, &a, "session.prompt", prompt).await["result"].is_object());
    clock.0.set(60_000);
    let stale = call(
        &server,
        &b,
        "attention.response",
        json!({"request_id":"q","claim_epoch":1,"outcome":"answer"}),
    )
    .await;
    assert_eq!(stale["error"]["code"], "E_STALE_CLAIM");
    let fresh = call(&server, &a, "attention.claim", json!({"request_id":"q"})).await;
    assert_eq!(fresh["result"]["claim_epoch"], 2);
    clock.0.set(600_000);
    assert_eq!(
        call(
            &server,
            &a,
            "focus.renew",
            json!({"expected_focus_epoch":1})
        )
        .await["error"]["code"],
        "E_CONFLICT"
    );
    assert_eq!(
        call(&server, &b, "focus.use", focus(1)).await["result"]["focus_epoch"],
        2
    );
}

#[tokio::test]
async fn revoke_stops_a_live_subscription() {
    let ledger = Ledger::new(600_000);
    let clock = FakeClock::default();
    let server = V3Dispatcher::with_clock(&ledger, &clock, Limits::default());
    let admin = connect(&server).await;
    let client = connect(&server).await;
    assert!(client.subscription().is_some());
    let result = call(
        &server,
        &admin,
        "auth.revoke",
        json!({"client_id":client.client_id()}),
    )
    .await;
    assert_eq!(result["result"]["accepted"], true, "{result}");
    assert!(client.cancellation().is_cancelled());
    assert!(client.subscription().is_none());
}
