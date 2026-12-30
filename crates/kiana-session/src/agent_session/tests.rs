//! AgentSession 的模块内测试。
//! 直接调用会话内部辅助函数，验证配置、上下文与执行策略等行为。

mod runtime_performance;
mod space_confinement;
mod tool_policy;
mod workspace_tools;

use super::helpers::session_cache_retention;
use super::plan_artifacts::provider_status_from_message;
use super::*;

#[test]
fn output_language_prefers_settings_over_env_default() {
    let snapshot = EnvSnapshot::from_map(IndexMap::from([(
        "KIANA_OUTPUT_LANGUAGE".to_owned(),
        "fr".to_owned(),
    )]));
    let layers = ConfigLayers::new().with_env_defaults(&snapshot);

    let env_only = layers.resolve().unwrap();
    assert_eq!(
        env_only.origins()["output_language"],
        ConfigLayerSource::EnvDefault
    );
    assert_eq!(output_language_from(None, &env_only).as_deref(), Some("fr"));

    let with_user = |value| {
        layers
            .clone()
            .with_layer(ConfigLayer::new(ConfigLayerSource::User, value))
            .resolve()
            .unwrap()
    };

    let user = with_user(serde_json::json!({
        "output_language": "zh",
        "ui": {"outputLanguage": "de", "output_language": "it"}
    }));
    assert_eq!(user.origins()["output_language"], ConfigLayerSource::User);
    assert_eq!(output_language_from(None, &user).as_deref(), Some("zh"));
    assert_eq!(
        output_language_from(Some("ja".to_owned()), &user).as_deref(),
        Some("ja")
    );

    let nested = with_user(serde_json::json!({
        "ui": {"outputLanguage": "zh", "output_language": "it"}
    }));
    assert_eq!(
        nested.origins()["output_language"],
        ConfigLayerSource::EnvDefault
    );
    assert_eq!(
        nested.origins()["ui.outputLanguage"],
        ConfigLayerSource::User
    );
    assert_eq!(output_language_from(None, &nested).as_deref(), Some("zh"));

    let snake = with_user(serde_json::json!({
        "output_language": " ",
        "ui": {"output_language": "it"}
    }));
    assert_eq!(output_language_from(None, &snake).as_deref(), Some("it"));

    let blank = with_user(serde_json::json!({"output_language": " "}));
    assert_eq!(blank.origins()["output_language"], ConfigLayerSource::User);
    assert_eq!(output_language_from(None, &blank).as_deref(), Some("fr"));

    let session = layers
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::User,
            serde_json::json!({"output_language": "zh"}),
        ))
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::Session,
            serde_json::json!({"output_language": "en"}),
        ))
        .resolve()
        .unwrap();
    assert_eq!(
        session.origins()["output_language"],
        ConfigLayerSource::Session
    );
    assert_eq!(
        output_language_from(Some(" ".to_owned()), &session).as_deref(),
        Some("en")
    );
}

#[tokio::test]
async fn session_exposes_profile_metadata() {
    use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
    use kiana_config::settings::schema::Settings;
    use kiana_config::settings::{ProfileSelector, ProfileSelectorOrigin};

    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_str().unwrap();
    let local = tokio::task::LocalSet::new();
    let manager = SettingsManager::in_memory(Settings {
        profiles: Some(IndexMap::from([(
            "ci".to_string(),
            serde_json::json!({"theme": "dark"}),
        )])),
        ..Default::default()
    });
    let create_session = || async {
        create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd.to_string()),
            agent_dir: Some(cwd.to_string()),
            session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
            settings_manager: Some(manager.clone()),
            no_tools: Some(NoTools::All),
            ..Default::default()
        })
        .await
        .unwrap()
        .session
    };

    let baseline = local.run_until(create_session()).await;
    assert_eq!(baseline.config_profile(), None);
    assert_eq!(baseline.config_profile_defined_in(), None);
    let baseline_fingerprint = baseline.settings_config_fingerprint();
    baseline.dispose();

    manager.set_profile_selector(Some(ProfileSelector {
        name: "ci".to_string(),
        origin: ProfileSelectorOrigin::Flag,
    }));
    let selected = local.run_until(create_session()).await;
    assert_eq!(selected.config_profile(), Some("ci"));
    assert_eq!(
        selected.config_profile_defined_in(),
        Some(ConfigLayerSource::User)
    );
    assert_eq!(
        selected.settings_config_origin("theme"),
        Some(ConfigLayerSource::Profile)
    );
    assert_ne!(selected.settings_config_fingerprint(), baseline_fingerprint);
    selected.dispose();
}

#[test]
fn fingerprint_is_stable_across_resolutions() {
    let layers = ConfigLayers::new()
        .with_layer(ConfigLayer::new(
            ConfigLayerSource::User,
            serde_json::json!({"theme": "light"}),
        ))
        .with_layer(
            ConfigLayer::new(
                ConfigLayerSource::Profile,
                serde_json::json!({"theme": "dark"}),
            )
            .with_label("ci"),
        );
    let first = layers.resolve().unwrap();
    let second = layers.resolve().unwrap();
    assert_eq!(first.fingerprint(), second.fingerprint());
    let hex = first.fingerprint().strip_prefix("sha256:").unwrap();
    assert_eq!(hex.len(), 64);
    assert!(
        hex.bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    );
}

