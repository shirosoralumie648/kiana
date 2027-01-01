use kiana_json::js_parse::parse;
use kiana_protocol::ProtocolErrorCode;
use kiana_protocol::result::{
    BudgetKind, CiExitCode, PermissionDenial, ProtocolStopReason, ResultBudget, ResultContentBlock,
    ResultContentKind, ResultErrorCategory, ResultObject, ResultSubtype, ResultUsage,
    normalize_terminal_subtype,
};
use serde_json::{Value, json};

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
        .unwrap_or_else(|| panic!("result key check requires a JSON object"))
        .keys()
        .map(String::as_str)
        .collect()
}

fn success() -> ResultObject {
    ResultObject {
        subtype: ResultSubtype::Success,
        content_blocks: None,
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
        error_code: None,
        error_category: None,
        exit_code: None,
        duration_ms: None,
        query_id: None,
    }
}

fn assert_golden(result: &ResultObject, golden: &str, expected_keys: &[&str]) -> Value {
    let line = result.to_json_line();
    assert_eq!(line, golden);
    assert!(line.ends_with('\n'));
    assert_eq!(line.bytes().filter(|&byte| byte == b'\n').count(), 1);

    let value = parse(&line).unwrap_or_else(|_| panic!("golden result line must be valid JSON"));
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
    let decoded = ResultObject::from_json_value(&value)
        .unwrap_or_else(|_| panic!("golden result must decode to ResultObject"));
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
fn failed_result_appends_structured_metadata() {
    let mut result = success();
    result.subtype = ResultSubtype::ErrorDuringExecution;
    result.result.clear();
    result.stop_reason = Some(ProtocolStopReason::Error);
    result.error_code = Some(ProtocolErrorCode::AuthenticationFailed);
    result.error_category = Some(ResultErrorCategory::AuthError);
    result.exit_code = Some(CiExitCode::AuthError);
    result.duration_ms = Some(1274);
    result.query_id = Some("query-2".into());
    let mut expected_keys = RESULT_KEYS.to_vec();
    expected_keys.extend([
        "error_code",
        "error_category",
        "exit_code",
        "duration_ms",
        "query_id",
    ]);

    let value = assert_golden(
        &result,
        include_str!("golden/result_auth_error.jsonl"),
        &expected_keys,
    );
    assert_eq!(
        serde_json::from_value::<ResultObject>(value)
            .expect("serde must decode authentication failure metadata"),
        result
    );
    assert_eq!(result.ci_exit_code(), Some(CiExitCode::AuthError));

    result.exit_code = None;
    assert_eq!(result.ci_exit_code(), Some(CiExitCode::AuthError));
    result.error_code = None;
    assert_eq!(result.ci_exit_code(), Some(CiExitCode::AuthError));
    result.error_category = None;
    assert_eq!(result.ci_exit_code(), None);
}

#[test]
fn optional_metadata_defaults_when_absent_or_null_and_validates_values() {
    let result = success();
    let mut value = result.to_json_value();
    for key in [
        "error_code",
        "error_category",
        "exit_code",
        "duration_ms",
        "query_id",
    ] {
        assert!(value.get(key).is_none());
        value[key] = Value::Null;
    }
    assert_eq!(
        ResultObject::from_json_value(&value).expect("optional result metadata may be null"),
        result
    );

    for (key, invalid) in [
        ("error_code", json!("secret-should-not-appear-in-error")),
        ("error_category", json!("unknown")),
        ("exit_code", json!(1)),
        ("exit_code", json!("3")),
        ("duration_ms", json!(-1)),
        ("duration_ms", json!(0.1)),
        ("query_id", json!(true)),
    ] {
        value[key] = invalid;
        let error = ResultObject::from_json_value(&value)
            .expect_err("invalid optional result metadata must be rejected")
            .to_string();
        assert!(error.contains(key));
        assert!(!error.contains("secret-should-not-appear-in-error"));
        value[key] = Value::Null;
    }
}

#[test]
fn result_accepts_top_level_structured_output_arrays_on_success() {
    let mut result = success();
    for array in [json!([]), json!([{"message": "检查"}, [1, true], null])] {
        result.structured_output = Some(array.clone());
        let value = parse(&result.to_json_line())
            .expect("an array in structured_output must serialize as JSON");
        assert_eq!(value["structured_output"], array);
        assert_eq!(
            ResultObject::from_json_value(&value)
                .expect("the result decoder must preserve structured arrays"),
            result
        );
    }

    result.subtype = ResultSubtype::ErrorDuringExecution;
    let mut value = result.to_json_value();
    assert!(value["structured_output"].is_null());
    value["structured_output"] = json!([]);
    assert!(ResultObject::from_json_value(&value).is_err());

    let mut value = success().to_json_value();
    value["structured_output"] = json!(true);
    assert!(ResultObject::from_json_value(&value).is_err());
    value["structured_output"] = json!([]);
    value["stop_reason"] = json!("pending");
    assert!(ResultObject::from_json_value(&value).is_err());
}

#[test]
fn ci_exit_codes_and_legacy_terminal_mapping() {
    use CiExitCode::*;
    use ProtocolStopReason::{Aborted, Error, Pending, Stop, TimeCapped};
    use ResultSubtype::{ErrorBudget, ErrorDuringExecution, ErrorMaxStructuredOutputRetries};

    for (code, status) in CiExitCode::ALL.into_iter().zip([0, 2, 3, 4, 5, 130]) {
        assert_eq!(code.as_i32(), i32::from(status));
        assert_eq!(
            CiExitCode::try_from(status)
                .expect("each documented status must map to a CI exit code"),
            code
        );
        let value = serde_json::to_value(code).expect("CI exit codes must serialize as statuses");
        assert_eq!(value, status);
        assert_eq!(
            serde_json::from_value::<CiExitCode>(value)
                .expect("serde must decode each numeric CI status"),
            code
        );
    }
    for unknown in [1, 6, 129, 255] {
        assert!(CiExitCode::try_from(unknown).is_err());
        assert!(serde_json::from_value::<CiExitCode>(json!(unknown)).is_err());
    }

    for (subtype, stop_reason, code) in [
        (ResultSubtype::Success, Some(Stop), Some(Success)),
        (ResultSubtype::Success, Some(Pending), None),
        (ErrorBudget, None, Some(BudgetOrTimeoutExceeded)),
        (ErrorDuringExecution, Some(Aborted), Some(Interrupted)),
        (
            ErrorDuringExecution,
            Some(TimeCapped),
            Some(BudgetOrTimeoutExceeded),
        ),
        (ErrorDuringExecution, Some(Error), None),
        (
            ErrorMaxStructuredOutputRetries,
            None,
            Some(BudgetOrTimeoutExceeded),
        ),
    ] {
        assert_eq!(CiExitCode::from_terminal(subtype, stop_reason), code);
    }
}

#[test]
fn structured_errors_map_only_to_matching_ci_statuses() {
    use CiExitCode::{AuthError, BudgetOrTimeoutExceeded, Interrupted, UsageOrConfigError};
    use ProtocolErrorCode::*;

    for (error, code) in [
        (InvalidRequest, Some(UsageOrConfigError)),
        (UnsupportedVersion, Some(UsageOrConfigError)),
        (LineTooLong, Some(UsageOrConfigError)),
        (AuthenticationFailed, Some(AuthError)),
        (PermissionDenied, Some(CiExitCode::PermissionDenied)),
        (BillingExhausted, Some(BudgetOrTimeoutExceeded)),
        (RateLimited, Some(BudgetOrTimeoutExceeded)),
        (ContextLimitExceeded, Some(BudgetOrTimeoutExceeded)),
        (Timeout, Some(BudgetOrTimeoutExceeded)),
        (Cancelled, Some(Interrupted)),
        (Overloaded, None),
        (Disconnected, None),
        (InternalError, None),
    ] {
        assert_eq!(CiExitCode::from_error_code(error), code);
        assert_eq!(
            ResultErrorCategory::from_error_code(error).ci_exit_code(),
            code
        );
    }
}

#[test]
fn stop_reason_all_eleven_variants_and_null() {
    use ProtocolStopReason::*;

    let mut result = success();
    result.stop_reason = None;
    assert!(result.to_json_value()["stop_reason"].is_null());
    assert_eq!(
        ResultObject::from_json_value(&result.to_json_value())
            .expect("a null stop reason must decode as absent")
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
        let value = parse(&result.to_json_line())
            .expect("each stop reason must produce a valid result line");
        assert_eq!(reason.as_str(), wire_name);
        assert_eq!(ProtocolStopReason::parse(wire_name), Some(reason));
        assert_eq!(value["stop_reason"], wire_name);
        assert_eq!(value["subtype"], expected_subtype.as_str());
        assert_eq!(value["is_error"], reason == Pending);
        assert_eq!(result.is_error(), reason == Pending);
        let decoded = ResultObject::from_json_value(&value)
            .expect("the result decoder must accept every known stop reason");
        assert_eq!(decoded.stop_reason, Some(reason));
        assert_eq!(decoded.subtype, expected_subtype);
    }
    let mut pending_success = success().to_json_value();
    pending_success["stop_reason"] = "pending".into();
    assert_eq!(
        ResultObject::from_json_value(&pending_success)
            .expect("a pending success must decode before subtype normalization is checked")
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
    result.structured_output =
        Some(parse(r#"{"value":1}"#).expect("structured output fixture must be a JSON object"));
    result.budget = Some(ResultBudget {
        kind: BudgetKind::Turn,
        limit: f64::INFINITY,
        used: f64::NAN,
    });

    let value =
        parse(&result.to_json_line()).expect("nonfinite costs must normalize to valid result JSON");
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
    let decoded = ResultObject::from_json_value(&value)
        .expect("normalized usage and permission denials must decode");
    assert_eq!(decoded.permission_denials, result.permission_denials);
    assert_eq!(decoded.usage.input, 9_007_199_254_740_992);

    result.subtype = ResultSubtype::ErrorBudget;
    let value = parse(&result.to_json_line())
        .expect("a budget error with nonfinite limits must encode as valid JSON");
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
    value
        .as_object_mut()
        .expect("the success result must be an object before removing usage")
        .shift_remove("usage");
    assert_eq!(
        ResultObject::from_json_value(&value)
            .expect_err("a result without usage must be rejected")
            .to_string(),
        "Invalid field 'usage': expected an object, got missing field"
    );
}

#[test]
fn result_diagnostics_report_nested_paths_and_expected_types() {
    let mut value = parse(include_str!("golden/result_budget.jsonl"))
        .expect("the budget golden must parse before field mutation");
    let cases = [
        (
            "/is_error",
            json!("true"),
            "Invalid field 'is_error': expected a boolean, got string",
        ),
        (
            "/budget/limit",
            json!(false),
            "Invalid field 'budget.limit': expected a number, got boolean",
        ),
        (
            "/permission_denials",
            json!([{"tool_name":"read","reason":7,"target":"file"}]),
            "Invalid field 'permission_denials[0].reason': expected a string, got number",
        ),
        (
            "/usage/input",
            json!(-1),
            "Invalid field 'usage.input': expected an unsigned 64-bit integer",
        ),
    ];
    for (path, invalid, expected) in cases {
        let previous = std::mem::replace(value.pointer_mut(path).expect("golden field"), invalid);
        assert_eq!(
            ResultObject::from_json_value(&value)
                .expect_err("a result field with the wrong wire type must be rejected")
                .to_string(),
            expected
        );
        *value
            .pointer_mut(path)
            .expect("the mutated field must remain addressable for restoration") = previous;
    }
}

#[test]
fn refusal_content_blocks_round_trip_without_affecting_legacy_results() {
    let mut result = success();
    assert!(result.to_json_value().get("content_blocks").is_none());
    result.subtype = ResultSubtype::ErrorDuringExecution;
    result.content_blocks = Some(vec![
        ResultContentBlock {
            kind: ResultContentKind::Text,
            text: "before".into(),
        },
        ResultContentBlock {
            kind: ResultContentKind::Refusal,
            text: "拒答".into(),
        },
    ]);
    let value = result.to_json_value();
    assert_eq!(value["content_blocks"][0]["kind"], "text");
    assert_eq!(value["content_blocks"][1]["kind"], "refusal");
    assert_eq!(
        ResultObject::from_json_value(&value)
            .expect("text and refusal blocks must decode in the same result"),
        result
    );
    let mut invalid = value;
    invalid["content_blocks"][1]["kind"] = "unknown".into();
    assert!(ResultObject::from_json_value(&invalid).is_err());
}
