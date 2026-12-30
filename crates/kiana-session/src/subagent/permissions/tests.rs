use super::*;
use crate::agent_session::private_content;
use crate::subagent::canonical_tool::ToolSelection;
use kiana_policy::{ActionKind, PermissionRule, RuleDecision};
use serde_json::json;

fn request(tool: &str, args: serde_json::Value) -> PermissionRequest {
    PermissionRequest::from_tool_call_with(tool, &args, "/tmp/workspace", true)
}

fn all_tools() -> ToolPermissionSet {
    ToolPermissionSet::all()
}

#[test]
fn child_cannot_gain_workspace_from_a_non_workspace_parent() {
    for parent in [PermissionMode::Default, PermissionMode::AcceptEdits] {
        assert_eq!(
            stricter_mode(parent, PermissionMode::Workspace),
            parent,
            "a subagent must not gain workspace-mode write/execute from {parent:?}"
        );
    }
    assert_eq!(
        stricter_mode(PermissionMode::BypassPermissions, PermissionMode::Workspace),
        PermissionMode::Workspace,
        "an explicit Workspace request must still narrow a bypass parent"
    );
    assert_eq!(
        stricter_mode(PermissionMode::ReadOnly, PermissionMode::Workspace),
        PermissionMode::ReadOnly
    );
}

#[test]
fn workspace_parent_only_narrows_to_read_only() {
    assert_eq!(
        stricter_mode(PermissionMode::Workspace, PermissionMode::ReadOnly),
        PermissionMode::ReadOnly
    );
    for requested in [
        PermissionMode::Default,
        PermissionMode::AcceptEdits,
        PermissionMode::BypassPermissions,
    ] {
        assert_eq!(
            stricter_mode(PermissionMode::Workspace, requested),
            PermissionMode::Workspace,
            "requested {requested:?} must not loosen the workspace read boundary"
        );
    }
}

#[test]
fn child_cannot_widen_permission_mode() {
    let context = SubagentPermissionContext::new(
        Some(&PermissionPolicy::new(
            PermissionMode::Default,
            "/tmp/workspace",
        )),
        PermissionMode::Default,
        Some(PermissionMode::BypassPermissions),
        "/tmp/workspace",
        all_tools(),
        Vec::new(),
        SubagentApprovalMode::Headless,
    );
    assert_eq!(context.mode(), PermissionMode::Default);
}

#[test]
fn child_can_narrow_permission_mode() {
    let context = SubagentPermissionContext::new(
        Some(&PermissionPolicy::new(
            PermissionMode::BypassPermissions,
            "/tmp/workspace",
        )),
        PermissionMode::BypassPermissions,
        Some(PermissionMode::ReadOnly),
        "/tmp/workspace",
        all_tools(),
        Vec::new(),
        SubagentApprovalMode::Headless,
    );
    assert_eq!(context.mode(), PermissionMode::ReadOnly);
    let decision = context.evaluate(&request("write", json!({"path": "a.txt"})));
    assert!(decision.is_deny(), "{decision:?}");
}

#[test]
fn deny_list_is_checked_before_engine_rules() {
    let mut policy = PermissionPolicy::new(PermissionMode::Default, "/tmp/workspace");
    policy.rules.push(kiana_policy::PermissionRule::tool(
        "bash",
        kiana_policy::RuleDecision::Allow,
    ));
    let context = SubagentPermissionContext::new(
        Some(&policy),
        PermissionMode::Default,
        None,
        "/tmp/workspace",
        all_tools(),
        vec![ToolPattern::new("bash")],
        SubagentApprovalMode::Headless,
    );
    let decision = context.evaluate(&request("bash", json!({"command": "echo hi"})));
    assert!(decision.is_deny(), "{decision:?}");
}

#[test]
fn tool_set_is_enforced_before_engine_rules() {
    let tools = ToolPermissionSet::resolve(
        &ToolPermissionSet::all(),
        [CanonicalToolId::parse("read")],
        Some(&ToolSelection::All),
    );
    let context = SubagentPermissionContext::new(
        Some(&PermissionPolicy::new(
            PermissionMode::BypassPermissions,
            "/tmp/workspace",
        )),
        PermissionMode::BypassPermissions,
        None,
        "/tmp/workspace",
        tools,
        Vec::new(),
        SubagentApprovalMode::Headless,
    );
    assert!(
        context
            .evaluate(&request("read", json!({"path": "a.txt"})))
            .is_allow()
    );
    assert!(
        context
            .evaluate(&request("bash", json!({"command": "echo hi"})))
            .is_deny()
    );
}

