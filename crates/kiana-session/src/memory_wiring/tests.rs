use super::*;
use kiana_memory::WriteOpKind;
use kiana_policy::{PermissionMode, PermissionPolicy, PermissionRule, RuleDecision};
use std::time::Duration;
use tempfile::tempdir;

fn options(root: &std::path::Path) -> MemoryWiringOptions {
    MemoryWiringOptions {
        enabled: true,
        auto_extract: false,
        root: Some(root.to_path_buf()),
        user_scope: false,
        user_root: None,
        session_dir: None,
    }
}

#[test]
fn permission_gate_can_be_enabled_after_construction() {
    let temp = tempdir().expect("temp");
    let cwd = temp.path().to_string_lossy().into_owned();
    let paths = ScopePaths::legacy_project_at(&cwd);
    let writes = MemoryWritePolicy::default();
    let scope = ScopeMemory::new(paths, &MemoryConfig::default(), &writes, None, false, &cwd)
        .expect("scope");
    assert!(
        scope.gate().is_none(),
        "构造时没有引擎，槽位应为空而不是固化 deny-all"
    );
    scope.enable_permission_gate(bypass_engine(temp.path()), &cwd, &writes);
    let gate = scope.gate().expect("gate installed");
    let request = WriteRequest {
        scope: MemoryScope::Project,
        source: WriteSource::Tool,
        intents: vec![WriteIntent {
            kind: WriteOpKind::Add,
            id: None,
            name: Some("rule".to_string()),
        }],
    };
    gate.authorize(&request)
        .expect("bypass engine allows memory writes");
}

fn bypass_engine(cwd: &std::path::Path) -> Arc<PermissionEngine> {
    Arc::new(PermissionEngine::new(PermissionPolicy::new(
        PermissionMode::BypassPermissions,
        cwd,
    )))
}

fn read_only_engine(cwd: &std::path::Path) -> Arc<PermissionEngine> {
    Arc::new(PermissionEngine::new(PermissionPolicy::new(
        PermissionMode::ReadOnly,
        cwd,
    )))
}

fn default_engine(cwd: &std::path::Path) -> Arc<PermissionEngine> {
    Arc::new(PermissionEngine::new(PermissionPolicy::new(
        PermissionMode::Default,
        cwd,
    )))
}

fn engine_with_denied_path(cwd: &Path, path: &Path) -> Arc<PermissionEngine> {
    Arc::new(PermissionEngine::new(
        PermissionPolicy::new(PermissionMode::Default, cwd).with_rule(
            PermissionRule::path(path, RuleDecision::Deny)
                .with_reason(format!("memory path blocked: {}", path.display())),
        ),
    ))
}

#[test]
fn deny_rule_wins_over_auto_approve() {
    let dir = tempdir().unwrap();
    let cwd = dir.path().to_str().unwrap();
    let paths = ScopePaths::legacy_project_at(cwd);
    let blocked_path = paths.entry_path("blocked");
    let resolution = MemoryResolution {
        enabled: true,
        options: options(&paths.root),
        config: MemoryConfig::default(),
        writes: MemoryWritePolicy::default(),
        diagnostics: Vec::new(),
    };
    let memory = SessionMemory::new_resolved(
        &resolution,
        cwd,
        Some(engine_with_denied_path(dir.path(), &blocked_path)),
        false,
    )
    .unwrap()
    .unwrap();
    let add = WriteBatch::new().add(MemoryEntryDraft::new(
        "aaa",
        "release cadence",
        MemoryType::Project,
        "body",
    ));
    let scope = MemoryScope::Project;
    assert!(matches!(
        memory
            .write_authorization(scope, &add, WriteSource::Tool)
            .unwrap()
            .1,
        GateResolution::NeedsApproval { .. }
    ));
    let batch = add.replace(
        "blocked",
        MemoryEntryDraft::new("blocked", "release cadence", MemoryType::Project, "body"),
    );
    let (request, authorization) = memory
        .write_authorization(scope, &batch, WriteSource::Extraction)
        .unwrap();
    assert!(
        matches!(authorization, GateResolution::Denied { reason } if reason.contains("blocked.md"))
    );

    // Session approval and an exact token cannot override a Deny at apply time.
    memory
        .scope(scope)
        .unwrap()
        .gate()
        .unwrap()
        .record_session_approval(scope, WriteSource::Extraction);
    memory.approve_write(&request);
    let error = memory
        .apply(scope, batch, WriteSource::Extraction)
        .unwrap_err();
    assert!(
        matches!(error, MemoryError::PermissionDenied { reason } if reason.contains("blocked.md"))
    );
    assert!(!blocked_path.exists());
    assert!(!paths.entry_path("aaa").exists());
    assert!(
        memory
            .audit(scope)
            .unwrap()
            .iter()
            .all(|entry| entry.outcome != "applied")
    );
}

#[test]
fn invalid_memory_id_is_denied_before_engine() {
    for (engine_enabled, permissions_disabled) in [(true, false), (false, false), (false, true)] {
        let dir = tempdir().unwrap();
        let root = dir.path().join(".kiana/memory");
        let memory = SessionMemory::new(
            &options(&root),
            dir.path().to_str().unwrap(),
            engine_enabled.then(|| default_engine(dir.path())),
            permissions_disabled,
            true,
        )
        .unwrap()
        .unwrap();
        let scope = MemoryScope::Project;
        let long_id = "a".repeat(65);
        for id in ["../../evil", "a/b", "UPPER", "", &long_id] {
            let batch = WriteBatch::new().replace(
                id,
                MemoryEntryDraft::new("valid-name", "description", MemoryType::Project, "body"),
            );
            let expected = format!("invalid memory entry id: {id}");
            let (_, authorization) = memory
                .write_authorization(scope, &batch, WriteSource::Tool)
                .unwrap();
            assert!(
                matches!(authorization, GateResolution::Denied { reason } if reason == expected)
            );
            let error = memory.apply(scope, batch, WriteSource::Tool).unwrap_err();
            assert!(
                matches!(error, MemoryError::PermissionDenied { reason } if reason == expected)
            );
        }
        assert!(!dir.path().join(".kiana/evil.md").exists());
        assert!(!dir.path().join("evil.md").exists());
        assert!(
            std::fs::read_dir(root.join("topics"))
                .unwrap()
                .next()
                .is_none()
        );
        assert!(
            memory
                .audit(scope)
                .unwrap()
                .iter()
                .all(|entry| entry.outcome == "rejected")
        );
    }
}

