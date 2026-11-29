use kiana_rpc_print::json_event::{encode_work_event, work_event_to_json};
use kiana_session::subagent::{RunId, WorkEvent, WorkEventKind, WorkId, WorkPlanId};

#[test]
fn work_d1_encode_work_event_matches_byte_exact_wire_golden() {
    let mut event = WorkEvent {
        protocol: 1,
        seq: 1,
        at_ms: 1_700_000_000_000,
        work_id: WorkId(42),
        run_id: Some(RunId::new("run-42")),
        plan_id: Some(WorkPlanId::new("plan-一")),
        event: WorkEventKind::Created,
    };
    assert_eq!(
        encode_work_event(&event).unwrap().as_bytes(),
        concat!(
            r#"{"type":"work_event","protocol":1,"seq":1,"atMs":1700000000000,"workId":42,"#,
            r#""runId":"run-42","planId":"plan-一","kind":"created"}"#,
            "\n",
        )
        .as_bytes()
    );

    event.seq = 2;
    event.event = WorkEventKind::Started {
        profile: "review\n\"docs\"".to_string(),
    };
    assert_eq!(
        encode_work_event(&event).unwrap().as_bytes(),
        concat!(
            r#"{"type":"work_event","protocol":1,"seq":2,"atMs":1700000000000,"workId":42,"#,
            r#""runId":"run-42","planId":"plan-一","kind":"started","profile":"review\n\"docs\""}"#,
            "\n",
        )
        .as_bytes()
    );

    event.seq = 3;
    event.event = WorkEventKind::AcceptanceEvaluated {
        status: "passed".to_string(),
    };
    assert_eq!(
        encode_work_event(&event).unwrap().as_bytes(),
        concat!(
            r#"{"type":"work_event","protocol":1,"seq":3,"atMs":1700000000000,"workId":42,"#,
            r#""runId":"run-42","planId":"plan-一","kind":"acceptance_evaluated","status":"passed"}"#,
            "\n",
        )
        .as_bytes()
    );

    event.seq = 4;
    event.at_ms = 9_007_199_254_740_993;
    event.plan_id = None;
    event.event = WorkEventKind::Terminal {
        status: "success".to_string(),
    };
    assert_eq!(
        encode_work_event(&event).unwrap().as_bytes(),
        concat!(
            r#"{"type":"work_event","protocol":1,"seq":4,"atMs":9007199254740992,"workId":42,"#,
            r#""runId":"run-42","kind":"terminal","status":"success"}"#,
            "\n",
        )
        .as_bytes()
    );
    assert!(work_event_to_json(&event).get("planId").is_none());
}