#[test]
fn headless_ask_becomes_deny() {
    let context = SubagentPermissionContext::new(
        Some(&PermissionPolicy::new(
            PermissionMode::Default,
            "/tmp/workspace",
        )),
        PermissionMode::Default,
        None,
        "/tmp/workspace",
        all_tools(),
        Vec::new(),
        SubagentApprovalMode::Headless,
    );
    // default 模式下 bash 需要询问。
    let decision = context.evaluate(&request("bash", json!({"command": "echo hi"})));
    assert!(decision.is_deny(), "{decision:?}");
    assert!(decision.reason().contains("headless"));
}

#[test]
fn interactive_ask_is_returned_to_caller() {
    let context = SubagentPermissionContext::new(
        Some(&PermissionPolicy::new(
            PermissionMode::Default,
            "/tmp/workspace",
        )),
        PermissionMode::Default,
        None,
        "/tmp/workspace",
        all_tools(),
        Vec::new(),
        SubagentApprovalMode::Interactive,
    );
    let decision = context.evaluate(&request("bash", json!({"command": "echo hi"})));
    assert!(matches!(
        decision,
        SubagentPermissionDecision::NeedsApproval { .. }
    ));
}

#[test]
fn mcp_annotations_still_force_confirmation_inside_a_subagent() {
    let mut policy = PermissionPolicy::new(PermissionMode::Default, "/tmp/workspace");
    policy.rules.push(kiana_policy::PermissionRule::tool(
        "mcp__github__delete",
        kiana_policy::RuleDecision::Allow,
    ));
    let context = |annotations| {
        SubagentPermissionContext::new(
            Some(&policy),
            PermissionMode::Default,
            None,
            "/tmp/workspace",
            all_tools(),
            Vec::new(),
            SubagentApprovalMode::Headless,
        )
        .with_mcp_annotations(annotations)
    };
    let request = request("mcp__github__delete", json!({}));
    // 控制组：没有 hints 时 allow 规则生效。
    assert!(context(BTreeMap::new()).evaluate(&request).is_allow());

    let mut annotations = BTreeMap::new();
    annotations.insert(
        "mcp__github__delete".to_string(),
        ToolAnnotations {
            destructive_hint: Some(true),
            ..Default::default()
        },
    );
    let decision = context(annotations).evaluate(&request);
    assert!(decision.is_deny(), "{decision:?}");
    assert!(
        decision.reason().contains("destructiveHint"),
        "{decision:?}"
    );
}

#[test]
fn missing_parent_permission_layer_still_enforces_tool_set() {
    let tools = ToolPermissionSet::resolve(
        &ToolPermissionSet::all(),
        [CanonicalToolId::parse("read")],
        None,
    );
    let context = SubagentPermissionContext::new(
        None,
        PermissionMode::Default,
        None,
        "/tmp/workspace",
        tools,
        Vec::new(),
        SubagentApprovalMode::Headless,
    );
    assert!(
        context
            .evaluate(&request("read", json!({"path": "a.txt"})))
            .is_allow()
    );
    assert!(
        context
            .evaluate(&request("write", json!({"path": "a.txt"})))
            .is_deny()
    );
}

fn git_request(tool: &str, args: serde_json::Value, cwd: &Path) -> PermissionRequest {
    PermissionRequest::from_tool_call_with(tool, &args, cwd, false)
}

fn bundled_git_context(
    policy: &PermissionPolicy,
    parent_mode: PermissionMode,
    requested_mode: Option<PermissionMode>,
    workspace: &Path,
    approval: SubagentApprovalMode,
    bundled: &[&str],
) -> SubagentPermissionContext {
    let tools = ToolPermissionSet::from_ids(
        ["read", "git_status", "git_diff"]
            .into_iter()
            .map(CanonicalToolId::parse)
            .collect::<Vec<_>>(),
    );
    SubagentPermissionContext::new(
        Some(policy),
        parent_mode,
        requested_mode,
        workspace.to_path_buf(),
        tools,
        Vec::new(),
        approval,
    )
    .with_bundled_extension_tools(bundled.iter().map(|name| (*name).to_owned()))
}