#[test]
fn trusted_writes_when_permissions_disabled_are_audited_and_redacted() {
    let dir = tempdir().unwrap();
    let cwd = dir.path().to_str().unwrap();
    let paths = ScopePaths::legacy_project_at(cwd);
    let memory = SessionMemory::new(&options(&paths.root), cwd, None, true, true)
        .unwrap()
        .unwrap();
    // Injecting an engine later must leave a Trusted slot in place.
    memory.enable_permission_gate(read_only_engine(dir.path()), cwd);
    let secret = format!("sk-ant-api03-{}", "A".repeat(40));
    let batch = WriteBatch::new().add(MemoryEntryDraft::new(
        "redaction",
        "test redaction",
        MemoryType::User,
        format!("Example credential: {secret}"),
    ));
    let scope = MemoryScope::Project;
    memory.apply(scope, batch, WriteSource::Tool).unwrap();
    let body = std::fs::read_to_string(paths.entry_path("redaction")).unwrap();
    assert!(body.contains("[REDACTED_API_KEY]"));
    assert!(!body.contains(&secret));
    assert!(memory.audit(scope).unwrap().iter().any(|entry| {
        entry.source == "tool" && entry.outcome == "applied" && entry.redactions >= 1
    }));
}

#[test]
fn memory_writes_fail_closed_without_engine() {
    let dir = tempdir().unwrap();
    let cwd = dir.path().to_str().unwrap();
    let paths = ScopePaths::legacy_project_at(cwd);
    let memory = SessionMemory::new(&options(&paths.root), cwd, None, false, true)
        .unwrap()
        .unwrap();
    let scope = MemoryScope::Project;
    let batch = WriteBatch::new().add(MemoryEntryDraft::new(
        "cadence",
        "release cadence",
        MemoryType::User,
        "body",
    ));
    let error = memory
        .apply(scope, batch.clone(), WriteSource::Tool)
        .unwrap_err();
    assert!(matches!(error, MemoryError::PermissionDenied { reason }
        if reason == "memory writes require the permission layer to be enabled"));
    assert!(!paths.entry_path("cadence").exists());

    memory.enable_permission_gate(bypass_engine(dir.path()), cwd);
    memory.apply(scope, batch, WriteSource::Tool).unwrap();
    assert!(paths.entry_path("cadence").is_file());
}

struct FixedBridge {
    response: Result<String, String>,
    calls: Mutex<usize>,
}

impl MemoryModelBridge for FixedBridge {
    fn complete<'a>(
        &'a self,
        _: &'static str,
        _system: &'a str,
        _user: &'a str,
        _max_tokens: u64,
        _: Option<tokio_util::sync::CancellationToken>,
    ) -> BoxFuture<'a, Result<String, String>> {
        *lock(&self.calls) += 1;
        let response = self.response.clone();
        Box::pin(async move { response })
    }
}

struct CapturingBridge {
    response: Result<String, String>,
    users: Mutex<Vec<String>>,
}

impl MemoryModelBridge for CapturingBridge {
    fn complete<'a>(
        &'a self,
        _: &'static str,
        _system: &'a str,
        user: &'a str,
        _max_tokens: u64,
        _: Option<tokio_util::sync::CancellationToken>,
    ) -> BoxFuture<'a, Result<String, String>> {
        lock(&self.users).push(user.to_string());
        let response = self.response.clone();
        Box::pin(async move { response })
    }
}

#[tokio::test]
async fn memory_trust_gates_project_index_and_recall_but_preserves_user_scope() {
    let dir = tempdir().unwrap();
    let cwd = dir.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let wiring = MemoryWiringOptions {
        user_root: Some(dir.path().join("user")),
        ..MemoryWiringOptions::enabled()
    };
    let open = |wiring, trusted| {
        SessionMemory::new(
            wiring,
            cwd.to_str().unwrap(),
            Some(bypass_engine(&cwd)),
            false,
            trusted,
        )
        .unwrap()
        .unwrap()
    };
    let explicit_root = MemoryWiringOptions {
        root: Some(dir.path().join("explicit-memory")),
        ..wiring.clone()
    };
    {
        let explicit = open(&explicit_root, true);
        for (scope, name) in [
            (MemoryScope::Project, "project-deployment"),
            (MemoryScope::User, "user-deployment"),
        ] {
            explicit
                .apply(
                    scope,
                    WriteBatch::new().add(MemoryEntryDraft::new(
                        name,
                        "friday deployment",
                        MemoryType::User,
                        format!("Friday deployment guidance from {name}."),
                    )),
                    WriteSource::Tool,
                )
                .unwrap();
        }
    }
    let explicit_index =
        ScopePaths::at_root(MemoryScope::Project, dir.path().join("explicit-memory")).index_path;
    let index = std::fs::read_to_string(explicit_index).unwrap();
    assert!(index.contains("project-deployment"));
    for (options, trusted, includes_project) in [
        (&wiring, false, false),
        (&explicit_root, true, true),
        (&explicit_root, false, true),
    ] {
        let memory = open(options, trusted);
        assert_eq!(
            memory.list_entries(MemoryScope::Project).is_ok(),
            includes_project
        );
        let index = memory.system_prompt_index().unwrap();
        assert!(index.contains("user-deployment"), "{index}");
        assert_eq!(
            index.contains("project-deployment"),
            includes_project,
            "{index}"
        );
        let recalled = memory.recall("friday deployment").await.unwrap();
        assert!(recalled.contains("user-deployment"), "{recalled}");
        assert_eq!(
            recalled.contains("project-deployment"),
            includes_project,
            "{recalled}"
        );
    }
}

#[test]
fn empty_index_is_not_injected_and_a_saved_memory_shows_right_away() {
    let dir = tempdir().unwrap();
    let memory = SessionMemory::new(
        &options(dir.path()),
        dir.path().to_str().unwrap(),
        Some(bypass_engine(dir.path())),
        false,
        true,
    )
    .unwrap()
    .expect("memory enabled");

    assert!(memory.system_prompt_index().is_none());

    memory
        .apply(
            MemoryScope::Project,
            WriteBatch::new().add(MemoryEntryDraft::new(
                "store-preference",
                "how the user likes commits",
                MemoryType::User,
                "Use imperative commit subjects.",
            )),
            WriteSource::Tool,
        )
        .expect("write allowed by bypass engine");

    // 用户说“记住”以后，这个会话的下一次请求就要带上，不用等压缩或重开（#289）。
    let index = memory.system_prompt_index().expect("index after a write");
    assert!(index.contains("store-preference"), "index: {index}");
    assert!(!memory.after_compaction().unwrap().changed);
}