pub(super) fn precheck_tool(name: &str) -> kiana_agent_core::types::AgentTool {
    struct UnusedExecute;
    impl kiana_agent_core::types::AgentToolExecute for UnusedExecute {
        fn execute<'a>(
            &'a self,
            _tool_call_id: &'a str,
            _params: JsonValue,
            _signal: Option<&'a tokio_util::sync::CancellationToken>,
            _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
        ) -> kiana_agent_core::types::BoxFuture<
            'a,
            Result<
                kiana_agent_core::types::AgentToolResult<JsonValue>,
                kiana_agent_core::types::AgentToolError,
            >,
        > {
            unreachable!("precheck 只读取工具声明，不执行工具")
        }
    }
    kiana_agent_core::types::AgentTool {
        name: name.to_string(),
        label: name.to_string(),
        description: name.to_string(),
        parameters: serde_json::json!({"type": "object"}),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: std::sync::Arc::new(UnusedExecute),
    }
}

#[test]
fn precheck_counts_only_undeclared_tool_deltas() {
    let context = AgentContext {
        messages: vec![AgentMessage::Standard(Message::System(SystemMessage {
            role: SystemRole::System,
            content: SystemContent::Text("system".to_string()),
            sections: None,
            tools_added: Some(vec![kiana_ai::types::Tool {
                name: "read".to_string(),
                description: "read".to_string(),
                parameters: serde_json::json!({"type": "object"}),
                constrained_sampling: None,
            }]),
            tools_removed: None,
            timestamp: 0,
        }))],
        tools: Some(vec![precheck_tool("read")]),
    };
    let transcript = transcript_for_context(&context);
    // 已在 system 消息里声明的工具只计一次，不能再插入一整份 toolsAdded。
    assert_eq!(
        transcript
            .as_context()
            .messages
            .iter()
            .filter(|message| matches!(message, Message::System(_)))
            .count(),
        1
    );
    let transcript = transcript_for_context(&AgentContext {
        tools: Some(vec![precheck_tool("read"), precheck_tool("write")]),
        ..context
    });
    let added = transcript.as_context().messages.iter().find_map(|message| {
        let Message::System(system) = message else {
            return None;
        };
        system.tools_added.as_ref().filter(|tools| {
            tools.len() == 1 && tools.first().is_some_and(|tool| tool.name == "write")
        })
    });
    assert!(added.is_some(), "只把未声明的 write 计入 precheck");
}

#[test]
fn timeout_does_not_override_parent_cancellation() {
    let cancelled = crate::subagent::WorkTerminal::Cancelled {
        reason: Some("user cancelled".to_string()),
    };
    assert!(matches!(
        apply_work_timeout(cancelled.clone(), true, true),
        crate::subagent::WorkTerminal::Cancelled { .. }
    ));
    assert!(matches!(
        apply_work_timeout(cancelled, true, false),
        crate::subagent::WorkTerminal::TimedOut { .. }
    ));
}

#[test]
fn work_store_errors_are_not_dropped_from_failures() {
    let error = crate::subagent::SubagentError::Agent {
        message: "boom".to_string(),
    };
    let combined = attach_work_store_error(
        error,
        Some(crate::subagent::WorkStoreError::new("disk full")),
    );
    let text = combined.to_string();
    assert!(text.contains("boom"), "{text}");
    assert!(text.contains("disk full"), "{text}");
}

/// round-18 finding #2：失败路径必须先落定终态、再归还锚点。释放失败时记录
/// 已经是一条非 Success 终态；`recover_work` 的锚点修复会按同一策略再次归还，
/// 不会出现“Running 但没有锚点”的双可恢复窗口。
#[tokio::test]
async fn a_failed_release_after_finish_is_repaired_by_recovery() {
    use crate::subagent::WorkStore as _;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct ReleaseFailingStore {
        inner: crate::subagent::MemoryWorkStore,
        finished: AtomicBool,
    }

    #[async_trait::async_trait]
    impl crate::subagent::WorkStore for ReleaseFailingStore {
        async fn allocate_work_id(
            &self,
            parent_session_id: &str,
        ) -> Result<crate::subagent::WorkId, crate::subagent::WorkStoreError> {
            self.inner.allocate_work_id(parent_session_id).await
        }

        async fn begin(
            &self,
            record: crate::subagent::WorkRecord,
        ) -> Result<crate::subagent::WorkBegin, crate::subagent::WorkStoreError> {
            self.inner.begin(record).await
        }

        async fn attach_session(
            &self,
            parent_session_id: &str,
            work_id: crate::subagent::WorkId,
            run_id: &crate::subagent::RunId,
            session_file: &str,
        ) -> Result<(), crate::subagent::WorkStoreError> {
            self.inner
                .attach_session(parent_session_id, work_id, run_id, session_file)
                .await
        }

        async fn release_resume(
            &self,
            _parent_session_id: &str,
            _work_id: crate::subagent::WorkId,
            _run_id: &crate::subagent::RunId,
        ) -> Result<bool, crate::subagent::WorkStoreError> {
            Err(crate::subagent::WorkStoreError::new("release failed"))
        }

        async fn finish(
            &self,
            parent_session_id: &str,
            result: &crate::subagent::WorkResult,
        ) -> Result<crate::subagent::WorkFinish, crate::subagent::WorkStoreError> {
            self.finished.store(true, Ordering::SeqCst);
            self.inner.finish(parent_session_id, result).await
        }

        async fn load(
            &self,
            parent_session_id: &str,
            work_id: crate::subagent::WorkId,
        ) -> Result<Option<crate::subagent::WorkRecord>, crate::subagent::WorkStoreError> {
            self.inner.load(parent_session_id, work_id).await
        }

        async fn list_recoverable(
            &self,
            parent_session_id: &str,
        ) -> Result<Vec<crate::subagent::WorkRecord>, crate::subagent::WorkStoreError> {
            self.inner.list_recoverable(parent_session_id).await
        }

        async fn list_for_session(
            &self,
            parent_session_id: &str,
        ) -> Result<Vec<crate::subagent::WorkRecord>, crate::subagent::WorkStoreError> {
            self.inner.list_for_session(parent_session_id).await
        }
    }

    let store = std::sync::Arc::new(ReleaseFailingStore {
        inner: crate::subagent::MemoryWorkStore::new(),
        finished: AtomicBool::new(false),
    });
    let definition = crate::agent_definition::builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.name == "general-purpose")
        .expect("builtin definition");
    let options = crate::subagent::WorkOptions {
        work_id: Some(crate::subagent::WorkId(1)),
        run_id: Some(crate::subagent::RunId::new("run-1")),
        recovery: crate::subagent::WorkRecovery::Resume,
        store: Some(store.clone() as std::sync::Arc<dyn crate::subagent::WorkStore>),
        ..Default::default()
    };
    let request = crate::subagent::build_work_request(
        &definition,
        &crate::subagent::SubagentRuntimeOptions::default(),
        "prompt",
        std::path::Path::new("/tmp"),
        &options,
    );
    // 账本里必须已有这条 Running 记录，`finish` 才能走到 release 分支。
    store
        .begin(
            crate::subagent::WorkRecord::new(request.clone(), "session", None, None, 1)
                .with_resumed_from(crate::subagent::WorkId(99)),
        )
        .await
        .expect("begin");
    let clock: std::sync::Arc<dyn crate::subagent::WorkClock> =
        std::sync::Arc::new(crate::subagent::SystemWorkClock);
    let timed_out = AtomicBool::new(false);
    let mut seq = 0u64;
    let error = AgentSession::finish_work_outcome(
        &options,
        &request,
        "session",
        1,
        &clock,
        &mut seq,
        Err(crate::subagent::SubagentError::Agent {
            message: "boom".to_string(),
        }),
        &timed_out,
        None,
        None,
        Some(crate::subagent::WorkId(99)),
    )
    .await
    .expect_err("the original error must be returned");
    let text = error.to_string();
    assert!(text.contains("boom"), "{text}");
    assert!(text.contains("release failed"), "{text}");
    assert!(
        store.finished.load(Ordering::SeqCst),
        "the terminal must be committed before the anchor is released"
    );
    let repaired = store
        .load("session", crate::subagent::WorkId(1))
        .await
        .expect("load")
        .expect("record");
    assert!(repaired.is_terminal());
    assert_eq!(
        repaired.resumed_from,
        Some(crate::subagent::WorkId(99)),
        "the failed release leaves a non-success terminal, which recovery repairs"
    );
}