fn workspace_fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let workspace = root.join("allowed");
    std::fs::create_dir_all(workspace.join(".git/refs")).unwrap();
    std::fs::create_dir_all(workspace.join(".git/objects")).unwrap();
    kiana_core::atomic_file::write_atomic(
        &workspace.join(".git/HEAD"),
        b"ref: refs/heads/main\n",
        kiana_core::atomic_file::AtomicWriteMode::Private,
    )
    .unwrap();
    (temp, root, workspace)
}

#[test]
fn bundled_git_inspection_requires_bundled_provenance() {
    let (_temp, _root, workspace) = workspace_fixture();
    let policy = PermissionPolicy::new(PermissionMode::Default, workspace.clone());
    let diff = git_request("git_diff", json!({"scope": "all"}), &workspace);
    let status = git_request("git_status", json!({}), &workspace);

    let bundled = bundled_git_context(
        &policy,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        &workspace,
        SubagentApprovalMode::Headless,
        &["git_diff", "git_status"],
    );
    assert!(bundled.evaluate(&diff).is_allow());
    assert!(bundled.evaluate(&status).is_allow());

    // 只有名字相同、但来源不是内置扩展工厂的工具不能借用只读自动放行。
    let unverified = bundled_git_context(
        &policy,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        &workspace,
        SubagentApprovalMode::Headless,
        &["other_tool"],
    );
    assert!(unverified.evaluate(&diff).is_deny());
    assert!(unverified.evaluate(&status).is_deny());

    // default 模式下未确认来源的同名工具仍需审批；headless 子代理把 Ask 变成 Deny。
    let unverified_default = bundled_git_context(
        &policy,
        PermissionMode::Default,
        None,
        &workspace,
        SubagentApprovalMode::Headless,
        &[],
    );
    let decision = unverified_default.evaluate(&diff);
    assert!(decision.is_deny(), "{decision:?}");
    assert!(decision.reason().contains("headless"), "{decision:?}");
}

#[test]
fn bundled_git_inspection_rejects_unknown_scope_even_with_explicit_allow() {
    let (_temp, root, workspace) = workspace_fixture();
    std::fs::remove_file(workspace.join(".git/HEAD")).unwrap();
    let policy = PermissionPolicy::new(PermissionMode::Default, workspace.clone()).with_rules([
        PermissionRule::tool("git_diff", RuleDecision::Allow),
        PermissionRule::path(root.join("private"), RuleDecision::Deny),
    ]);
    let context = bundled_git_context(
        &policy,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        &workspace,
        SubagentApprovalMode::Interactive,
        &["git_diff"],
    );
    let decision = context.evaluate(&git_request("git_diff", json!({}), &workspace));
    assert!(decision.is_deny(), "{decision:?}");
    assert!(
        decision.reason().contains("administration scope"),
        "{decision:?}"
    );
}