#[tokio::test]
async fn summary_changes_refresh_the_prompt_after_compaction() {
    let dir = tempdir().unwrap();
    let paths = ScopePaths::at_root(MemoryScope::Project, dir.path());
    let store = kiana_memory::MemoryStore::open(paths.clone(), MemoryConfig::default()).unwrap();
    MemoryService::trusted(store)
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new(
                "release-checklist",
                "how to release",
                MemoryType::User,
                "Follow the release checklist.",
            )),
            WriteSource::Test,
        )
        .unwrap();
    let memory = SessionMemory::new(
        &options(dir.path()),
        dir.path().to_str().unwrap(),
        Some(bypass_engine(dir.path())),
        false,
        true,
    )
    .unwrap()
    .unwrap();
    let baseline = memory.system_prompt_index();

    std::fs::write(&paths.summary_path, "First release summary.\n").unwrap();
    assert_eq!(memory.system_prompt_index(), baseline);
    let change = memory.after_compaction().unwrap();
    assert!(change.changed);
    assert_eq!(change.previous_revision, change.new_revision);
    assert!(
        memory
            .recall("release")
            .await
            .unwrap()
            .contains("First release summary.")
    );
    assert!(!memory.after_compaction().unwrap().changed);

    std::fs::write(&paths.summary_path, "Updated release summary.\n").unwrap();
    assert!(memory.after_compaction().unwrap().changed);
    assert!(
        memory
            .recall("release")
            .await
            .unwrap()
            .contains("Updated release summary.")
    );

    std::fs::remove_file(&paths.summary_path).unwrap();
    assert!(memory.after_compaction().unwrap().changed);
    assert_eq!(memory.system_prompt_index(), baseline);

    std::fs::write(&paths.summary_path, "Summary to forget.").unwrap();
    assert!(
        memory
            .recall("release")
            .await
            .unwrap()
            .contains("Summary to forget.")
    );
    let entry = memory.list_entries(MemoryScope::Project).unwrap().remove(0);
    memory
        .forget(
            MemoryScope::Project,
            &entry.id,
            "user request",
            WriteSource::Test,
        )
        .unwrap();
    assert!(!paths.summary_path.exists());
    assert!(
        !memory
            .recall("release")
            .await
            .unwrap_or_default()
            .contains("Summary to forget.")
    );
}

