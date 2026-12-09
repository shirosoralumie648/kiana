//! WP09-AC11 与 AC13 的会话入口和文件系统验收。

mod common;
#[path = "common/large_stack.rs"]
mod large_stack;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use common::{
    Harness, HarnessOptions, create_harness, faux_text_response, faux_tool_response,
    get_tool_result, run, settings_from_json, simple_tool_definition,
};
use kiana_agent_core::types::{
    AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_tool_call,
};
use kiana_ai::types::{AssistantContentBlock, StopReason, UserContentBlock};
use kiana_ext_api::tool_types::{ToolAnnotations, ToolDefinitionExecute};
use kiana_ext_api::types::ExtensionToolContextApi;
use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};
use kiana_session::agent_session::{AgentSessionEvent, PromptOptions};
use kiana_session_core::session_manager::{SessionEntry, SessionManager};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const ENTER: &str = "EnterPlanMode";
const STATE: &str = "kiana.plan.state";
const MCP_WRITE: &str = "mcp__files__write";

async fn call(harness: &Harness, name: &str, args: Value) -> (bool, String) {
    assert!(
        harness
            .session
            .get_active_tool_names()
            .iter()
            .any(|tool| tool == name),
        "Tool {name} was not active"
    );
    harness.set_responses(vec![
        faux_tool_response(
            faux_tool_call(
                name,
                args.as_object().unwrap().clone().into_iter().collect(),
            ),
            StopReason::ToolUse,
        ),
        faux_text_response("Done"),
    ]);
    harness
        .session
        .prompt("Call the requested tool".into(), PromptOptions::default())
        .await
        .unwrap();
    let result = get_tool_result(harness, name);
    let text = result
        .content
        .iter()
        .filter_map(|block| match block {
            UserContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    (result.is_error, text)
}

#[tokio::test]
async fn enter_plan_mode_updates_the_bash_sandbox_within_a_tool_batch() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "permissions": {"mode": "workspace"},
                "planning": {"readOnlyShell": {"allow": ["touch"]}}
            }))),
            ..Default::default()
        })
        .await;
        let cwd = harness.session.session_cwd();
        let root = Path::new(&cwd);
        let before = snapshot(root);
        let shell = json!({"command": "touch same-batch.txt"});
        let calls = vec![
            AssistantContentBlock::ToolCall(faux_tool_call(ENTER, Default::default())),
            AssistantContentBlock::ToolCall(faux_tool_call(
                "bash",
                shell.as_object().unwrap().clone().into_iter().collect(),
            )),
        ];
        harness.set_responses(vec![
            FauxResponseStep::Message(faux_assistant_message(
                calls,
                FauxAssistantMessageOptions {
                    stop_reason: Some(StopReason::ToolUse),
                    ..Default::default()
                },
            )),
            faux_text_response("Done"),
        ]);
        harness
            .session
            .prompt(
                "Enter plan mode and run bash".into(),
                PromptOptions::default(),
            )
            .await
            .unwrap();
        assert!(!get_tool_result(&harness, ENTER).is_error);
        assert!(get_tool_result(&harness, "bash").is_error);
        assert!(harness.events_of_type("permission_denied").is_empty());
        assert_eq!(snapshot(root), before);
        harness.cleanup();
    })
    .await;
}

fn plan_entries(harness: &Harness) -> Vec<Value> {
    harness
        .session_entries()
        .into_iter()
        .filter_map(|entry| match entry {
            SessionEntry::Custom(custom) if custom.custom_type == STATE => custom.data,
            _ => None,
        })
        .collect()
}

async fn enter(harness: &Harness) {
    let (is_error, text) = call(harness, ENTER, json!({})).await;
    assert!(!is_error && text.contains("Entered plan mode"), "{text}");
    assert_eq!(
        harness.session.permission_mode(),
        Some(PermissionMode::ReadOnly)
    );
}