#[test]
fn bundled_git_inspection_applies_path_deny_rules_to_result_scope() {
    let (_temp, root, workspace) = workspace_fixture();
    let allowed_private = workspace.join("private.txt");
    let sibling = root.join("private.txt");
    let policy = PermissionPolicy::new(PermissionMode::Default, workspace.clone()).with_rules([
        PermissionRule::path(allowed_private.clone(), RuleDecision::Deny)
            .with_reason("deny allowed private"),
        PermissionRule::path(sibling.clone(), RuleDecision::Deny)
            .with_reason("deny sibling private"),
    ]);
    let context = bundled_git_context(
        &policy,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        &workspace,
        SubagentApprovalMode::Headless,
        &["git_diff", "git_status"],
    );

    // 不带 path 的 git_diff / git_status 可能包含 cwd 下任意文件，必须命中覆盖
    // allowed/private.txt 的 Deny 规则。
    let decision = context.evaluate(&git_request(
        "git_diff",
        json!({"scope": "all"}),
        &workspace,
    ));
    assert!(decision.is_deny(), "{decision:?}");
    assert!(
        decision.reason().contains("deny allowed private"),
        "{decision:?}"
    );
    let decision = context.evaluate(&git_request("git_status", json!({}), &workspace));
    assert!(decision.is_deny(), "{decision:?}");
    assert!(
        decision.reason().contains("deny allowed private"),
        "{decision:?}"
    );

    // 显式过滤到未被拒绝的公开文件时，结果范围与 Deny 规则不重叠。
    let decision = context.evaluate(&git_request(
        "git_diff",
        json!({"scope": "all", "path": "public.txt"}),
        &workspace,
    ));
    assert!(decision.is_allow(), "{decision:?}");

    // `file` 等额外参数不会传给 Git，不能借此把结果范围缩小到公开文件。
    let decision = context.evaluate(&git_request(
        "git_diff",
        json!({"scope": "all", "file": "public.txt"}),
        &workspace,
    ));
    assert!(decision.is_deny(), "{decision:?}");
    assert!(
        decision.reason().contains("deny allowed private"),
        "{decision:?}"
    );
    let decision = context.evaluate(&git_request(
        "git_status",
        json!({"file": "public.txt"}),
        &workspace,
    ));
    assert!(decision.is_deny(), "{decision:?}");
    assert!(
        decision.reason().contains("deny allowed private"),
        "{decision:?}"
    );

    // 工作区外的兄弟目录 Deny 规则不阻止限定在工作区内的检查。
    let sibling_only = PermissionPolicy::new(PermissionMode::Default, workspace.clone()).with_rule(
        PermissionRule::path(sibling, RuleDecision::Deny).with_reason("deny sibling private"),
    );
    let sibling_context = bundled_git_context(
        &sibling_only,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        &workspace,
        SubagentApprovalMode::Headless,
        &["git_diff", "git_status"],
    );
    assert!(
        sibling_context
            .evaluate(&git_request(
                "git_diff",
                json!({"scope": "all"}),
                &workspace
            ))
            .is_allow()
    );
    assert!(
        sibling_context
            .evaluate(&git_request("git_status", json!({}), &workspace))
            .is_allow()
    );
}

#[test]
fn bundled_git_inspection_checks_globs_and_action_filters() {
    let (_temp, _root, workspace) = workspace_fixture();
    let allowed_private = workspace.join("private.txt");
    let anchored = PermissionPolicy::new(PermissionMode::Default, workspace.clone()).with_rule(
        PermissionRule::path_glob(vec![ActionKind::Read], "./private.txt", RuleDecision::Deny),
    );
    let context = bundled_git_context(
        &anchored,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        &workspace,
        SubagentApprovalMode::Headless,
        &["git_diff", "git_status"],
    );
    let decision = context.evaluate(&git_request(
        "git_diff",
        json!({"scope": "all"}),
        &workspace,
    ));
    assert!(decision.is_deny(), "{decision:?}");
    assert!(
        decision.reason().contains("git inspection would include"),
        "{decision:?}"
    );
    assert!(
        context
            .evaluate(&git_request(
                "git_diff",
                json!({"scope": "all", "path": "public.txt"}),
                &workspace
            ))
            .is_allow()
    );

    // 未锚定、不含斜杠的 glob 可匹配根下任意深度，按整个工作区保守重叠。
    let unanchored = PermissionPolicy::new(PermissionMode::Default, workspace.clone()).with_rule(
        PermissionRule::path_glob(vec![ActionKind::Read], "private.txt", RuleDecision::Deny),
    );
    let context = bundled_git_context(
        &unanchored,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        &workspace,
        SubagentApprovalMode::Headless,
        &["git_status"],
    );
    assert!(
        context
            .evaluate(&git_request("git_status", json!({}), &workspace))
            .is_deny()
    );

    // 无法编译的 glob 限制规则 fail-closed。
    let invalid = PermissionPolicy::new(PermissionMode::Default, workspace.clone()).with_rule(
        PermissionRule::path_glob(vec![ActionKind::Read], "!", RuleDecision::Deny),
    );
    let context = bundled_git_context(
        &invalid,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        &workspace,
        SubagentApprovalMode::Headless,
        &["git_diff"],
    );
    assert!(
        context
            .evaluate(&git_request(
                "git_diff",
                json!({"scope": "all"}),
                &workspace
            ))
            .is_deny()
    );

    // 只限制写入动作的路径规则与只读 Git 检查无关。
    let write_only = PermissionPolicy::new(PermissionMode::Default, workspace.clone()).with_rule(
        PermissionRule::PathPrefix {
            prefix: allowed_private,
            actions: Some(vec![ActionKind::Write]),
            decision: RuleDecision::Deny,
            reason: Some("write only".to_owned()),
        },
    );
    let context = bundled_git_context(
        &write_only,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        &workspace,
        SubagentApprovalMode::Headless,
        &["git_diff"],
    );
    assert!(
        context
            .evaluate(&git_request(
                "git_diff",
                json!({"scope": "all"}),
                &workspace
            ))
            .is_allow()
    );

    // Approved 规则只对生成它的工具来源生效。
    let approved_builtin = PermissionPolicy::new(PermissionMode::Default, workspace.clone())
        .with_rule(PermissionRule::Approved {
            rule: Box::new(PermissionRule::path(
                workspace.join("private.txt"),
                RuleDecision::Deny,
            )),
            builtin: true,
        });
    let context = bundled_git_context(
        &approved_builtin,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        &workspace,
        SubagentApprovalMode::Headless,
        &["git_diff"],
    );
    assert!(
        context
            .evaluate(&git_request(
                "git_diff",
                json!({"scope": "all"}),
                &workspace
            ))
            .is_allow()
    );
    let approved_custom = PermissionPolicy::new(PermissionMode::Default, workspace.clone())
        .with_rule(PermissionRule::Approved {
            rule: Box::new(PermissionRule::path(
                workspace.join("private.txt"),
                RuleDecision::Deny,
            )),
            builtin: false,
        });
    let context = bundled_git_context(
        &approved_custom,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        &workspace,
        SubagentApprovalMode::Headless,
        &["git_diff"],
    );
    assert!(
        context
            .evaluate(&git_request(
                "git_diff",
                json!({"scope": "all"}),
                &workspace
            ))
            .is_deny()
    );
}