#[test]
fn read_only_permissions_deny_memory_writes() {
    let dir = tempdir().unwrap();
    let memory = SessionMemory::new(
        &options(dir.path()),
        dir.path().to_str().unwrap(),
        Some(read_only_engine(dir.path())),
        false,
        true,
    )
    .unwrap()
    .expect("memory enabled");
    let error = memory
        .apply(
            MemoryScope::Project,
            WriteBatch::new().add(MemoryEntryDraft::new(
                "nope",
                "should be denied",
                MemoryType::User,
                "body",
            )),
            WriteSource::Tool,
        )
        .expect_err("read-only must deny memory writes");
    assert!(
        matches!(error, MemoryError::PermissionDenied { .. }),
        "unexpected error: {error}"
    );
    assert!(
        memory
            .list_entries(MemoryScope::Project)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn missing_permission_engine_fails_closed() {
    let dir = tempdir().unwrap();
    let memory = SessionMemory::new(
        &options(dir.path()),
        dir.path().to_str().unwrap(),
        None,
        false,
        true,
    )
    .unwrap()
    .expect("memory enabled");
    let error = memory
        .apply(
            MemoryScope::Project,
            WriteBatch::new().add(MemoryEntryDraft::new(
                "nope",
                "should be denied",
                MemoryType::User,
                "body",
            )),
            WriteSource::Tool,
        )
        .expect_err("no permission engine must fail closed");
    assert!(matches!(error, MemoryError::PermissionDenied { .. }));
}

#[tokio::test]
async fn recall_uses_the_provider_selector_and_falls_back_on_failure() {
    let dir = tempdir().unwrap();
    let memory = SessionMemory::new(
        &options(dir.path()),
        dir.path().to_str().unwrap(),
        Some(bypass_engine(dir.path())),
        false,
        true,
    )
    .unwrap()
    .expect("memory enabled");
    memory
        .apply(
            MemoryScope::Project,
            WriteBatch::new().add(MemoryEntryDraft::new(
                "deployment-rule",
                "never deploy on fridays",
                MemoryType::Feedback,
                "Rule: never deploy on Fridays.\nWhy: weekend coverage is thin.\nHow to apply: block Friday deploys.",
            )),
            WriteSource::Tool,
        )
        .expect("write");
    let entry_id = memory.list_entries(MemoryScope::Project).unwrap()[0]
        .id
        .clone();

    // 模型选择成功：策略必须是 Model，且只注入一条。
    memory.set_model_bridge(Arc::new(FixedBridge {
        response: Ok(format!("[\"{entry_id}\"]")),
        calls: Mutex::new(0),
    }));
    let report = memory.recall_report("deployment friday").await.unwrap();
    assert_eq!(report.strategy, kiana_memory::RecallStrategy::Model);
    assert_eq!(report.selected.len(), 1);
    assert!(report.message.is_some());

    // 模型返回空数组：零选择不注入，也不回退启发式。
    memory.reset_recall();
    memory.set_model_bridge(Arc::new(FixedBridge {
        response: Ok("[]".to_string()),
        calls: Mutex::new(0),
    }));
    let report = memory.recall_report("deployment friday").await.unwrap();
    assert_eq!(report.strategy, kiana_memory::RecallStrategy::None);
    assert!(report.message.is_none());

    // provider 失败：回退关键词启发式，仍然注入。
    memory.reset_recall();
    memory.set_model_bridge(Arc::new(FixedBridge {
        response: Err("provider unavailable".to_string()),
        calls: Mutex::new(0),
    }));
    let report = memory.recall_report("deployment friday").await.unwrap();
    assert_eq!(report.strategy, kiana_memory::RecallStrategy::Heuristic);
    assert!(report.fallback_reason.is_some());
    assert!(report.message.is_some());
}

#[tokio::test]
async fn provider_selector_lists_aliases_only_when_present() {
    let dir = tempdir().unwrap();
    let memory = SessionMemory::new(
        &options(dir.path()),
        dir.path().to_str().unwrap(),
        Some(bypass_engine(dir.path())),
        false,
        true,
    )
    .unwrap()
    .expect("memory enabled");
    memory
        .apply(
            MemoryScope::Project,
            WriteBatch::new()
                .add(MemoryEntryDraft::new(
                    "Annual export",
                    "Annual export",
                    MemoryType::User,
                    "Retain the editable workbook.",
                ))
                .add(MemoryEntryDraft::new(
                    "Zircon",
                    "Zircon",
                    MemoryType::User,
                    "Retain the editable workbook.",
                ))
                .add(MemoryEntryDraft::new(
                    "Standalone note",
                    "Standalone note",
                    MemoryType::User,
                    "Keep a separate note.",
                )),
            WriteSource::Tool,
        )
        .expect("write");
    let now = kiana_memory::now_millis();
    let report = memory
        .project
        .as_ref()
        .unwrap()
        .service
        .dream_consolidate(now)
        .expect("dream");
    assert_eq!(report.merged_duplicates.len(), 1);
    memory.reset_recall();
    let bridge = Arc::new(CapturingBridge {
        response: Ok("[]".to_string()),
        users: Mutex::new(Vec::new()),
    });
    memory.set_model_bridge(bridge.clone());
    let report = memory.recall_report("zircon").await.unwrap();
    assert_eq!(report.strategy, kiana_memory::RecallStrategy::None);
    let users = lock(&bridge.users);
    assert_eq!(users.len(), 1);
    let prompt = &users[0];
    assert!(prompt.contains("- id: annual-export\n"), "{prompt}");
    assert!(prompt.contains("  aliases: Zircon\n"), "{prompt}");
    let standalone = prompt
        .split("- id: ")
        .skip(1)
        .find(|section| section.starts_with("standalone-note"))
        .expect("standalone candidate");
    assert!(!standalone.contains("aliases:"), "{standalone}");
}

#[test]
fn user_and_project_scopes_stay_isolated_and_project_wins_dedup() {
    let dir = tempdir().unwrap();
    let mut wiring = options(&dir.path().join("project"));
    wiring.user_scope = true;
    wiring.user_root = Some(dir.path().join("user"));
    let memory = SessionMemory::new(
        &wiring,
        dir.path().to_str().unwrap(),
        Some(bypass_engine(dir.path())),
        false,
        true,
    )
    .unwrap()
    .expect("memory enabled");

    memory
        .apply(
            MemoryScope::User,
            WriteBatch::new().add(MemoryEntryDraft::new(
                "style",
                "user style",
                MemoryType::User,
                "User scope body: prefer terse answers.",
            )),
            WriteSource::Tool,
        )
        .unwrap();
    memory
        .apply(
            MemoryScope::Project,
            WriteBatch::new().add(MemoryEntryDraft::new(
                "style",
                "project style",
                MemoryType::User,
                "Project scope body: use the repository formatter.",
            )),
            WriteSource::Tool,
        )
        .unwrap();

    assert_eq!(memory.list_entries(MemoryScope::User).unwrap().len(), 1);
    assert_eq!(memory.list_entries(MemoryScope::Project).unwrap().len(), 1);
    assert!(
        dir.path().join("user").join("MEMORY.md").exists(),
        "user scope must live under the configured root"
    );

    // 同名条目在召回时去重，project 优先。
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let report = rt
        .block_on(memory.recall_report("style formatter"))
        .unwrap();
    assert_eq!(report.selected.len(), 1, "{report:?}");
    assert!(
        report.selected[0].body.contains("Project scope body"),
        "{report:?}"
    );

    // forget project 后，user 的同名条目可以再次被召回（不再是重复项）。
    let id = memory.list_entries(MemoryScope::Project).unwrap()[0]
        .id
        .clone();
    memory
        .forget(MemoryScope::Project, &id, "rotate", WriteSource::User)
        .unwrap();
    memory.reset_recall();
    let report = rt.block_on(memory.recall_report("style")).unwrap();
    assert_eq!(report.selected.len(), 1, "{report:?}");
    assert!(
        report.selected[0].body.contains("User scope body"),
        "{report:?}"
    );
}

#[test]
fn user_scope_denied_when_not_configured() {
    let dir = tempdir().unwrap();
    let memory = SessionMemory::new(
        &options(dir.path()),
        dir.path().to_str().unwrap(),
        Some(bypass_engine(dir.path())),
        false,
        true,
    )
    .unwrap()
    .expect("memory enabled");
    let error = memory
        .apply(
            MemoryScope::User,
            WriteBatch::new().add(MemoryEntryDraft::new("x", "x", MemoryType::User, "x")),
            WriteSource::Tool,
        )
        .expect_err("user scope is disabled");
    assert!(matches!(error, MemoryError::InvalidArgument(_)), "{error}");
}

#[test]
fn default_mode_ask_requires_an_approval_token_before_writing() {
    let dir = tempdir().unwrap();
    let wiring = MemoryWiringOptions {
        enabled: true,
        auto_extract: false,
        // 默认 project 路径是 `<cwd>/.kiana/memory`：受保护的 `.kiana` 子目录，
        // default 模式会 Ask。
        root: Some(ScopePaths::legacy_project_at(dir.path()).root),
        user_scope: false,
        user_root: None,
        session_dir: None,
    };
    let memory = SessionMemory::new(
        &wiring,
        dir.path().to_str().unwrap(),
        Some(default_engine(dir.path())),
        false,
        true,
    )
    .unwrap()
    .expect("memory enabled");
    let batch = WriteBatch::new().add(MemoryEntryDraft::new(
        "ask-entry",
        "requires interactive approval",
        MemoryType::User,
        "body",
    ));

    let (request, authorization) = memory
        .write_authorization(MemoryScope::Project, &batch, WriteSource::Tool)
        .unwrap();
    assert!(
        matches!(authorization, GateResolution::NeedsApproval { .. }),
        "default mode must ask before writing under .kiana"
    );

    // 没有审批 token：ask 不是 allow，写入被拒绝。
    let error = memory
        .apply(MemoryScope::Project, batch.clone(), WriteSource::Tool)
        .expect_err("Ask must not write without approval");
    assert!(
        matches!(error, MemoryError::PermissionDenied { .. }),
        "{error}"
    );
    assert!(
        memory
            .list_entries(MemoryScope::Project)
            .unwrap()
            .is_empty()
    );

    // 审批 token 只对完全相同的 scope/source/intents 生效，且消费一次。
    memory.approve_write(&request);
    memory
        .apply(MemoryScope::Project, batch.clone(), WriteSource::Tool)
        .expect("approved write");
    assert_eq!(memory.list_entries(MemoryScope::Project).unwrap().len(), 1);
    assert!(matches!(
        memory.apply(MemoryScope::Project, batch, WriteSource::Tool),
        Err(MemoryError::PermissionDenied { .. })
    ));

    let another = WriteBatch::new().add(MemoryEntryDraft::new(
        "second-entry",
        "another write",
        MemoryType::User,
        "body",
    ));
    let error = memory
        .apply(MemoryScope::Project, another, WriteSource::Tool)
        .expect_err("the approval token was consumed");
    assert!(
        matches!(error, MemoryError::PermissionDenied { .. }),
        "{error}"
    );
}

struct PhaseBridge {
    include_summary: bool,
}

impl Default for PhaseBridge {
    fn default() -> Self {
        Self {
            include_summary: true,
        }
    }
}

impl MemoryModelBridge for PhaseBridge {
    fn complete<'a>(
        &'a self,
        _: &'static str,
        system: &'a str,
        _user: &'a str,
        _max_tokens: u64,
        _: Option<tokio_util::sync::CancellationToken>,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            let synopsis = if self.include_summary {
                "Tuesday releases"
            } else {
                ""
            };
            let mut entry = json!({
                "name": "deployment policy",
                "description": "release cadence",
                "type": "user",
                "body": "deployment policy is Tuesday releases",
                "evidence": {"message":0, "kind":"confirmed", "quote":"deployment policy is Tuesday releases"},
                "source_key": "sess-1:0-1",
            });
            if system.contains("Consolidate") {
                entry["action"] = json!("upsert");
                Ok(json!({"operations": [entry], "synopsis": synopsis}).to_string())
            } else {
                Ok(json!({"memories": [entry], "synopsis": synopsis}).to_string())
            }
        })
    }
}

