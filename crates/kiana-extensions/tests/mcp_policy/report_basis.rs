//! 固定只读报表工具，七组结构化结果都通过 outputSchema 形状校验，再逐组离线复验口径。
use super::*;
use kiana_agent_core::{AgentToolError, AgentToolResult};
use kiana_ext_api::tool_types::ToolDefinition;
use kiana_extensions::builtins::mcp::tools::report_basis::{ReportBasis, ReportBasisCheck};
use kiana_mcp::testing::InMemoryTransport;
use std::collections::VecDeque;

const REPORT_NAME: &str = "mcp__reports__monthly_report";

fn report_tool() -> Value {
    json!({
        "name": "monthly_report",
        "description": "Monthly product revenue",
        "inputSchema": {"type": "object", "properties": {}},
        "annotations": {"readOnlyHint": true},
        "outputSchema": {
            "type": "object",
            "properties": {
                "currency": {"type": "string"},
                "amount": {"type": "integer"},
                "shipping": {"type": "integer"},
                "discount": {"type": "integer"},
                "tax": {"type": "string"},
                "complete": {"type": "boolean"},
                "hasMore": {"type": "boolean"},
                "nextCursor": {"type": "string"},
                "total": {"type": "integer"},
                "adjustments": {"type": ["array", "integer"]},
                "items": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "amount": {"type": "integer"},
                            "currency": {"type": "string"}
                        },
                        "required": ["amount"]
                    }
                }
            },
            "required": ["currency", "amount", "shipping", "discount", "adjustments", "items"]
        }
    })
}

struct Reports {
    _server: InMemoryTransport,
    responses: Arc<Mutex<VecDeque<Value>>>,
    calls: Arc<Mutex<usize>>,
}

async fn reports() -> (McpTransportFactory, Reports) {
    let (client, server) = create_in_memory_transport_pair().into_parts();
    let responses = Arc::new(Mutex::new(VecDeque::new()));
    let calls = Arc::new(Mutex::new(0));
    let responder = server.clone();
    let offered = report_tool();
    let replies = responses.clone();
    let recorded = calls.clone();
    server.on_message(move |message| {
        let result = match message["method"].as_str() {
            Some("initialize") => json!({
                "protocolVersion": LATEST_PROTOCOL_VERSION,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "reports", "version": "1"}
            }),
            Some("tools/list") => json!({"tools": [offered.clone()]}),
            Some("tools/call") => {
                *recorded.lock().unwrap() += 1;
                replies.lock().unwrap().pop_front().expect("scripted reply")
            }
            _ => return Ok(()),
        };
        let responder = responder.clone();
        let response = json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
        tokio::spawn(async move {
            responder.send(response).await.unwrap();
        });
        Ok(())
    });
    server.start().await.unwrap();
    let client = Arc::new(client);
    (
        Arc::new(move |_, _, _| client.clone()),
        Reports {
            _server: server,
            responses,
            calls,
        },
    )
}

impl Reports {
    fn reply(&self, structured: Value) {
        self.responses.lock().unwrap().push_back(json!({
            "content": [{"type": "text", "text": "done"}],
            "structuredContent": structured,
            "isError": false
        }));
    }
}

async fn call_report(
    runner: &ExtensionRunner,
    definition: &ToolDefinition,
    id: &str,
) -> Result<AgentToolResult<Value>, AgentToolError> {
    definition
        .execute
        .execute(
            id,
            json!({}),
            None,
            None,
            runner.create_tool_context(id, None),
        )
        .await
}

fn report(amount: i64, item_amount: i64, shipping: i64, discount: i64, tax: &str) -> Value {
    json!({
        "currency": "CNY",
        "amount": amount,
        "shipping": shipping,
        "discount": discount,
        "adjustments": [],
        "tax": tax,
        "complete": true,
        "total": 1,
        "items": [{"amount": item_amount, "currency": "CNY"}]
    })
}