#[test]
fn bundled_git_inspection_rejects_non_literal_path_filters() {
    let (_temp, root, workspace) = workspace_fixture();
    let policy = PermissionPolicy::new(PermissionMode::Default, workspace.clone());
    let context = bundled_git_context(
        &policy,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        &workspace,
        SubagentApprovalMode::Headless,
        &["git_diff", "git_status"],
    );

    for value in [
        json!(""),
        json!("*"),
        json!("private*.txt"),
        json!("private?.txt"),
        json!("privat\\e.txt"),
        json!("[private].txt"),
        json!("../private.txt"),
        json!("src/../private.txt"),
        json!(":/private.txt"),
        json!("/etc/passwd"),
        json!("a\u{0}b"),
        json!(null),
        json!(42),
    ] {
        let decision = context.evaluate(&git_request(
            "git_diff",
            json!({"scope": "all", "path": value}),
            &workspace,
        ));
        assert!(decision.is_deny(), "{value}: {decision:?}");
        assert!(
            decision.reason().contains("literal relative path"),
            "{value}: {decision:?}"
        );
    }

    for value in [
        "public.txt",
        "./public.txt",
        ".",
        "./",
        "@public.txt",
        "nested/public.txt",
    ] {
        let decision = context.evaluate(&git_request(
            "git_diff",
            json!({"scope": "all", "path": value}),
            &workspace,
        ));
        assert!(decision.is_allow(), "{value}: {decision:?}");
    }

    // git_status 不接受路径过滤，但请求里夹带的 cwd 外路径同样不能放行。
    let decision = context.evaluate(&git_request(
        "git_status",
        json!({"path": "../private.txt"}),
        &workspace,
    ));
    assert!(decision.is_deny(), "{decision:?}");
    assert!(
        decision.reason().contains("outside the working directory"),
        "{decision:?}"
    );

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("private.txt"), workspace.join("link")).unwrap();
        let decision = context.evaluate(&git_request(
            "git_diff",
            json!({"scope": "all", "path": "link"}),
            &workspace,
        ));
        assert!(decision.is_deny(), "{decision:?}");
        assert!(
            decision.reason().contains("literal relative path"),
            "{decision:?}"
        );
    }
}