fn write_session(dir: &std::path::Path, id: &str, parent: Option<&str>, cwd: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let mut header = json!({
        "type": "session",
        "version": 3,
        "id": id,
        "timestamp": "2026-01-01T00:00:00Z",
        "cwd": cwd,
    });
    if let Some(parent) = parent {
        header["parentSession"] = json!(parent);
    }
    let mut lines = vec![header.to_string()];
    lines.push(format!(
        "{{\"type\":\"message\",\"id\":\"{id}-u\",\"parentId\":null,\"timestamp\":\"2026-01-01T00:00:01Z\",\"message\":{{\"role\":\"user\",\"content\":[{{\"type\":\"text\",\"text\":\"I confirm: deployment policy is Tuesday releases\"}}],\"timestamp\":1}}}}"
    ));
    lines.push(format!(
        "{{\"type\":\"message\",\"id\":\"{id}-a\",\"parentId\":\"{id}-u\",\"timestamp\":\"2026-01-01T00:00:02Z\",\"message\":{{\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"we deploy on Tuesdays\"}}],\"api\":\"openai-completions\",\"provider\":\"faux\",\"model\":\"faux-1\",\"usage\":{{\"input\":0,\"output\":0,\"cacheRead\":0,\"cacheWrite\":0,\"totalTokens\":0,\"cost\":{{\"input\":0,\"output\":0,\"cacheRead\":0,\"cacheWrite\":0,\"total\":0}}}},\"stopReason\":\"stop\",\"timestamp\":2}}}}"
    ));
    std::fs::write(dir.join(format!("{id}.jsonl")), lines.join("\n") + "\n").unwrap();
}

#[test]
fn write_session_header_round_trips_escaped_paths() {
    let dir = tempdir().unwrap();
    let cwd = r"C:\Work\测试 目录\new";
    let parent = r"C:\Work\parent.jsonl";
    write_session(dir.path(), "roundtrip", Some(parent), cwd);
    let source = SessionFileSource::new(dir.path().to_path_buf(), None);
    let header = source
        .read_header(&dir.path().join("roundtrip.jsonl"))
        .expect("session header parses");
    assert_eq!(header.cwd.as_deref(), Some(cwd));
    assert_eq!(header.parent_session.as_deref(), Some(parent));
}

fn extraction_options(root: &std::path::Path, sessions: &std::path::Path) -> MemoryWiringOptions {
    MemoryWiringOptions {
        enabled: true,
        auto_extract: true,
        root: Some(root.to_path_buf()),
        user_scope: false,
        user_root: None,
        session_dir: Some(sessions.to_path_buf()),
    }
}

async fn extract_under_default_permissions(
    cwd: &Path,
    paths: &ScopePaths,
    auto_approve_extraction: bool,
) -> ExtractionOutcome {
    let sessions = cwd.join("sessions");
    write_session(&sessions, "sess-1", None, cwd.to_str().unwrap());
    let resolution = MemoryResolution {
        enabled: true,
        options: extraction_options(&paths.root, &sessions),
        config: MemoryConfig {
            auto_extract: true,
            ..MemoryConfig::default()
        },
        writes: MemoryWritePolicy {
            auto_approve_extraction,
            ..MemoryWritePolicy::default()
        },
        diagnostics: Vec::new(),
    };
    let memory = SessionMemory::new_resolved(
        &resolution,
        cwd.to_str().unwrap(),
        Some(default_engine(cwd)),
        false,
    )
    .unwrap()
    .unwrap();
    // The control group isolates rejection of the batch. The job handles a
    // separate summary write error as an Err rather than a Failed outcome.
    memory.set_model_bridge(Arc::new(PhaseBridge {
        include_summary: auto_approve_extraction,
    }));
    memory
        .run_extraction_at(now_millis() + 25_200_000, None, &NoHooks)
        .await
        .unwrap()
}

#[tokio::test]
async fn extraction_auto_approves_protected_project_paths() {
    let dir = tempdir().unwrap();
    let paths = ScopePaths::legacy_project_at(dir.path());
    let outcome = extract_under_default_permissions(dir.path(), &paths, true).await;
    assert_eq!(
        outcome.status,
        kiana_memory::ExtractionStatus::Extracted,
        "{outcome:?}"
    );
    assert!(outcome.entries_written >= 1);
    assert!(outcome.errors.is_empty(), "{outcome:?}");
    assert!(paths.entry_path("deployment-policy").is_file());
    assert!(paths.root.join("memory_summary.md").is_file());
    let index = std::fs::read_to_string(paths.root.join("MEMORY.md")).unwrap();
    assert!(index.contains("<!-- revision: 1 -->"), "{index}");
    assert!(read_audit(&paths.audit_path).unwrap().iter().any(|entry| {
        entry.source == "extraction"
            && entry.outcome == "applied"
            && matches!(entry.op.as_str(), "add" | "replace" | "remove" | "patch")
    }));
}

#[tokio::test]
async fn extraction_denied_when_auto_approve_disabled() {
    let dir = tempdir().unwrap();
    let paths = ScopePaths::legacy_project_at(dir.path());
    let outcome = extract_under_default_permissions(dir.path(), &paths, false).await;
    assert_eq!(
        outcome.status,
        kiana_memory::ExtractionStatus::Failed,
        "{outcome:?}"
    );
    assert_eq!(outcome.entries_written, 0);
    assert!(
        outcome
            .errors
            .iter()
            .any(|error| error.contains("interactive memory approval")),
        "{outcome:?}"
    );
    assert!(
        std::fs::read_dir(&paths.topics_dir)
            .unwrap()
            .next()
            .is_none()
    );
    assert!(
        read_audit(&paths.audit_path)
            .unwrap()
            .iter()
            .any(|entry| { entry.source == "extraction" && entry.outcome == "rejected" })
    );
}

#[tokio::test]
async fn extraction_runs_from_persisted_sessions_and_is_idempotent() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("sessions");
    let cwd = dir.path().join("workspace");
    std::fs::create_dir_all(&cwd).unwrap();
    write_session(&sessions, "sess-1", None, cwd.to_str().unwrap());
    let memory = SessionMemory::new(
        &extraction_options(&dir.path().join("memory"), &sessions),
        cwd.to_str().unwrap(),
        Some(bypass_engine(&cwd)),
        false,
        true,
    )
    .unwrap()
    .expect("memory enabled");
    memory.set_model_bridge(Arc::new(PhaseBridge::default()));

    let outcome = memory
        .run_extraction_at(now_millis() + 25_200_000, None, &NoHooks)
        .await
        .unwrap();
    assert_eq!(
        outcome.status,
        kiana_memory::ExtractionStatus::Extracted,
        "{outcome:?}"
    );
    assert_eq!(outcome.sessions_processed, 1);
    assert_eq!(outcome.entries_written, 1);
    assert!(outcome.watermark_ms > 0);
    assert_eq!(memory.list_entries(MemoryScope::Project).unwrap().len(), 1);

    // watermark 前进后重跑不会重复产物。
    let rerun = memory
        .run_extraction_at(now_millis() + 25_300_000, None, &NoHooks)
        .await
        .unwrap();
    assert_eq!(
        rerun.status,
        kiana_memory::ExtractionStatus::NoSessions,
        "{rerun:?}"
    );
    assert_eq!(memory.list_entries(MemoryScope::Project).unwrap().len(), 1);
}