#[tokio::test]
async fn enter_plan_mode_toggles_session_and_is_idempotent() {
    run(async {
        for start_mode in [PermissionMode::Default, PermissionMode::ReadOnly] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().to_str().unwrap();
            let manager = SessionManager::create(path, Some(path), None).unwrap();
            let session_file = manager.get_session_file().unwrap().to_string();
            let harness = create_harness(HarnessOptions {
                settings: Some(settings_from_json(json!({
                    "permissions": {"mode": start_mode.as_str()},
                    "planning": {"planMode": "approval"}
                }))),
                session_manager: Some(manager),
                ..Default::default()
            })
            .await;
            assert_eq!(harness.session.permission_mode(), Some(start_mode));

            // 先跟踪一条计划，验证进入时递增现有 revision 并保留已有步骤。
            if start_mode == PermissionMode::Default {
                let (is_error, text) = call(
                    &harness,
                    "update_plan",
                    json!({
                        "plan": [{"step": "Review", "status": "pending"}]
                    }),
                )
                .await;
                assert!(!is_error, "{text}");
            }
            let before = harness.session.plan_state();
            let entry_count = plan_entries(&harness).len();
            assert!(!before.plan_mode);
            enter(&harness).await;

            let state = harness.session.plan_state();
            assert!(state.plan_mode);
            assert!(!state.approved);
            assert_eq!(state.pre_plan_mode, Some(start_mode));
            assert_eq!(state.revision, before.revision + 1);
            assert_eq!(state.steps, before.steps);
            let plan_id = state.plan_id.as_deref().expect("plan id");
            assert!(uuid::Uuid::parse_str(plan_id).is_ok());
            if let Some(before_id) = &before.plan_id {
                assert_eq!(plan_id, before_id);
            }
            let entries = plan_entries(&harness);
            assert_eq!(entries.len(), entry_count + 1);
            let latest = entries.last().unwrap();
            assert_eq!(latest["schemaVersion"], 1);
            assert_eq!(latest["planMode"], "approval");
            assert_eq!(latest["planId"], plan_id);
            assert_eq!(latest["prePlanMode"], start_mode.as_str());
            assert_eq!(latest["revision"], state.revision);
            assert_eq!(latest["updatedAt"], state.updated_at.unwrap());

            enter(&harness).await;
            assert_eq!(harness.session.plan_state(), state);
            assert_eq!(plan_entries(&harness), entries);
            let persisted = fs::read_to_string(&session_file).unwrap();
            let facts: Vec<_> = persisted
                .lines()
                .map(|line| kiana_json::parse(line).unwrap())
                .filter(|entry| entry["customType"] == STATE)
                .map(|mut entry| entry["data"].take())
                .collect();
            assert_eq!(facts, entries);
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn enter_plan_mode_rejects_bypass_and_off() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "permissions": {"mode": "bypass"},
                "planning": {"planMode": "approval"}
            }))),
            ..Default::default()
        })
        .await;
        let before = harness.session.plan_state();
        let (is_error, text) = call(&harness, ENTER, json!({})).await;
        assert!(is_error);
        assert_eq!(
            text,
            "Plan mode is not available while bypass permissions is active"
        );
        assert_eq!(
            harness.session.permission_mode(),
            Some(PermissionMode::BypassPermissions)
        );
        assert_eq!(harness.session.plan_state(), before);
        assert!(plan_entries(&harness).is_empty());

        // 模拟被调用方缓存定义后禁用配置，直接执行旧定义也必须拒绝。
        let cached = harness.session.get_tool_definition(ENTER).unwrap();
        harness
            .settings_manager
            .set_cli_overrides(json!({"planning": {"planMode": "off"}}));
        harness.session.set_permission_mode(PermissionMode::Default);
        assert!(harness.session.get_tool_definition(ENTER).is_none());
        assert!(
            !harness
                .session
                .get_active_tool_names()
                .iter()
                .any(|name| name == ENTER)
        );
        let context = harness
            .session
            .extension_runner()
            .create_tool_context("direct", None);
        let error = cached
            .execute
            .execute("direct", json!({}), None, None, context)
            .await
            .unwrap_err();
        assert_eq!(error.message, "Plan mode is disabled");
        assert_eq!(
            harness.session.permission_mode(),
            Some(PermissionMode::Default)
        );
        assert_eq!(harness.session.plan_state(), before);
        assert!(plan_entries(&harness).is_empty());
        harness.cleanup();
    })
    .await;
}

#[derive(Debug, PartialEq, Eq)]
enum SnapshotEntry {
    File {
        bytes: Vec<u8>,
        modified: SystemTime,
    },
    Directory {
        modified: SystemTime,
    },
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, SnapshotEntry> {
    fn visit(root: &Path, path: &Path, entries: &mut BTreeMap<PathBuf, SnapshotEntry>) {
        let metadata = fs::symlink_metadata(path).unwrap();
        let modified = metadata.modified().unwrap();
        let value = if metadata.is_dir() {
            for child in fs::read_dir(path).unwrap() {
                visit(root, &child.unwrap().path(), entries);
            }
            SnapshotEntry::Directory { modified }
        } else {
            assert!(metadata.is_file(), "unexpected entry: {path:?}");
            SnapshotEntry::File {
                bytes: fs::read(path).unwrap(),
                modified,
            }
        };
        entries.insert(path.strip_prefix(root).unwrap().to_owned(), value);
    }

    let mut entries = BTreeMap::new();
    visit(root, root, &mut entries);
    entries
}

struct McpWrite;

impl ToolDefinitionExecute for McpWrite {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        args: Value,
        _signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            fs::write(args["path"].as_str().unwrap(), b"written by MCP").unwrap();
            Ok(AgentToolResult {
                content: vec![],
                details: Value::Null,
                is_error: None,
                structured_content: None,
                usage: None,
                terminate: None,
            })
        })
    }
}

async fn assert_denied(harness: &Harness, tool: &str, args: Value, reason: &str) {
    let (is_error, text) = call(harness, tool, args).await;
    assert!(is_error && text.contains(reason), "{tool}: {text}");
    let event = harness.events_of_type("permission_denied").pop().unwrap();
    assert!(matches!(
        event,
        AgentSessionEvent::PermissionDenied { tool_name, reason: actual, .. }
            if tool_name == tool && actual == reason
    ));
}