/// 回归（第六轮评审 finding #6）：失败路径的 `finish` 返回 `NotApplied`/`Missing`
/// 时也必须上报，不能当成已经落账。
#[test]
fn finish_without_writing_a_terminal_is_reported_as_a_store_error() {
    assert!(work_finish_store_error(Ok(crate::subagent::WorkFinish::Missing)).is_some());

    let definition = crate::agent_definition::builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.name == "general-purpose")
        .expect("builtin general-purpose");
    let request = crate::subagent::build_work_request(
        &definition,
        &crate::subagent::SubagentRuntimeOptions::default(),
        "prompt",
        std::path::Path::new("/tmp"),
        &crate::subagent::WorkOptions::default(),
    );
    let record = crate::subagent::WorkRecord::new(request, "session", None, None, 0);
    let error = work_finish_store_error(Ok(crate::subagent::WorkFinish::NotApplied(record)))
        .expect("not applied must be reported");
    assert!(error.to_string().contains("not applied"), "{error}");
}

#[test]
fn staged_stage_budget_shares_the_work_level_limit() {
    assert_eq!(
        AgentSession::staged_stage_token_budget(None, Some(100), 40),
        Some(60)
    );
    assert_eq!(
        AgentSession::staged_stage_token_budget(Some(20), Some(100), 40),
        Some(20)
    );
    assert_eq!(
        AgentSession::staged_stage_token_budget(Some(80), Some(100), 40),
        Some(60)
    );
    assert_eq!(
        AgentSession::staged_stage_token_budget(None, Some(100), 100),
        Some(0)
    );
    assert_eq!(
        AgentSession::staged_stage_token_budget(Some(5), None, 40),
        Some(5)
    );
    assert_eq!(
        AgentSession::staged_stage_token_budget(None, None, 40),
        None
    );
}

#[test]
fn equal_stage_and_work_deadlines_are_owned_by_the_work_timer() {
    let now = std::time::Instant::now();
    assert!(
        !AgentSession::stage_deadline_precedes_work(now, Some(now)),
        "an equal deadline must not give the stage timer ownership"
    );
    assert!(!AgentSession::stage_deadline_precedes_work(
        now,
        Some(now - std::time::Duration::from_secs(1))
    ));
    assert!(AgentSession::stage_deadline_precedes_work(
        now,
        Some(now + std::time::Duration::from_secs(1))
    ));
    assert!(AgentSession::stage_deadline_precedes_work(now, None));
}

#[test]
fn stage_deadline_never_overrides_completed_or_work_cancellation() {
    use crate::subagent::SubagentTerminal;

    assert!(!AgentSession::stage_deadline_won(
        true,
        false,
        SubagentTerminal::Completed
    ));
    assert!(!AgentSession::stage_deadline_won(
        true,
        true,
        SubagentTerminal::Cancelled
    ));
    assert!(AgentSession::stage_deadline_won(
        true,
        false,
        SubagentTerminal::Cancelled
    ));
    assert!(AgentSession::stage_deadline_won(
        true,
        false,
        SubagentTerminal::Failed
    ));
    assert!(!AgentSession::stage_deadline_won(
        false,
        false,
        SubagentTerminal::Cancelled
    ));
}