#[tokio::test]
async fn extraction_skips_current_and_subagent_sessions() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("sessions");
    let cwd = dir.path().join("workspace");
    std::fs::create_dir_all(&cwd).unwrap();
    write_session(&sessions, "current", None, cwd.to_str().unwrap());
    write_session(
        &sessions,
        "sub",
        Some("/tmp/parent.jsonl"),
        cwd.to_str().unwrap(),
    );
    let memory = SessionMemory::new(
        &extraction_options(&dir.path().join("memory"), &sessions),
        cwd.to_str().unwrap(),
        Some(bypass_engine(&cwd)),
        false,
        true,
    )
    .unwrap()
    .expect("memory enabled");
    memory.set_model_bridge(Arc::new(PhaseBridge::default()));
    let outcome = memory
        .run_extraction_at(now_millis() + 25_200_000, Some("current"), &NoHooks)
        .await
        .unwrap();
    assert_eq!(
        outcome.status,
        kiana_memory::ExtractionStatus::NoSessions,
        "{outcome:?}"
    );
    assert!(outcome.skipped.iter().any(|skipped| {
        skipped.session_id == "current"
            && skipped.reason == kiana_memory::SkipReason::CurrentSession
    }));
    assert!(outcome.skipped.iter().any(|skipped| {
        skipped.session_id == "sub" && skipped.reason == kiana_memory::SkipReason::Subagent
    }));
    assert!(
        memory
            .list_entries(MemoryScope::Project)
            .unwrap()
            .is_empty()
    );
}

struct SlowPhaseBridge;

impl MemoryModelBridge for SlowPhaseBridge {
    fn complete<'a>(
        &'a self,
        _: &'static str,
        system: &'a str,
        _user: &'a str,
        _max_tokens: u64,
        _: Option<tokio_util::sync::CancellationToken>,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            // 让第一个 claim 的抽取停在 side query 上，第二个 job 得以在同一窗口
            // 尝试 claim（验证跨进程 lease 的 Busy 分支）。
            tokio::time::sleep(Duration::from_millis(50)).await;
            if system.contains("Consolidate") {
                Ok(r#"{"operations":[],"synopsis":"busy"}"#.to_string())
            } else {
                Ok(r#"{"memories":[],"synopsis":"busy"}"#.to_string())
            }
        })
    }
}

#[tokio::test]
async fn concurrent_extractions_claim_exactly_one_lease() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("sessions");
    let cwd = dir.path().join("workspace");
    std::fs::create_dir_all(&cwd).unwrap();
    write_session(&sessions, "sess-1", None, cwd.to_str().unwrap());
    let wiring = extraction_options(&dir.path().join("memory"), &sessions);
    let first = SessionMemory::new(
        &wiring,
        cwd.to_str().unwrap(),
        Some(bypass_engine(&cwd)),
        false,
        true,
    )
    .unwrap()
    .expect("memory enabled");
    let second = SessionMemory::new(
        &wiring,
        cwd.to_str().unwrap(),
        Some(bypass_engine(&cwd)),
        false,
        true,
    )
    .unwrap()
    .expect("memory enabled");
    first.set_model_bridge(Arc::new(SlowPhaseBridge));
    second.set_model_bridge(Arc::new(SlowPhaseBridge));
    let now = now_millis() + 25_200_000;
    let first_task = {
        let first = Arc::clone(&first);
        tokio::spawn(async move { first.run_extraction_at(now, None, &NoHooks).await })
    };
    // 让第一个任务先拿到 lease 并停在模型调用上。
    tokio::time::sleep(Duration::from_millis(10)).await;
    let second_outcome = second.run_extraction_at(now, None, &NoHooks).await.unwrap();
    assert_eq!(
        second_outcome.status,
        kiana_memory::ExtractionStatus::SkippedLeaseBusy,
        "{second_outcome:?}"
    );
    let first_outcome = first_task.await.unwrap().unwrap();
    assert_eq!(
        first_outcome.status,
        kiana_memory::ExtractionStatus::Extracted,
        "{first_outcome:?}"
    );
}

/// 请求一发出就告诉测试，然后一直不回答。
struct HangingBridge(Arc<tokio::sync::Notify>);

impl MemoryModelBridge for HangingBridge {
    fn complete<'a>(
        &'a self,
        _: &'static str,
        _system: &'a str,
        _user: &'a str,
        _max_tokens: u64,
        _: Option<tokio_util::sync::CancellationToken>,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            self.0.notify_one();
            std::future::pending().await
        })
    }
}

#[tokio::test]
async fn turning_memory_off_stops_the_extraction_in_progress() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("sessions");
    let cwd = dir.path().join("workspace");
    std::fs::create_dir_all(&cwd).unwrap();
    write_session(&sessions, "sess-1", None, cwd.to_str().unwrap());
    let file = std::fs::read_dir(&sessions)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.is_file())
        .expect("session file");
    // 后台提取只看放了一阵子的会话。
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(3 * 24 * 3600))
        .unwrap();
    let memory = SessionMemory::new(
        &extraction_options(&dir.path().join("memory"), &sessions),
        cwd.to_str().unwrap(),
        Some(bypass_engine(&cwd)),
        false,
        true,
    )
    .unwrap()
    .expect("memory enabled");
    let asked = Arc::new(tokio::sync::Notify::new());
    memory.set_model_bridge(Arc::new(HangingBridge(Arc::clone(&asked))));
    memory.spawn_background_extraction(None);
    tokio::time::timeout(Duration::from_secs(10), asked.notified())
        .await
        .expect("extraction reached the model");
    // 后台任务手里那份也要放掉，才算真的停了。
    let running = Arc::strong_count(&memory);
    memory.stop_background_extraction();
    for _ in 0..200 {
        if Arc::strong_count(&memory) < running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(Arc::strong_count(&memory), 1);
}

struct CrashOnce {
    calls: std::sync::atomic::AtomicUsize,
}

impl ExtractionHooks for CrashOnce {
    fn before_commit(&self, _session_id: &str) -> MemoryResult<()> {
        if self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            Err(MemoryError::Provider("simulated crash".to_string()))
        } else {
            Ok(())
        }
    }
}

#[tokio::test]
async fn crashed_extraction_retries_without_duplicates() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("sessions");
    let cwd = dir.path().join("workspace");
    std::fs::create_dir_all(&cwd).unwrap();
    write_session(&sessions, "sess-1", None, cwd.to_str().unwrap());
    let memory = SessionMemory::new(
        &extraction_options(&dir.path().join("memory"), &sessions),
        cwd.to_str().unwrap(),
        Some(bypass_engine(&cwd)),
        false,
        true,
    )
    .unwrap()
    .expect("memory enabled");
    memory.set_model_bridge(Arc::new(PhaseBridge::default()));
    let crash = CrashOnce {
        calls: std::sync::atomic::AtomicUsize::new(0),
    };
    let now = now_millis() + 25_200_000;
    memory
        .run_extraction_at(now, None, &crash)
        .await
        .unwrap_err();
    // 应用已写入、watermark 未提交、lease 未释放。
    assert_eq!(memory.list_entries(MemoryScope::Project).unwrap().len(), 1);
    let state = FileExtractionStore::for_scope(
        &memory.scope(MemoryScope::Project).unwrap().paths,
        Duration::from_millis(500),
    );
    assert!(state.load().unwrap().lease.is_some());

    // stale lease 过期后重试：source_key 幂等，不重复写。
    let retry_now = now + memory.config.extraction.lease_ttl_ms + 1;
    let outcome = memory
        .run_extraction_at(retry_now, None, &NoHooks)
        .await
        .unwrap();
    assert_eq!(
        outcome.status,
        kiana_memory::ExtractionStatus::Extracted,
        "{outcome:?}"
    );
    assert_eq!(memory.list_entries(MemoryScope::Project).unwrap().len(), 1);
}

