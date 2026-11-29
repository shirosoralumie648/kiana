use kiana_headless_protocol::result::{
    BudgetKind, PermissionDenial, ProtocolStopReason, ResultBudget, ResultObject, ResultSubtype,
    ResultUsage, normalize_terminal_subtype,
};
use kiana_json::js_parse::parse;
use serde_json::Value;

const RESULT_KEYS: &[&str] = &[
    "type",
    "subtype",
    "is_error",
    "result",
    "session_id",
    "num_turns",
    "total_cost_usd",
    "usage",
    "stop_reason",
    "permission_denials",
    "structured_output",
];

fn keys(value: &Value) -> Vec<&str> {
    value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect()
}

fn success() -> ResultObject {
    ResultObject {
        subtype: ResultSubtype::Success,
        result: "done".into(),
        session_id: "019...".into(),
        num_turns: 2,
        total_cost_usd: 0.12,
        usage: ResultUsage {
            input: 10,
            output: 20,
            cache_read: 0,
            cache_write: 0,
            total_tokens: 30,
            cost: 0.12,
        },
        stop_reason: Some(ProtocolStopReason::Stop),
        permission_denials: Vec::new(),
        structured_output: None,
        budget: None,
    }
}

fn assert_golden(result: &ResultObject, golden: &str, expected_keys: &[&str]) -> Value {
    let line = result.to_json_line();
    assert_eq!(line, golden);
    assert!(line.ends_with('\n'));
    assert_eq!(line.bytes().filter(|&byte| byte == b'\n').count(), 1);

    let value = parse(&line).unwrap();
    assert_eq!(keys(&value), expected_keys);
    assert_eq!(keys(&result.to_json_value()), expected_keys);
    assert_eq!(
        keys(&value["usage"]),
        [
            "input",
            "output",
            "cacheRead",
            "cacheWrite",
            "totalTokens",
            "cost"
        ]
    );
    let decoded = ResultObject::from_json_value(&value).unwrap();
    assert_eq!(&decoded, result);
    assert_eq!(decoded.to_json_line(), golden);
    value
}

#[test]
fn result_success_exact() {
    assert_golden(
        &success(),
        include_str!("golden/result_success.jsonl"),
        RESULT_KEYS,
    );
}

#[test]
fn result_budget_exact() {
    let mut result = success();
    result.subtype = ResultSubtype::ErrorBudget;
    result.result = "...".into();
    result.num_turns = 3;
    result.total_cost_usd = 2.03;
    result.usage.cost = 2.03;
    result.stop_reason = Some(ProtocolStopReason::CostCapped);
    result.budget = Some(ResultBudget {
        kind: BudgetKind::Cost,
        limit: 2.0,
        used: 2.03,
    });
    let mut expected_keys = RESULT_KEYS.to_vec();
    expected_keys.push("budget");

    let value = assert_golden(
        &result,
        include_str!("golden/result_budget.jsonl"),
        &expected_keys,
    );
    assert_eq!(keys(&value["budget"]), ["kind", "limit", "used"]);
    assert_eq!(value["budget"]["limit"].as_u64(), Some(2));
}

#[test]
fn stop_reason_all_eleven_variants_and_null() {
    use ProtocolStopReason::*;

    let mut result = success();
    result.stop_reason = None;
    assert!(result.to_json_value()["stop_reason"].is_null());
    assert_eq!(
        ResultObject::from_json_value(&result.to_json_value())
            .unwrap()
            .stop_reason,
        None
    );

    for (reason, wire_name) in [
        (Pending, "pending"),
        (Stop, "stop"),
        (Length, "length"),
        (ToolUse, "toolUse"),
        (Error, "error"),
        (Aborted, "aborted"),
        (Deferred, "deferred"),
        (TurnCapped, "turnCapped"),
        (TokenCapped, "tokenCapped"),
        (CostCapped, "costCapped"),
        (TimeCapped, "timeCapped"),
    ] {
        result.stop_reason = Some(reason);
        let expected_subtype = if reason == Pending {
            ResultSubtype::ErrorDuringExecution
        } else {
            ResultSubtype::Success
        };
        let value = parse(&result.to_json_line()).unwrap();
        assert_eq!(reason.as_str(), wire_name);
        assert_eq!(ProtocolStopReason::parse(wire_name), Some(reason));
        assert_eq!(value["stop_reason"], wire_name);
        assert_eq!(value["subtype"], expected_subtype.as_str());
        assert_eq!(value["is_error"], reason == Pending);
        assert_eq!(result.is_error(), reason == Pending);
        let decoded = ResultObject::from_json_value(&value).unwrap();
        assert_eq!(decoded.stop_reason, Some(reason));
        assert_eq!(decoded.subtype, expected_subtype);
    }
    let mut pending_success = success().to_json_value();
    pending_success["stop_reason"] = "pending".into();
    assert_eq!(
        ResultObject::from_json_value(&pending_success)
            .unwrap()
            .subtype,
        ResultSubtype::ErrorDuringExecution
    );
    assert_eq!(ProtocolStopReason::parse("tool_use"), None);
    assert_eq!(
        normalize_terminal_subtype(ResultSubtype::ErrorBudget, Some(Pending)),
        ResultSubtype::ErrorBudget
    );
}

#[test]
fn result_key_order_denials_and_number_normalization() {
    let mut result = success();
    result.total_cost_usd = f64::NAN;
    result.usage.cost = f64::NEG_INFINITY;
    result.usage.input = 9_007_199_254_740_993;
    result.permission_denials.push(PermissionDenial {
        tool_name: "Write".into(),
        reason: "no".into(),
        target: String::new(),
    });
    result.structured_output = Some(parse(r#"{"value":1}"#).unwrap());
    result.budget = Some(ResultBudget {
        kind: BudgetKind::Turn,
        limit: f64::INFINITY,
        used: f64::NAN,
    });

    let value = parse(&result.to_json_line()).unwrap();
    assert_eq!(
        keys(&value["permission_denials"][0]),
        ["tool_name", "reason", "target"]
    );
    assert_eq!(value["total_cost_usd"].as_u64(), Some(0));
    assert_eq!(value["usage"]["cost"].as_u64(), Some(0));
    assert_eq!(
        value["usage"]["input"].as_u64(),
        Some(9_007_199_254_740_992)
    );
    assert_eq!(value["structured_output"]["value"], 1);
    assert!(value.get("budget").is_none());
    let decoded = ResultObject::from_json_value(&value).unwrap();
    assert_eq!(decoded.permission_denials, result.permission_denials);
    assert_eq!(decoded.usage.input, 9_007_199_254_740_992);

    result.subtype = ResultSubtype::ErrorBudget;
    let value = parse(&result.to_json_line()).unwrap();
    assert!(value["structured_output"].is_null());
    assert_eq!(value["budget"]["limit"].as_u64(), Some(0));
    assert_eq!(value["budget"]["used"].as_u64(), Some(0));
}

#[test]
fn result_rejects_invalid_wire_fields() {
    let mut value = success().to_json_value();
    value["is_error"] = true.into();
    assert!(ResultObject::from_json_value(&value).is_err());

    let mut value = success().to_json_value();
    value["stop_reason"] = "unknown".into();
    assert!(ResultObject::from_json_value(&value).is_err());

    let mut value = success().to_json_value();
    value.as_object_mut().unwrap().shift_remove("usage");
    assert!(ResultObject::from_json_value(&value).is_err());
}