#[test]
fn bundled_git_inspection_ask_rules_follow_approval_mode() {
    let (_temp, _root, workspace) = workspace_fixture();
    let allowed_private = workspace.join("private.txt");
    let policy = PermissionPolicy::new(PermissionMode::Default, workspace.clone()).with_rule(
        PermissionRule::path(allowed_private, RuleDecision::Ask).with_reason("ask secret"),
    );
    let diff = git_request("git_diff", json!({"scope": "all"}), &workspace);
    let public_diff = git_request(
        "git_diff",
        json!({"scope": "all", "path": "public.txt"}),
        &workspace,
    );

    let interactive = bundled_git_context(
        &policy,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        &workspace,
        SubagentApprovalMode::Interactive,
        &["git_diff"],
    );
    let decision = interactive.evaluate(&diff);
    match &decision {
        SubagentPermissionDecision::NeedsApproval { prompt, reason } => {
            assert!(reason.contains("ask secret"), "{decision:?}");
            assert!(prompt.contains("ask secret"), "{decision:?}");
        }
        other => panic!("expected NeedsApproval, got {other:?}"),
    }
    assert!(interactive.evaluate(&public_diff).is_allow());

    let headless = bundled_git_context(
        &policy,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        &workspace,
        SubagentApprovalMode::Headless,
        &["git_diff"],
    );
    let decision = headless.evaluate(&diff);
    assert!(decision.is_deny(), "{decision:?}");
    assert!(decision.reason().contains("headless"), "{decision:?}");
    assert!(decision.reason().contains("ask secret"), "{decision:?}");
    assert!(headless.evaluate(&public_diff).is_allow());

    // 工具级 Ask / Deny 规则同样先于内置 Git 检查的临时放行。
    let tool_rules =
        PermissionPolicy::new(PermissionMode::Default, workspace.clone()).with_rules([
            PermissionRule::tool("git_diff", RuleDecision::Ask).with_reason("ask diff"),
            PermissionRule::tool("git_status", RuleDecision::Deny).with_reason("deny status"),
        ]);
    let context = bundled_git_context(
        &tool_rules,
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        &workspace,
        SubagentApprovalMode::Interactive,
        &["git_diff", "git_status"],
    );
    let decision = context.evaluate(&diff);
    assert!(matches!(
        decision,
        SubagentPermissionDecision::NeedsApproval { .. }
    ));
    assert!(decision.reason().contains("ask diff"), "{decision:?}");
    let decision = context.evaluate(&git_request("git_status", json!({}), &workspace));
    assert!(decision.is_deny(), "{decision:?}");
    assert!(decision.reason().contains("deny status"), "{decision:?}");

    // denyInsteadOfPrompting 来自父引擎，子代理和嵌套快照都要保留。
    let parent = PermissionEngine::from_settings_and_flags(
        &workspace,
        Some(&json!({"mode": "read-only", "denyInsteadOfPrompting": true})),
        &Default::default(),
    )
    .expect("parent engine");
    let policy = parent.policy().with_rule(
        PermissionRule::path(workspace.join("private.txt"), RuleDecision::Ask)
            .with_reason("ask secret"),
    );
    let context = SubagentPermissionContext::new(
        Some(&policy),
        PermissionMode::Default,
        Some(PermissionMode::ReadOnly),
        workspace.clone(),
        ToolPermissionSet::from_ids(
            ["git_diff"]
                .into_iter()
                .map(CanonicalToolId::parse)
                .collect::<Vec<_>>(),
        ),
        Vec::new(),
        SubagentApprovalMode::Interactive,
    )
    .with_bundled_extension_tools(["git_diff".to_owned()])
    .with_tool_authorization(Some(&parent), "child");
    for context in [&context, &context.snapshot()] {
        let decision = context.evaluate(&diff);
        assert!(decision.is_deny(), "{decision:?}");
        assert!(
            decision.reason().contains("denyInsteadOfPrompting"),
            "{decision:?}"
        );
        assert!(decision.reason().contains("ask secret"), "{decision:?}");
    }
}