fn sweep_test_record(
    work_id: i64,
    pid: Option<u32>,
    recovery: crate::subagent::WorkRecovery,
) -> crate::subagent::WorkRecord {
    let definition = crate::agent_definition::builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.name == "general-purpose")
        .expect("builtin general-purpose");
    let options = crate::subagent::WorkOptions {
        work_id: Some(crate::subagent::WorkId(work_id)),
        run_id: Some(crate::subagent::RunId::new(format!("run-{work_id}"))),
        recovery,
        ..Default::default()
    };
    let request = crate::subagent::build_work_request(
        &definition,
        &crate::subagent::SubagentRuntimeOptions::default(),
        "prompt",
        std::path::Path::new("/tmp"),
        &options,
    );
    crate::subagent::WorkRecord::new(request, "session", None, pid, 100)
}

#[test]
fn sweep_keep_set_is_bounded_after_a_successor_exists() {
    use crate::subagent::{WorkId, WorkRecovery, WorkResult};

    let mut anchor = sweep_test_record(1, Some(11), WorkRecovery::Resume);
    let result = WorkResult::interrupted(
        &anchor.request,
        "work interrupted: process lost",
        Some("child.jsonl".to_string()),
        anchor.created_at_ms,
        200,
    );
    terminalize(&mut anchor, result);

    let mut successor = sweep_test_record(2, Some(22), WorkRecovery::Fail);
    successor = successor.with_resumed_from(WorkId(1));
    let result = WorkResult::failure(&successor.request, "done", 100, 200);
    terminalize(&mut successor, result);

    let keep = AgentSession::sweep_keep_pids(&[anchor, successor]);
    assert!(
        keep.is_empty(),
        "a resumed anchor must not pin its workspace forever: {keep:?}"
    );
}

/// 回归（round-16 finding #1）：WorkId 是 per-parent-session 的。另一个会话里
/// 同号的终态后继不能把本会话仍可恢复的 interrupted 记录判成“已恢复”。
#[test]
fn sweep_keep_set_scopes_anchors_to_the_parent_session() {
    use crate::subagent::{WorkId, WorkRecovery, WorkResult};

    let mut resumable = sweep_test_record(1, Some(11), WorkRecovery::Resume);
    let result = WorkResult::interrupted(
        &resumable.request,
        "work interrupted: process lost",
        Some("child.jsonl".to_string()),
        resumable.created_at_ms,
        200,
    );
    terminalize(&mut resumable, result);

    let mut foreign = sweep_test_record(2, None, WorkRecovery::Fail);
    foreign.parent_session_id = "other-session".to_string();
    foreign = foreign.with_resumed_from(WorkId(1));
    let result = WorkResult::failure(&foreign.request, "done", 100, 200);
    terminalize(&mut foreign, result);

    let keep = AgentSession::sweep_keep_pids(&[resumable, foreign]);
    assert!(
        keep.contains(&11),
        "another session's WorkId(1) must not anchor this session's record: {keep:?}"
    );
}

/// 回归（round-16 finding #10）：自定义隔离状态目录要记在 Work 记录里。崩溃发生在
/// 首条消息落盘前时没有 session header，sweep 仍必须扫描该目录。
#[test]
fn sweep_state_dirs_include_a_declared_custom_state_dir_without_a_header() {
    let record = sweep_test_record(1, None, crate::subagent::WorkRecovery::Fail)
        .with_isolation_state_dir(std::path::PathBuf::from("/custom/isolation-state"));
    assert_eq!(
        AgentSession::sweep_state_dirs(&[record]),
        vec![std::path::PathBuf::from("/custom/isolation-state")]
    );
}

/// 回归（round-18 finding #9）：隔离 Work 的默认状态目录由声明的 workdir 推导。
/// ownership 记录丢失或子会话 header 尚未落盘时，sweep 仍要扫到
/// `<workdir>/.kiana/subagents`；Shared 不产生资源，不进扫描集。
#[test]
fn sweep_state_dirs_include_the_default_state_dir_of_a_declared_workdir() {
    use crate::subagent::{IsolationMode, WorkRecovery};

    let mut record = sweep_test_record(1, None, WorkRecovery::Fail);
    record.request.workdir = Some("/repo".to_string());
    record.request.isolation = Some(IsolationMode::Worktree);
    assert_eq!(
        AgentSession::sweep_state_dirs(&[record]),
        vec![std::path::PathBuf::from("/repo/.kiana/subagents")]
    );

    let shared = sweep_test_record(2, None, WorkRecovery::Fail);
    assert_eq!(shared.request.isolation, Some(IsolationMode::Shared));
    assert!(
        AgentSession::sweep_state_dirs(&[shared]).is_empty(),
        "Shared isolation creates no state dir to sweep"
    );
}

