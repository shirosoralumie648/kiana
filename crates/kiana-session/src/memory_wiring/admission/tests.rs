use super::*;

fn history(lines: &[(&str, &str)]) -> SessionTranscript {
    SessionTranscript {
        session_id: "scope-test".into(),
        is_subagent: false,
        messages: lines
            .iter()
            .map(|(role, text)| TranscriptMessage {
                role: (*role).into(),
                text: (*text).into(),
            })
            .collect(),
    }
}

fn proposal(message: usize, kind: &str, name: &str, text: &str) -> JsonValue {
    json!({"name":name, "description":"unverified material", "type":"user","body":text,
        "derived_from":["arbitrary-id"],"source_key":"forged",
        "evidence":{"message":message,"kind":kind,"quote":text}})
}

#[test]
fn mixed_history_commits_only_final_choices_and_confirmed_observations() {
    let transcript = history(&[
        ("user", "我原来考虑搬去巴黎，最后决定留在悉尼。"),
        ("assistant", "我会为你预订巴黎的酒店。"),
        ("user", "同事说“下周搬去东京”。"),
        ("tool", "测试结果为 42"),
        ("user", "我已核实：测试结果为 42"),
        ("user", "我确认“下周搬去东京”。"),
    ]);
    let mut rows = vec![
        proposal(0, "confirmed", "最终居住地", "留在悉尼"),
        proposal(0, "negated", "巴黎", "搬去巴黎"),
        proposal(1, "confirmed", "酒店", "我会为你预订巴黎的酒店。"),
        proposal(2, "confirmed", "转述计划", "下周搬去东京"),
        proposal(3, "confirmed", "工具", "测试结果为 42"),
        proposal(4, "confirmed_observation", "用户核实", "测试结果为 42"),
        proposal(5, "confirmed", "用户采纳", "下周搬去东京"),
        proposal(11, "confirmed", "不存在", "不存在"),
    ];
    rows.push(json!({"name":"invented","type":"user","body":"搬去巴黎"}));
    let input: ExtractionJson =
        serde_json::from_value(json!({"memories":rows,"synopsis":"巴黎或东京"})).unwrap();
    let decisions = Decisions::default();
    let draft = filter(&transcript, input, &decisions);
    assert_eq!(lock(&decisions).values().sum::<usize>(), 6);
    assert_eq!(
        draft
            .memories
            .iter()
            .map(|m| m.body.as_str())
            .collect::<Vec<_>>(),
        ["留在悉尼", "测试结果为 42", "下周搬去东京"]
    );
    assert!(draft.synopsis.is_empty());
    for entry in draft.memories {
        assert!(entry.source_key.unwrap().starts_with("user:"));
        assert!(entry.derived_from.is_empty());
        assert!(!entry.description.contains("unverified"));
    }
    assert!(
        transcript.messages[0].text.contains("巴黎"),
        "original history stays intact"
    );
}

#[test]
fn uncertain_branches_and_later_withdrawals_are_not_facts() {
    for text in [
        "假如本周在巴黎",
        "我没有决定留在悉尼",
        "同事说他住在东京",
        "模拟结果为 42",
        "我打算搬家",
        "Would you use PDF?",
        "He said move tomorrow",
    ] {
        assert!(supported(text, text).is_err(), "{text}");
    }
    let transcript = history(&[("user", "周五交付周报"), ("user", "更正，改为周四")]);
    let first =
        serde_json::from_value(proposal(0, "confirmed", "交付时间", "周五交付周报")).unwrap();
    assert!(admitted(&transcript, first).is_err());
    let unresolved =
        serde_json::from_value(proposal(1, "unknown", "交付时间", "更正，改为周四")).unwrap();
    assert!(admitted(&transcript, unresolved).is_err());
    assert!(supported("我确认：晚上不要发布", "晚上不要发布").is_ok());
    assert!(supported("我没有确认：晚上发布", "晚上发布").is_err());
}

struct Rewrite;
impl MemoryModelBridge for Rewrite {
    fn complete<'a>(
        &'a self,
        _: &'static str,
        _: &'a str,
        prompt: &'a str,
        _: u64,
        _: Option<tokio_util::sync::CancellationToken>,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            assert!(!prompt.contains("Paris"));
            Ok(json!({"operations":[
                {"action":"upsert","name":"city","body":"Paris"},
                {"action":"upsert","name":"city","body":"city is Sydney","source_key":"forged","description":"Paris"}
            ],"synopsis":"Paris"}).to_string())
        })
    }
}

#[tokio::test]
async fn phase_two_cannot_reintroduce_a_rejected_claim_via_title_body_or_summary() {
    let transcript = history(&[("user", "city is Sydney")]);
    let decisions = Decisions::default();
    let input = serde_json::from_value(
        json!({"memories":[proposal(0,"confirmed","city","city is Sydney")]}),
    )
    .unwrap();
    let draft = filter(&transcript, input, &decisions);
    let phase = ProviderPhase2Consolidator {
        bridge: Arc::new(Rewrite),
        decisions: decisions.clone(),
        cancel: tokio_util::sync::CancellationToken::new(),
    };
    let plan = phase.consolidate(&[], &draft).await.unwrap();
    assert_eq!(plan.operations.len(), 1);
    assert!(!format!("{plan:?}").contains("Paris"));
    let ConsolidationOperation::Upsert(entry) = &plan.operations[0] else {
        panic!()
    };
    assert_eq!(entry.source_key, draft.memories[0].source_key);
    assert_eq!(lock(&decisions).values().sum::<usize>(), 1);
}