#[tokio::test]
async fn report_basis_checks_seven_structured_results_after_schema_passes() {
    LocalSet::new()
        .run_until(async {
            let _generation = Generation::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            write_json(
                &root.path().join("mcp.json"),
                json!({"mcpServers": {"reports": {"command": "mock", "exposure": "direct"}}}),
            );
            let (transport, reports) = reports().await;
            let runner = start_session(
                root.path(),
                McpExtensionOptions {
                    create_transport: Some(transport),
                    ..Default::default()
                },
            )
            .await;
            wait_for_tool(&runner, REPORT_NAME).await;
            let definition = runner.get_tool_definition(REPORT_NAME).unwrap();
            assert_eq!(
                definition
                    .output_schema
                    .as_ref()
                    .unwrap()
                    .pointer("/properties/structuredContent/properties/amount/type"),
                Some(&json!("integer"))
            );
            let basis = ReportBasis::from_value(&json!({
                "tool": REPORT_NAME,
                "excludes": "shipping",
                "unit": "cents"
            }))
            .unwrap();

            let mut paginated = report(10000, 10000, 2000, 0, "included");
            paginated["hasMore"] = json!(true);
            paginated["nextCursor"] = json!("page-2");
            paginated["total"] = json!(2);

            let cases = [
                (
                    report(10000, 10000, 2000, 0, "included"),
                    "equation_consistent",
                    None,
                ),
                (
                    report(12000, 10000, 2000, 0, "included"),
                    "pending_review",
                    Some((
                        "20",
                        "这一步按不含运费统计，当前返回与明细差 20 元，请核对口径",
                    )),
                ),
                (
                    report(9300, 10000, 2000, 700, "included"),
                    "equation_consistent",
                    None,
                ),
                (
                    report(10000, 10000, 0, 0, "included"),
                    "insufficient_evidence",
                    None,
                ),
                (paginated, "insufficient_evidence", None),
                (
                    report(10000, 10000, 2000, 0, "unclear"),
                    "insufficient_evidence",
                    None,
                ),
                (
                    report(12000, 12000, 2000, 0, "included"),
                    "equation_consistent",
                    None,
                ),
            ];

            for (index, (structured, expected_status, expected_conflict)) in
                cases.into_iter().enumerate()
            {
                reports.reply(structured);
                let result = call_report(&runner, &definition, &format!("report-{index}"))
                    .await
                    .unwrap();
                assert_eq!(result.is_error, None, "case {index}");
                assert_eq!(
                    result.details["outputSchemaCheck"]["status"], "passed",
                    "case {index}"
                );
                let check = basis.check_tool_result(result.structured_content.as_ref());
                assert_eq!(check.status(), expected_status, "case {index}");
                match expected_conflict {
                    Some((difference, message)) => {
                        assert_eq!(
                            check,
                            ReportBasisCheck::PendingReview {
                                difference_cents: 2000,
                                difference_yuan: difference.to_string(),
                                message: message.to_string(),
                            }
                        );
                        assert_eq!(check.model_message(), Some(message));
                        let details = check.details();
                        assert_eq!(details["pendingReview"], true);
                        assert_eq!(details["differenceYuan"], difference);
                        assert_eq!(details["message"], message);
                    }
                    None => {
                        assert_eq!(check.model_message(), None, "case {index}");
                        assert_eq!(check.details()["pendingReview"], false, "case {index}");
                    }
                }
                if index == 4 {
                    assert_eq!(
                        check,
                        ReportBasisCheck::InsufficientEvidence {
                            reason: "分页未取完，明细不完整"
                        }
                    );
                }
                if index == 3 {
                    assert_eq!(
                        check,
                        ReportBasisCheck::InsufficientEvidence {
                            reason: "免邮时无法分辨两种统计口径"
                        }
                    );
                }
                if index == 5 {
                    assert_eq!(
                        check,
                        ReportBasisCheck::InsufficientEvidence {
                            reason: "含税规则不清"
                        }
                    );
                }
                if index == 6 {
                    let note = check.details()["note"].as_str().unwrap().to_string();
                    assert!(note.contains("不能用一条相等关系为整份报表背书"), "{note}");
                }
            }
            assert_eq!(*reports.calls.lock().unwrap(), 7);
            stop_session(&runner).await;
        })
        .await;
}