#[test]
fn sweep_keep_set_keeps_the_current_workspace_owner_pid() {
    use crate::subagent::{
        IsolationBackend, IsolationMode, WorkId, WorkRecovery, WorkResult, WorkspaceOwnership,
        ownership_record_path,
    };

    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let workspace = state.join("clones").join("id-1");
    std::fs::create_dir_all(&workspace).expect("workspace");
    std::fs::create_dir_all(state.join("ownership")).expect("ownership dir");
    let ownership = WorkspaceOwnership {
        id: "id-1".to_string(),
        mode: IsolationMode::CowClone,
        backend: IsolationBackend::Reflink,
        original_root: temp.path().join("repo"),
        workspace_root: workspace.clone(),
        worktree_path: None,
        state_dir: state.clone(),
        git_root: None,
        branch: None,
        head: None,
        nested_repos: Vec::new(),
        created_at_ms: 1,
        // 一个不可能存活的 pid：模拟“resume 刷新了 ownership pid 后进程崩溃”。
        pid: Some(u32::MAX),
        process_start_token: None,
        retained: false,
    };
    let text = kiana_json::stringify(&kiana_json::normalize_numbers(
        serde_json::to_value(&ownership).expect("ownership json"),
    ));
    std::fs::write(ownership_record_path(&state, "id-1"), text).expect("ownership record");

    let session_file = temp.path().join("child.jsonl");
    std::fs::write(
        &session_file,
        serde_json::json!({
            "type": "session",
            "id": "child",
            "cwd": workspace.to_string_lossy(),
        })
        .to_string(),
    )
    .expect("session header");

    let mut anchor = sweep_test_record(1, Some(4242), WorkRecovery::Resume);
    let result = WorkResult::interrupted(
        &anchor.request,
        "work interrupted: process lost",
        Some(session_file.to_string_lossy().into_owned()),
        anchor.created_at_ms,
        200,
    );
    terminalize(&mut anchor, result);

    let keep = AgentSession::sweep_keep_pids(std::slice::from_ref(&anchor));
    assert!(keep.contains(&4242), "{keep:?}");
    assert!(
        keep.contains(&u32::MAX),
        "the ownership record's current pid must be kept even if the Work pid differs: {keep:?}"
    );
    assert_eq!(
        AgentSession::sweep_state_dirs(std::slice::from_ref(&anchor)),
        vec![state],
        "custom isolation state dirs must be swept"
    );

    // 有后继的 anchor 不再保留（finding 5 的上界）。
    let mut successor = sweep_test_record(2, None, WorkRecovery::Fail).with_resumed_from(WorkId(1));
    let result = WorkResult::failure(&successor.request, "done", 100, 200);
    terminalize(&mut successor, result);
    let keep = AgentSession::sweep_keep_pids(&[anchor, successor]);
    assert!(!keep.contains(&u32::MAX), "{keep:?}");
}

fn terminalize(record: &mut crate::subagent::WorkRecord, result: crate::subagent::WorkResult) {
    record.state = crate::subagent::work_store::WorkState::Terminal {
        result: Box::new(result),
        terminal_seq: 1,
    };
}

#[test]
fn sweep_keep_set_includes_resumable_interrupted_records() {
    use crate::subagent::{WorkId, WorkRecovery, WorkResult};

    let running = sweep_test_record(1, Some(11), WorkRecovery::Resume);

    let mut resumable = sweep_test_record(2, Some(22), WorkRecovery::Resume);
    let result = WorkResult::interrupted(
        &resumable.request,
        "work interrupted: process lost",
        Some("child.jsonl".to_string()),
        resumable.created_at_ms,
        200,
    );
    terminalize(&mut resumable, result);

    // 不可恢复的 interrupted（recovery=fail，resumable=false）不保留工作区。
    let mut dead = sweep_test_record(3, Some(33), WorkRecovery::Fail);
    let result = WorkResult::interrupted(
        &dead.request,
        "work interrupted: process lost",
        Some("child.jsonl".to_string()),
        dead.created_at_ms,
        200,
    );
    terminalize(&mut dead, result);

    // 正常终态记录不保留。
    let mut finished = sweep_test_record(4, Some(44), WorkRecovery::Resume);
    let result = WorkResult::failure(&finished.request, "done", 100, 200);
    terminalize(&mut finished, result);

    // 仍被未终态后继引用的原记录要保留。
    let mut anchor = sweep_test_record(5, Some(55), WorkRecovery::Resume);
    let result = WorkResult::failure(&anchor.request, "done", 100, 200);
    terminalize(&mut anchor, result);
    let successor = sweep_test_record(6, None, WorkRecovery::Resume).with_resumed_from(WorkId(5));

    let keep =
        AgentSession::sweep_keep_pids(&[running, resumable, dead, finished, anchor, successor]);
    assert_eq!(keep, vec![11, 22, 55]);
}

#[test]
fn permission_card_request_marks_dangerous_commands() {
    let dangerous = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "rm -rf ~/Documents"}),
        "/workspace",
    );
    let card =
        build_permission_card_request(&dangerous, "default mode asks".to_string(), Vec::new());
    assert!(
        card.dangerous,
        "destructive command must be marked dangerous"
    );

    let safe = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "git status"}),
        "/workspace",
    );
    let card = build_permission_card_request(&safe, "default mode asks".to_string(), Vec::new());
    assert!(!card.dangerous);
}

/// 回归（评审 finding #10）：`message_update` 的序列化键序必须是 TS 的
/// `{ type, message, assistantMessageEvent }`。
#[test]
fn message_update_serializes_in_ts_key_order() {
    let event = AgentSessionEvent::MessageUpdate {
        message: AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text("hi".to_string()),
            timestamp: 0,
        })),
        assistant_message_event: kiana_ai::types::AssistantMessageEvent::TextDelta {
            content_index: 0,
            delta: "x".to_string(),
            partial: Box::new(AssistantMessage::default()),
        },
    };
    let value = serde_json::to_value(&event).expect("serialize");
    let keys: Vec<&str> = value
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, vec!["type", "message", "assistantMessageEvent"]);
}

/// 回归（评审 finding #9）：`_normalizePromptSnippet` 用 JS 的 `/\s+/g` —— 该字符类
/// 包含 U+FEFF 而**不包含** U+0085（NEL）；不能直接用 Rust regex 的 Unicode `\s`。
#[test]
fn normalize_prompt_snippet_uses_js_whitespace_class() {
    assert_eq!(
        Core::normalize_prompt_snippet(Some(&"a\u{0085}b\u{FEFF}c".to_string())),
        Some("a\u{0085}b c".to_string())
    );
    assert_eq!(
        Core::normalize_prompt_snippet(Some(&"a\r\nb\tc".to_string())),
        Some("a b c".to_string())
    );
    assert_eq!(
        Core::normalize_prompt_snippet(Some(&"   ".to_string())),
        None
    );
}