#[tokio::test]
async fn local_memory_preview_reuses_selection_then_expires() {
    let dir = tempdir().unwrap();
    let memory = SessionMemory::new(
        &MemoryWiringOptions {
            root: Some(dir.path().join("memory")),
            ..MemoryWiringOptions::enabled()
        },
        dir.path().to_str().unwrap(),
        Some(bypass_engine(dir.path())),
        false,
        true,
    )
    .unwrap()
    .unwrap();
    for (name, description) in [
        ("A", "publication memorandum"),
        ("B", "publication style"),
        ("C", "brand name"),
    ] {
        memory
            .apply(
                MemoryScope::Project,
                WriteBatch::new().add(MemoryEntryDraft::new(
                    name,
                    description,
                    MemoryType::User,
                    format!("Unique marker for {name}."),
                )),
                WriteSource::Tool,
            )
            .unwrap();
    }
    let query = "publication";
    let review = memory
        .prepare_preview(query, "session:leaf".into())
        .await
        .unwrap();
    assert_eq!(review.kept.len(), 2);
    let number = |name: &str| {
        1 + review
            .choices
            .iter()
            .position(|row| row.title == name)
            .unwrap()
    };
    memory
        .edit_preview("session:leaf", &format!("remove {}", number("A")))
        .unwrap();
    memory
        .edit_preview("session:leaf", &format!("add {}", number("C")))
        .unwrap();
    memory.edit_preview("session:leaf", "summary off").unwrap();
    assert_eq!(memory.confirm_preview("session:leaf").unwrap(), query);
    let result = memory
        .take_preview(query, "session:leaf")
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!result.contains("Unique marker for A."));
    assert!(result.contains("Unique marker for B."));
    assert!(result.contains("Unique marker for C."));
    assert!(
        memory
            .take_preview("next question", "session:leaf")
            .unwrap()
            .is_none()
    );

    memory
        .prepare_preview(query, "session:leaf".into())
        .await
        .unwrap();
    memory.edit_preview("session:leaf", "clear").unwrap();
    memory.confirm_preview("session:leaf").unwrap();
    assert_eq!(
        memory.take_preview(query, "session:leaf").unwrap(),
        Some(None)
    );

    memory
        .prepare_preview(query, "session:leaf".into())
        .await
        .unwrap();
    memory.discard_preview();
    assert!(memory.confirm_preview("session:leaf").is_err());
}

#[tokio::test]
async fn scoped_preference_replays_use_and_scope_only_revision() {
    use kiana_memory::entry::PreferenceScope;
    let dir = tempdir().unwrap();
    let memory = SessionMemory::new(
        &MemoryWiringOptions {
            root: Some(dir.path().join("memory")),
            ..MemoryWiringOptions::enabled()
        },
        dir.path().to_str().unwrap(),
        Some(bypass_engine(dir.path())),
        false,
        true,
    )
    .unwrap()
    .unwrap();
    let body = "Use three sentences for debugging conclusions.";
    memory
        .apply(
            MemoryScope::Project,
            WriteBatch::new().add(MemoryEntryDraft::new(
                "debug-style",
                "debug concise style",
                MemoryType::User,
                body,
            )),
            WriteSource::Tool,
        )
        .unwrap();
    let scope = memory.scope(MemoryScope::Project).unwrap();
    let store = scope.service.store();
    let initial = store.read_entry("debug-style").unwrap();
    let rule = PreferenceScope {
        original: "帮我调试时，直接给我三句话结论。".into(),
        scene: Some("debug".into()),
        topic: None,
        audience: Some("self".into()),
        goal: None,
    };
    scope
        .service
        .set_preference_scope("debug-style", initial.revision, Some(rule.clone()))
        .unwrap();
    let edited = store.read_entry("debug-style").unwrap();
    assert_eq!(edited.revision, initial.revision + 1);
    assert_eq!(edited.body, initial.body);
    assert_eq!(edited.last_verified_at_ms, initial.last_verified_at_ms);
    assert_eq!(edited.preference_scope, Some(rule));
    assert!(
        scope
            .service
            .set_preference_scope("debug-style", initial.revision, None)
            .is_err()
    );

    for (query, kept, partial) in [
        (
            "@deliverable scene=debug audience=self\ndebug concise cache",
            true,
            false,
        ),
        (
            "@deliverable scene=experiment audience=advisor\ndebug concise methodology",
            false,
            false,
        ),
        (
            "@deliverable scene=debug audience=self\ndebug concise\n@deliverable scene=experiment audience=advisor\nmethods",
            true,
            true,
        ),
        (
            "debug concise to a new audience, but explain fully",
            false,
            false,
        ),
        (
            "@deliverable scene=debug audience=self topic=networking\ndebug concise",
            true,
            false,
        ),
    ] {
        let report = memory.recall_report(query).await.unwrap();
        assert_eq!(report.selected.len(), usize::from(kept), "{query}");
        if kept {
            assert_eq!(
                report.message.unwrap().content.contains("numbered [1]"),
                partial
            );
        }
    }
}

#[tokio::test]
async fn preview_reports_paused_summary_and_manual_off_separately() {
    use kiana_memory::SummaryAttachment;
    use kiana_memory::entry::PreferenceScope;
    let dir = tempdir().unwrap();
    let memory = SessionMemory::new(
        &MemoryWiringOptions {
            root: Some(dir.path().join("memory")),
            user_scope: false,
            ..MemoryWiringOptions::enabled()
        },
        dir.path().to_str().unwrap(),
        Some(bypass_engine(dir.path())),
        false,
        true,
    )
    .unwrap()
    .unwrap();
    let mut batch = WriteBatch::new();
    for (id, body) in [
        ("deadline", "Deadline = Friday"),
        ("layout", "Layout = Blue"),
    ] {
        batch = batch.add(MemoryEntryDraft::new(id, "summary", MemoryType::User, body));
    }
    memory
        .apply(MemoryScope::Project, batch, WriteSource::Tool)
        .unwrap();
    let scope = memory.scope(MemoryScope::Project).unwrap();
    let store = scope.service.store();
    std::fs::write(
        &store.paths().summary_path,
        "<!-- kiana-memory-summary: 1 -->\nDeadline = Friday\nLayout = Blue\n",
    )
    .unwrap();

    let first = memory
        .prepare_preview("deadline", "session:leaf".into())
        .await
        .unwrap();
    assert_eq!(first.summary_count, 1);
    assert!(first.include_summary);
    assert_eq!(
        first.summary_states,
        vec![(MemoryScope::Project, SummaryAttachment::Attached)]
    );

    let layout = store.read_entry("layout").unwrap();
    let rule = PreferenceScope {
        original: "内部周报用蓝色封面".into(),
        scene: None,
        topic: None,
        audience: Some("internal".into()),
        goal: None,
    };
    scope
        .service
        .set_preference_scope("layout", layout.revision, Some(rule))
        .unwrap();
    let paused = memory
        .prepare_preview("deadline", "session:leaf".into())
        .await
        .unwrap();
    assert_eq!(paused.summary_count, 0);
    assert!(paused.include_summary);
    assert_eq!(
        paused.summary_states,
        vec![(MemoryScope::Project, SummaryAttachment::PreferenceScope)]
    );

    let off = memory.edit_preview("session:leaf", "summary off").unwrap();
    assert_eq!(off.summary_count, 0);
    assert!(!off.include_summary);
    assert_eq!(
        off.summary_states,
        vec![(MemoryScope::Project, SummaryAttachment::PreferenceScope)]
    );
    let on = memory.edit_preview("session:leaf", "summary on").unwrap();
    assert_eq!(on.summary_count, 0);
    assert!(on.include_summary);
    memory.discard_preview();

    let layout = store.read_entry("layout").unwrap();
    scope
        .service
        .set_preference_scope("layout", layout.revision, None)
        .unwrap();
    let restored = memory
        .prepare_preview("deadline", "session:leaf".into())
        .await
        .unwrap();
    assert_eq!(restored.summary_count, 1);
    assert_eq!(
        restored.summary_states,
        vec![(MemoryScope::Project, SummaryAttachment::Attached)]
    );
}