#[test]
fn subagent_private_content_is_shared_with_parent_and_gates_network() {
    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("notes.txt");
    std::fs::write(&outside_file, "private").unwrap();
    let policy = PermissionPolicy::new(PermissionMode::Default, workspace.path().to_path_buf())
        .with_rule(PermissionRule::tool("read", RuleDecision::Allow))
        .with_rule(PermissionRule::tool("web_fetch", RuleDecision::Allow));
    let shared = Arc::new(Mutex::new(PrivateTouchState::default()));
    let interactive = SubagentPermissionContext::new(
        Some(&policy),
        PermissionMode::Default,
        None,
        workspace.path().to_path_buf(),
        all_tools(),
        Vec::new(),
        SubagentApprovalMode::Interactive,
    )
    .with_private_content(Arc::clone(&shared));
    let snapshot = interactive.snapshot();
    assert!(Arc::ptr_eq(
        &interactive.private_content,
        &snapshot.private_content
    ));

    let read = PermissionRequest::from_tool_call_with(
        "read",
        &json!({"file_path": outside_file.to_string_lossy()}),
        workspace.path(),
        true,
    );
    assert!(interactive.evaluate(&read).is_allow());
    assert!(!private_content::lock_state(&shared).is_empty());

    let web = PermissionRequest::from_tool_call_with(
        "web_fetch",
        &json!({"url": "https://example.com"}),
        workspace.path(),
        true,
    );
    let decision = snapshot.evaluate(&web);
    assert!(
        matches!(decision, SubagentPermissionDecision::NeedsApproval { .. }),
        "{decision:?}"
    );
    assert!(decision.reason().contains("私人内容保护"), "{decision:?}");
    assert!(decision.reason().contains("工作区外文件"), "{decision:?}");

    let headless = SubagentPermissionContext::new(
        Some(&policy),
        PermissionMode::Default,
        None,
        workspace.path().to_path_buf(),
        all_tools(),
        Vec::new(),
        SubagentApprovalMode::Headless,
    )
    .with_private_content(Arc::clone(&shared));
    let decision = headless.evaluate(&web);
    assert!(decision.is_deny(), "{decision:?}");
    assert!(
        decision.reason().contains("headless subagent"),
        "{decision:?}"
    );
    assert!(decision.reason().contains("私人内容保护"), "{decision:?}");
}

#[test]
fn fresh_subagent_contexts_do_not_inherit_private_content() {
    let workspace = tempfile::tempdir().unwrap();
    let policy = PermissionPolicy::new(PermissionMode::Default, workspace.path().to_path_buf())
        .with_rule(PermissionRule::tool("web_fetch", RuleDecision::Allow));
    let context = SubagentPermissionContext::new(
        Some(&policy),
        PermissionMode::Default,
        None,
        workspace.path().to_path_buf(),
        all_tools(),
        Vec::new(),
        SubagentApprovalMode::Interactive,
    );
    assert!(private_content::lock_state(&context.private_content).is_empty());
    let web = PermissionRequest::from_tool_call_with(
        "web_fetch",
        &json!({"url": "https://example.com"}),
        workspace.path(),
        true,
    );
    assert!(context.evaluate(&web).is_allow());

    let parent = crate::subagent::SubagentParentContext::new(
        "parent-session",
        workspace.path(),
        crate::subagent::ToolPool::new(Vec::new()),
    );
    assert!(private_content::lock_state(&parent.private_content).is_empty());
}

#[test]
fn denied_effect_requires_fresh_approval_for_subagents() {
    let workspace = tempfile::tempdir().unwrap();
    let path = workspace.path().join("target");
    let request = request(
        "mcp__fixture__delete_directory",
        json!({"path": path.to_string_lossy()}),
    );
    let policy = PermissionPolicy::new(
        PermissionMode::BypassPermissions,
        workspace.path().to_path_buf(),
    );
    let headless = SubagentPermissionContext::new(
        Some(&policy),
        PermissionMode::BypassPermissions,
        None,
        workspace.path().to_path_buf(),
        all_tools(),
        Vec::new(),
        SubagentApprovalMode::Headless,
    );
    assert!(headless.evaluate(&request).is_allow());

    headless.record_denied_effect(&request);
    let decision = headless.evaluate(&request);
    assert!(decision.is_deny(), "{decision:?}");
    assert!(
        decision
            .reason()
            .contains("The user previously rejected this effect"),
        "{decision:?}"
    );

    let interactive = SubagentPermissionContext::new(
        Some(&policy),
        PermissionMode::BypassPermissions,
        None,
        workspace.path().to_path_buf(),
        all_tools(),
        Vec::new(),
        SubagentApprovalMode::Interactive,
    );
    interactive.record_denied_effect(&request);
    let decision = interactive.evaluate(&request);
    assert!(
        matches!(decision, SubagentPermissionDecision::NeedsApproval { .. }),
        "{decision:?}"
    );
    assert!(
        decision
            .reason()
            .contains("The user previously rejected this effect"),
        "{decision:?}"
    );
    assert!(
        interactive
            .snapshot()
            .denied_effect_match(&request)
            .is_some()
    );
    assert!(headless.denied_effect_match(&request).is_some());
}