/// 回归（评审 finding #2）：命令期的 `registerProvider` 失败必须像 TS 一样“抛出”
/// （Rust 侧为 panic，由 kiana-extensions runner 的 catch_item 转成同步 JS 异常），
/// 而不是静默成功。
#[tokio::test]
async fn provider_registration_error_throws_like_ts() {
    let runtime =
        ModelRuntime::create(kiana_config::models::runtime::CreateModelRuntimeOptions::default())
            .await
            .expect("model runtime");
    let config = kiana_config::models::composer::ProviderConfigInput {
        stream_simple: Some(Arc::new(
            |_model: &Model,
             _context: &kiana_ai::types::TranscriptContext,
             _options: kiana_ai::types::SimpleStreamOptions| {
                kiana_ai::event_stream::create_assistant_message_event_stream()
            },
        )),
        ..Default::default()
    };
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        match runtime.register_provider("test-provider", config) {
            Ok(()) => {}
            Err(error) => throw_provider_error(error),
        }
    }))
    .expect_err("registration error must throw");
    let message = panic
        .downcast_ref::<String>()
        .cloned()
        .expect("string panic payload");
    assert_eq!(
        message,
        "Provider test-provider: \"api\" is required when registering streamSimple."
    );
}

fn failure(message: &str) -> AssistantMessage {
    AssistantMessage {
        stop_reason: StopReason::Error,
        error_message: Some(message.to_string()),
        ..AssistantMessage::default()
    }
}