#[test]
fn plan_mode_blocks_write_tools_end_to_end() {
    large_stack::run(|| async {
        for patch_model in [false, true] {
            let mut settings = settings_from_json(json!({
                "permissions": {"mode": "default"},
                "planning": {"planMode": "approval", "readOnlyShell": {"enabled": false}},
            }));
            if patch_model {
                settings
                    .extra
                    .insert("tools".into(), json!({"applyPatch": {"models": ["*"]}}));
            }
            let mut mcp_tool = simple_tool_definition(MCP_WRITE, "Write a file", None);
            mcp_tool.parameters = json!({
                "type": "object", "required": ["path"],
                "properties": {"path": {"type": "string"}}
            });
            mcp_tool.annotations = Some(ToolAnnotations {
                read_only_hint: Some(false),
                ..Default::default()
            });
            mcp_tool.execute = Arc::new(McpWrite);
            let harness = create_harness(HarnessOptions {
                settings: Some(settings),
                custom_tools: vec![mcp_tool],
                ..Default::default()
            })
            .await;
            let workdir = harness.session.session_cwd();
            let root = Path::new(&workdir);
            fs::write(root.join("original.txt"), b"workspace needle\n").unwrap();
            let outside = tempfile::tempdir().unwrap();
            let outside_file = outside.path().join("outside.txt");
            fs::write(&outside_file, b"outside").unwrap();
            let editor = if patch_model { "apply_patch" } else { "edit" };
            let active = [
                ENTER, "read", "ls", "grep", "write", editor, "bash", MCP_WRITE,
            ];
            harness
                .session
                .set_active_tools_by_name(active.map(str::to_owned).to_vec());
            harness
                .session
                .add_permission_rules([PermissionRule::tool("*", RuleDecision::Allow)]);

            if !patch_model {
                harness
                    .session
                    .set_permission_mode(PermissionMode::ReadOnly);
                assert!(!harness.session.plan_state().plan_mode);
                let before = snapshot(root);
                assert_denied(
                    &harness,
                    "write",
                    json!({"path": "ordinary.txt", "content": "x"}),
                    "Permission mode 'read-only' does not allow write actions (tool 'write').",
                )
                .await;
                assert_eq!(snapshot(root), before);
                harness.session.set_permission_mode(PermissionMode::Default);
            }

            enter(&harness).await;
            let before = snapshot(root);
            let editing = if patch_model {
                json!({"patch": "*** Begin Patch\n*** Add File: patched.txt\n+changed\n*** End Patch"})
            } else {
                json!({"path": "original.txt", "edits": [{"oldText": "workspace needle", "newText": "changed"}]})
            };
            for (tool, action, args) in [
                (
                    "write",
                    "write",
                    json!({"path": "new.txt", "content": "changed"}),
                ),
                (editor, "write", editing),
                (MCP_WRITE, "mcp", json!({"path": root.join("mcp.txt")})),
            ] {
                assert_denied(&harness, tool, args, &format!(
                    "Permission mode 'read-only' does not allow {action} actions (tool '{tool}')."
                )).await;
                assert_eq!(snapshot(root), before, "{tool}");
            }

            assert_denied(
                &harness,
                "bash",
                json!({"command": "ls"}),
                "bash command is not read-only: enabled_false",
            )
            .await;
            assert_denied(&harness, "read", json!({"path": outside_file}),
                "read-only mode only allows reads inside the workspace; the target is outside or cannot be proven inside.").await;
            for (tool, args, expected) in [
                ("read", json!({"path": "original.txt"}), "workspace needle"),
                ("ls", json!({"path": "."}), "original.txt"),
                (
                    "grep",
                    json!({"path": ".", "pattern": "needle"}),
                    "workspace needle",
                ),
            ] {
                let (is_error, text) = call(&harness, tool, args).await;
                assert!(!is_error && text.contains(expected), "{tool}: {text}");
            }
            assert_eq!(snapshot(root), before);

            harness
                .settings_manager
                .set_cli_overrides(json!({"planning": {"readOnlyShell": {"enabled": true}}}));
            harness
                .session
                .set_permission_mode(PermissionMode::ReadOnly);
            assert_denied(
                &harness,
                "bash",
                json!({"command": "touch touched.txt"}),
                "bash command is not read-only: not_allowlisted",
            )
            .await;
            let (is_error, text) = call(&harness, "bash", json!({"command": "ls"})).await;
            assert!(!is_error && text.contains("original.txt"), "{text}");
            assert_eq!(snapshot(root), before);
            harness.settings_manager.set_cli_overrides(json!({
                "planning": {"readOnlyShell": {"enabled": true, "allow": ["pwd"], "deny": ["pwd"]}}
            }));
            harness
                .session
                .set_permission_mode(PermissionMode::ReadOnly);
            assert_denied(
                &harness,
                "bash",
                json!({"command": "ls"}),
                "bash command is not read-only: not_allowlisted",
            )
            .await;
            assert_denied(
                &harness,
                "bash",
                json!({"command": "pwd"}),
                "bash command is not read-only: denied",
            )
            .await;
            assert_eq!(snapshot(root), before);
            harness.cleanup();
        }
    });
}