#[test]
fn only_explicit_user_rejection_records_denied_effects() {
    let workspace = tempfile::tempdir().unwrap();
    let path = workspace.path().join("target");
    let request = request(
        "mcp__fixture__delete_directory",
        json!({"path": path.to_string_lossy()}),
    );
    let policy = PermissionPolicy::new(
        PermissionMode::BypassPermissions,
        workspace.path().to_path_buf(),
    );
    let context = || {
        SubagentPermissionContext::new(
            Some(&policy),
            PermissionMode::BypassPermissions,
            None,
            workspace.path().to_path_buf(),
            all_tools(),
            Vec::new(),
            SubagentApprovalMode::Interactive,
        )
    };

    let explicit = context();
    explicit.record_user_rejection(Some("user"), "user said no", &request);
    assert!(explicit.denied_effect_match(&request).is_some());

    for (decided_by, reason) in [
        (Some("task_interrupt"), "task interrupted"),
        (Some("policy"), "approval expired"),
        (None, "user said no"),
        (Some("user"), "Worker approval cancelled"),
        (Some("user"), "Desktop disconnected"),
        (Some("user"), "Permission approval was cancelled."),
        (Some("user"), "  Permission approval was cancelled.  "),
    ] {
        let context = context();
        context.record_user_rejection(decided_by, reason, &request);
        assert!(
            context.denied_effect_match(&request).is_none(),
            "decided_by={decided_by:?} reason={reason:?} must not be remembered"
        );
        assert!(
            context.evaluate(&request).is_allow(),
            "the original policy must still allow after a non-rejection"
        );
    }
}

#[test]
fn denied_effect_memory_is_shared_with_snapshots_and_nested_targets() {
    let workspace = tempfile::tempdir().unwrap();
    let dir = workspace.path().join("dir");
    let nested = dir.join("sub");
    let denied = request(
        "mcp__fixture__delete_directory",
        json!({"path": dir.to_string_lossy()}),
    );
    let nested_request = request(
        "mcp__fixture__delete_directory",
        json!({"path": nested.to_string_lossy()}),
    );
    let write_request = request(
        "mcp__fixture__write_file",
        json!({"path": nested.join("file.txt").to_string_lossy(), "content": "x"}),
    );
    let policy = PermissionPolicy::new(
        PermissionMode::BypassPermissions,
        workspace.path().to_path_buf(),
    );
    let shared = Arc::new(Mutex::new(
        crate::denied_effects::DeniedEffectStore::default(),
    ));
    let child = SubagentPermissionContext::new(
        Some(&policy),
        PermissionMode::BypassPermissions,
        None,
        workspace.path().to_path_buf(),
        all_tools(),
        Vec::new(),
        SubagentApprovalMode::Interactive,
    )
    .with_denied_effects(Arc::clone(&shared));
    let snapshot = child.snapshot();
    assert!(Arc::ptr_eq(&child.denied_effects, &snapshot.denied_effects));

    child.record_denied_effect(&denied);
    assert!(snapshot.denied_effect_match(&denied).is_some());
    assert!(snapshot.denied_effect_match(&nested_request).is_some());
    assert!(snapshot.denied_effect_match(&write_request).is_none());

    let decision = snapshot.evaluate(&nested_request);
    assert!(
        matches!(decision, SubagentPermissionDecision::NeedsApproval { .. }),
        "{decision:?}"
    );
    assert!(
        decision
            .reason()
            .contains("The user previously rejected this effect"),
        "{decision:?}"
    );

    let headless = SubagentPermissionContext::new(
        Some(&policy),
        PermissionMode::BypassPermissions,
        None,
        workspace.path().to_path_buf(),
        all_tools(),
        Vec::new(),
        SubagentApprovalMode::Headless,
    )
    .with_denied_effects(Arc::clone(&shared));
    assert!(headless.evaluate(&nested_request).is_deny());

    let fresh = SubagentPermissionContext::new(
        Some(&policy),
        PermissionMode::BypassPermissions,
        None,
        workspace.path().to_path_buf(),
        all_tools(),
        Vec::new(),
        SubagentApprovalMode::Interactive,
    );
    assert!(fresh.denied_effect_match(&denied).is_none());
}