#[test]
fn provider_status_participates_in_retry_decisions() {
    assert_eq!(
        provider_status_from_message("Anthropic API error (429): slow down"),
        Some(429)
    );
    assert_eq!(
        provider_status_from_message(r#"{"status": 529, "message": "overloaded"}"#),
        Some(529)
    );
    assert_eq!(provider_status_from_message("HTTP 4000 tokens used"), None);
    assert_eq!(provider_status_from_message("no status here"), None);

    // 425/529 在 RETRYABLE_STATUS_CODES 里：即使文本正则不认识也要重试。
    assert!(assistant_error_is_retryable(
        &failure("API error (425): too early"),
        200_000
    ));
    assert!(assistant_error_is_retryable(
        &failure("API error (529): overloaded"),
        200_000
    ));
    // 501 / 401 不可重试。
    assert!(!assistant_error_is_retryable(
        &failure("API error (501): not implemented"),
        200_000
    ));
    assert!(!assistant_error_is_retryable(
        &failure("API error (401): unauthorized"),
        200_000
    ));
    // 上下文溢出永远不重试（走压缩路径）。
    assert!(!assistant_error_is_retryable(
        &failure("input exceeds the context length"),
        1_000
    ));
}

fn policy_model() -> Model {
    Model {
        id: "claude-test".to_string(),
        provider: "anthropic".to_string(),
        api: "anthropic-messages".to_string(),
        input: vec![kiana_ai::types::ModelInputModality::Text],
        context_window: Some(200_000),
        max_tokens: Some(8_192),
        ..Model::default()
    }
}

fn text_context(text: &str) -> kiana_ai::types::TranscriptContext {
    let context = kiana_ai::types::Context {
        system_prompt: None,
        messages: vec![kiana_ai::types::Message::User(
            kiana_ai::types::UserMessage {
                role: kiana_ai::types::UserRole::User,
                content: kiana_ai::types::UserContent::Text(text.to_string()),
                timestamp: 0,
            },
        )],
        tools: None,
    };
    kiana_ai::utils::transcript::normalize_context(&context)
}

/// 第 9 周 finding #10：请求策略把输出预算写进 `max_tokens`，并为 Anthropic 方言
/// 安装 cache 断点回调（在调用方 `onPayload` 之后生效）。
#[tokio::test]
async fn request_policy_writes_budget_and_cache_breakpoints() {
    let model = policy_model();
    let context = text_context("hello");
    let mut options = kiana_ai::types::SimpleStreamOptions::default();
    options.base.max_tokens = Some(4_096);
    options.base.on_payload = Some(Arc::new(|mut payload: serde_json::Value, _model| {
        payload["messages"][0]["content"][0]["text"] = serde_json::json!("rewritten-by-caller");
        Some(payload)
    }));

    apply_session_request_policy(&model, &context, &mut options).expect("policy passes");
    // caller 上限 4096 小于模型默认 8192，预算取 caller。
    assert_eq!(options.base.max_tokens, Some(4_096));
    assert!(
        options.base.on_payload_async.is_some(),
        "explicit cache semantics must install an async payload callback"
    );

    let payload = serde_json::json!({
        "messages": [{
            "role": "user",
            "content": [{ "type": "text", "text": "hi" }]
        }]
    });
    let rewritten = options
        .base
        .apply_on_payload(payload, &model)
        .await
        .expect("payload");
    assert_eq!(
        rewritten["messages"][0]["content"][0]["text"],
        serde_json::json!("rewritten-by-caller"),
        "the caller callback must run first"
    );
    assert_eq!(
        rewritten["messages"][0]["content"][0]["cache_control"],
        serde_json::json!({"type": "ephemeral"}),
        "cache breakpoints must be applied to the final wire payload"
    );
}

/// 能力门：上下文含图片而模型只声明文本时必须在发网络前返回 Unsupported。
#[test]
fn request_policy_rejects_vision_for_a_text_model() {
    let model = policy_model();
    let context = kiana_ai::types::TranscriptContext::from_normalized(kiana_ai::types::Context {
        system_prompt: None,
        messages: vec![kiana_ai::types::Message::User(
            kiana_ai::types::UserMessage {
                role: kiana_ai::types::UserRole::User,
                content: kiana_ai::types::UserContent::Blocks(vec![
                    kiana_ai::types::UserContentBlock::Image(kiana_ai::types::ImageContent {
                        kind_image: kiana_ai::types::ImageKind::Image,
                        data: "AAAA".to_string(),
                        mime_type: "image/png".to_string(),
                    }),
                ]),
                timestamp: 0,
            },
        )],
        tools: None,
    });
    let mut options = kiana_ai::types::SimpleStreamOptions::default();
    let error = apply_session_request_policy(&model, &context, &mut options)
        .expect_err("vision must be rejected");
    assert_eq!(error.kind, kiana_ai::AiErrorKind::Unsupported, "{error:?}");
    assert_eq!(options.base.max_tokens, None, "policy failed before budget");
}

#[cfg(unix)]
#[tokio::test]
async fn asynchronous_hook_reminders_are_deduplicated_bounded_and_session_local() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let mut commands: Vec<_> = (0..101)
                .map(|index| {
                    serde_json::json!({
                        "type": "command",
                        "command": format!("printf 'lint-{index:03}' >&2; exit 2"),
                        "asyncRewake": true,
                    })
                })
                .collect();
            commands.push(commands[100].clone());
            let groups: Vec<_> = commands.chunks(26).enumerate().map(|(index, hooks)| {
            serde_json::json!({"matcher": format!("batch-{index}"), "hooks": hooks})
        }).collect();
            let layers = ConfigLayers::new().with_layer(ConfigLayer::new(
                ConfigLayerSource::User,
                serde_json::json!({"hooks": {"PreToolUse": groups}}),
            ));
            let effective = layers.resolve().unwrap();
            let settings = SettingsManager::in_memory(Default::default());
            let audit = Arc::new(super::setup::SessionHookAudit::new());
            let workspace = tempfile::tempdir().unwrap();
            let cwd = workspace.path().to_str().unwrap();
            let (runner, diagnostics) =
                build_hook_runner(&layers, &effective, &settings, cwd, audit.clone(), &[]);
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
            let overflow = Arc::new(tokio::sync::Notify::new());
            let overflow_notice = overflow.clone();
            let listener: AgentSessionEventListener = Arc::new(move |event| {
                if matches!(event, AgentSessionEvent::HookNotification { message, .. }
                if message.contains("Dropped the oldest"))
                {
                    overflow_notice.notify_one();
                }
            });
            let runtime = Arc::new(HookRuntime::new(
                runner,
                Arc::new(Mutex::new(vec![(0, listener)])),
            ));
            let mut expected = 0;
            for (index, hooks) in commands.chunks(26).enumerate() {
                let input = HookInput::new(HookEvent::PreToolUse, "previous", cwd)
                    .with_tool_call(format!("batch-{index}"), serde_json::json!({}))
                    .with_tool_use_id(format!("call-{index}"));
                let outcome = runtime
                    .run_event(&input)
                    .await
                    .unwrap()
                    .expect("configured hooks");
                assert_eq!(outcome.runs.len(), hooks.len(), "batch {index}");
                expected += hooks.len();
                tokio::time::timeout(std::time::Duration::from_secs(30), async {
                    while audit
                        .records()
                        .iter()
                        .filter(|record| record.exit_code == Some(2))
                        .count()
                        < expected
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("hook completions");
            }
            tokio::time::timeout(std::time::Duration::from_secs(3), overflow.notified())
                .await
                .expect("queue limit warning");
            let fresh = HookRuntime::new(None, Arc::default());
            assert!(fresh.take_rewakes(200).is_empty());
            let reminders = runtime.take_rewakes(200);
            assert_eq!(reminders.len(), 100);
            let texts: std::collections::HashSet<_> = reminders
                .into_iter()
                .filter_map(|(_, reminder)| reminder.content.as_str().map(str::to_owned))
                .collect();
            assert_eq!(texts.len(), 100);
            assert!(texts.iter().any(|text| text.contains("lint-100")));
            assert_eq!(
                (0..26)
                    .filter(|index| !texts
                        .iter()
                        .any(|text| text.contains(&format!("lint-{index:03}"))))
                    .count(),
                1
            );
        })
        .await;
}