fn phase1_extractor(bridge: Arc<CapturingBridge>) -> ProviderPhase1Extractor {
    ProviderPhase1Extractor {
        decisions: admission::Decisions::default(),
        bridge,
        cancel: tokio_util::sync::CancellationToken::new(),
    }
}

#[tokio::test]
async fn phase1_skips_the_request_when_no_message_fits_the_budget() {
    let bridge = Arc::new(CapturingBridge {
        response: Ok("{\"memories\":[]}".to_string()),
        users: Mutex::new(Vec::new()),
    });
    let extractor = phase1_extractor(bridge.clone());
    let transcript = SessionTranscript {
        session_id: "session-1".to_string(),
        messages: vec![TranscriptMessage {
            role: "user".to_string(),
            text: "中".repeat(2_000),
        }],
        is_subagent: false,
    };
    let draft = extractor.extract(&transcript).await.unwrap();
    assert!(draft.memories.is_empty());
    assert!(lock(&bridge.users).is_empty());
}

#[tokio::test]
async fn phase1_caps_the_transcript_at_the_last_two_hundred_messages() {
    let bridge = Arc::new(CapturingBridge {
        response: Ok("{\"memories\":[]}".to_string()),
        users: Mutex::new(Vec::new()),
    });
    let extractor = phase1_extractor(bridge.clone());
    let messages = (0..250)
        .map(|_| TranscriptMessage {
            role: "u".to_string(),
            text: String::new(),
        })
        .collect();
    let transcript = SessionTranscript {
        session_id: "session-2".to_string(),
        messages,
        is_subagent: false,
    };
    extractor.extract(&transcript).await.unwrap();
    let users = lock(&bridge.users);
    assert_eq!(users.len(), 1);
    let timed = TimedTranscript {
        transcript,
        spoken_at: Vec::new(),
    };
    let rendered = phase1::render_messages(&timed, 100_000);
    let expected: String = (50..250)
        .map(|index| format!("[{index}] u (spoken_at: unknown): \n"))
        .collect();
    assert_eq!(rendered, expected);
    let last_two = "[248] u (spoken_at: unknown): \n[249] u (spoken_at: unknown): \n";
    let budget = json_escaped_len(last_two);
    assert_eq!(phase1::render_messages(&timed, budget), last_two);
    assert!(users[0].contains("[249] u (spoken_at: unknown): "));
    assert!(!users[0].contains("[49] u (spoken_at: unknown): "));
    assert!(json_escaped_len(&users[0]) < MAX_BACKGROUND_CONTEXT_BYTES);
}

#[tokio::test]
async fn phase1_skips_messages_that_do_not_fit_but_keeps_smaller_ones() {
    let bridge = Arc::new(CapturingBridge {
        response: Ok("{\"memories\":[]}".to_string()),
        users: Mutex::new(Vec::new()),
    });
    let extractor = phase1_extractor(bridge.clone());
    let transcript = SessionTranscript {
        session_id: "session-3".to_string(),
        messages: vec![
            TranscriptMessage {
                role: "user".to_string(),
                text: "keep me".to_string(),
            },
            TranscriptMessage {
                role: "user".to_string(),
                text: "中".repeat(3_000),
            },
        ],
        is_subagent: false,
    };
    extractor.extract(&transcript).await.unwrap();
    let users = lock(&bridge.users);
    assert_eq!(users.len(), 1);
    assert!(users[0].contains("keep me"));
    assert!(!users[0].contains("中"));
}

#[tokio::test]
async fn ordinary_session_recall_backfills_expired_project_memory() {
    let dir = tempdir().unwrap();
    let mut config = MemoryConfig::default();
    config.limits.scan_max_files = 2;
    let memory = SessionMemory::new_with_config(
        &options(dir.path()),
        &config,
        &MemoryWritePolicy::default(),
        dir.path().to_str().unwrap(),
        Some(bypass_engine(dir.path())),
        false,
        true,
    )
    .unwrap()
    .unwrap();
    memory
        .apply(
            MemoryScope::Project,
            WriteBatch::new()
                .add(MemoryEntryDraft::new(
                    "Long Workbook",
                    "zircon editable workbook",
                    MemoryType::User,
                    "Keep the editable workbook.",
                ))
                .add(MemoryEntryDraft::new(
                    "Temporary PDF",
                    "zircon editable workbook",
                    MemoryType::User,
                    "Use the temporary PDF.",
                ))
                .add(MemoryEntryDraft::new(
                    "Meeting",
                    "unrelated",
                    MemoryType::User,
                    "Meeting notes.",
                )),
            WriteSource::Tool,
        )
        .unwrap();
    let store = memory.project.as_ref().unwrap().service.store();
    let mut expired = store.read_entry("temporary-pdf").unwrap();
    expired.valid_until_ms = Some(now_millis().saturating_sub(1));
    std::fs::write(
        store.paths().entry_path("temporary-pdf"),
        expired.to_file_bytes(),
    )
    .unwrap();
    let now = SystemTime::now();
    for (id, age) in [("meeting", 1), ("temporary-pdf", 2), ("long-workbook", 3)] {
        std::fs::File::options()
            .write(true)
            .open(store.paths().entry_path(id))
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(now - Duration::from_secs(age)))
            .unwrap();
    }
    let scan = memory.merged_recall_scan().unwrap();
    assert_eq!(scan.manifest.read_files, 3);
    assert!(!scan.manifest.truncated);
    let message = memory.recall("zircon editable workbook").await.unwrap();
    assert!(message.contains("Keep the editable workbook."));
    assert!(!message.contains("Use the temporary PDF."));
}