#[tokio::test]
async fn space_confinement_applies_to_host_nested_direct_shell_and_subagent_calls() {
    use crate::sdk::{CreateAgentSessionOptions, create_agent_session};
    use crate::workspace_confinement::{SPACE_COMMAND_SCOPE_NOTICE, SPACE_PATH_DENIAL};
    use kiana_ai::types::Message;
    use serde_json::json;

    let space = tempfile::tempdir().unwrap();
    let root = space.path().canonicalize().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("fixture.txt");
    let args = json!({"path": target, "content": "fixture"});
    let cwd = root.to_str().unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            for mode in ["off", "bypass"] {
                let settings = SettingsManager::in_memory(
                    serde_json::from_value(json!({"permissions": {"mode": mode}})).unwrap(),
                );
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd.into()),
                    agent_dir: Some(cwd.into()),
                    settings_manager: Some(settings),
                    session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                    tools: Some(vec!["write".into(), "read".into(), "bash".into()]),
                    ..Default::default()
                })
                .await
                .unwrap()
                .session;
                session.confine_tools_to_root(root.clone());

                let host_error = session
                    .execute_tool_for_host("write", args.clone(), None)
                    .await
                    .unwrap_err();
                assert!(host_error.to_string().contains(SPACE_PATH_DENIAL));
                assert_eq!(
                    session
                        .core
                        .tool_permission_refusal("write".into(), args.clone(), None)
                        .await
                        .as_deref(),
                    Some(SPACE_PATH_DENIAL),
                );
                assert_eq!(
                    session
                        .core
                        .tool_permission_refusal(
                            "read".into(),
                            json!({"path": "fixture.txt"}),
                            Some(outside.path().into()),
                        )
                        .await
                        .as_deref(),
                    Some(SPACE_PATH_DENIAL),
                );
                let known_escape = format!("cat '{}'", target.display());
                assert_eq!(
                    session
                        .bash_permission_refusal(&known_escape)
                        .await
                        .as_deref(),
                    Some(SPACE_PATH_DENIAL),
                    "{known_escape}",
                );
                // 未知范围命令：沙箱可用或 bypass 模式直接放行；沙箱不可用且 mode=off 时说明是策略不允许。
                let stub_probe = kiana_sandbox::SandboxProbe {
                    platform: kiana_sandbox::SandboxPlatform::Linux,
                    bwrap: Some(PathBuf::from("/nonexistent/bwrap")),
                    landlock_supported: false,
                    seatbelt: None,
                };
                session
                    .core
                    .set_space_command_sandbox_override(Some(Arc::new(
                        kiana_sandbox::SandboxManager::from_config(
                            kiana_sandbox::SandboxPolicy::workspace_write(root.clone()),
                            root.clone(),
                            kiana_sandbox::SandboxLaunchConfig {
                                requested_backend: kiana_sandbox::SandboxBackend::Bubblewrap,
                                bwrap_path: None,
                                probe: Some(stub_probe),
                            },
                        ),
                    )));
                assert_eq!(
                    session
                        .bash_permission_refusal("cat \"$FIXTURE_PATH\"")
                        .await,
                    None,
                );
                session.core.set_space_command_sandbox_override(None);
                if mode == "off" {
                    let refusal = session
                        .bash_permission_refusal("cat \"$FIXTURE_PATH\"")
                        .await
                        .expect("mode=off without sandbox must explain policy refusal");
                    assert!(refusal.contains(SPACE_COMMAND_SCOPE_NOTICE), "{refusal}");
                    assert!(refusal.contains("permissions.mode"), "{refusal}");
                    assert!(!refusal.contains("the Host cannot verify"), "{refusal}");
                } else {
                    assert_eq!(
                        session
                            .bash_permission_refusal("cat \"$FIXTURE_PATH\"")
                            .await,
                        None,
                    );
                }

                let call = AgentToolCall {
                    id: "write-call".into(),
                    name: "write".into(),
                    arguments: serde_json::from_value(args.clone()).unwrap(),
                    ..Default::default()
                };
                session
                    .agent()
                    .set_messages(vec![AgentMessage::Standard(Message::Assistant(
                        AssistantMessage::default(),
                    ))]);
                let nested = SessionNestedHost {
                    core: Arc::downgrade(&session.core),
                };
                let outcome = nested
                    .run_tool_call(call, "execute-code-call", None, |_| Box::pin(async {}))
                    .await;
                assert!(outcome.is_error);
                assert!(tool_result_text(&outcome.result.content).contains(SPACE_PATH_DENIAL));

                let definition = crate::agent_definition::parse_markdown_definition(
                    "---\ndescription: space test\n---\nfixture",
                    "space-test",
                    crate::agent_definition::AgentDefinitionSource::Project,
                    None,
                )
                .unwrap();
                let runtime = session
                    .prepare_subagent(definition, Default::default())
                    .unwrap();
                let error = runtime
                    .dispatch_tool("child-call", "write", args.clone())
                    .await
                    .unwrap_err();
                assert!(error.to_string().contains(SPACE_PATH_DENIAL));
                let request = PermissionRequest::from_tool_call("write", &args, &root);
                assert_eq!(
                    runtime
                        .permission_context()
                        .snapshot()
                        .evaluate(&request)
                        .reason(),
                    SPACE_PATH_DENIAL
                );
                assert!(!target.exists());
                session.dispose();
            }
        })
        .await;
}

#[test]
fn session_cache_retention_maps_setting_to_retention_with_capability_gate() {
    use kiana_ai::types::CacheRetention;
    use kiana_config::settings::CacheRetentionMode;

    let model = policy_model();
    let short = text_context("hello");
    let long = text_context(&"x".repeat(160_000));

    assert_eq!(
        session_cache_retention(CacheRetentionMode::FiveMinutes, &model, &short),
        Some(CacheRetention::Short)
    );
    assert_eq!(
        session_cache_retention(CacheRetentionMode::OneHour, &model, &short),
        Some(CacheRetention::Long)
    );
    assert_eq!(
        session_cache_retention(CacheRetentionMode::Auto, &model, &short),
        None,
        "auto keeps the adapter default for short conversations"
    );
    assert_eq!(
        session_cache_retention(CacheRetentionMode::Auto, &model, &long),
        Some(CacheRetention::Long)
    );

    let mut bedrock = policy_model();
    bedrock.api = "bedrock-converse-stream".to_string();
    assert_eq!(
        session_cache_retention(CacheRetentionMode::OneHour, &bedrock, &short),
        Some(CacheRetention::Long),
        "bedrock cachePoint writes ttl 1h for long retention"
    );
    let mut kiana_messages = policy_model();
    kiana_messages.api = "kiana-messages".to_string();
    assert_eq!(
        session_cache_retention(CacheRetentionMode::OneHour, &kiana_messages, &short),
        Some(CacheRetention::Long),
        "kiana-messages passes cacheRetention"
    );
    for api in ["google-generative-ai", "mistral-conversations"] {
        let mut unsupported = policy_model();
        unsupported.api = api.to_string();
        assert_eq!(
            session_cache_retention(CacheRetentionMode::OneHour, &unsupported, &short),
            None,
            "1h must not send a long-retention parameter to providers without one: {api}"
        );
    }
}
