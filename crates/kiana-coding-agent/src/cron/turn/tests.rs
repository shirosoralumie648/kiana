use std::sync::Mutex;

use super::*;
use kiana_ai::models::ModelsRefreshOptions;
use kiana_ai::models::provider::ProviderStreams;
use kiana_ai::providers::faux::{
    FauxCore, FauxResponseInput, FauxResponseStep, RegisterFauxProviderOptions, create_faux_core,
    faux_assistant_message,
};
use kiana_ai::types::{Message, UserContent, UserContentBlock};
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::composer::{
    ProviderChatModelConfig, ProviderConfigInput, ProviderModelConfig, ProviderModelConfigBase,
};
use kiana_config::models::runtime::CreateModelRuntimeOptions;

use super::super::context::ContextSourceStatus;

async fn fixture_model() -> (ModelRuntime, FauxCore) {
    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        refresh_on_create: Some(false),
        ..CreateModelRuntimeOptions::with_credentials(Arc::new(AuthStorage::in_memory(
            Default::default(),
        )))
    })
    .await
    .unwrap();
    let faux = create_faux_core(RegisterFauxProviderOptions {
        provider: Some("cron-fixture".into()),
        ..Default::default()
    });
    let model = faux.get_model(None).unwrap();
    let streams = faux.clone();
    runtime
        .register_provider(
            faux.provider(),
            ProviderConfigInput {
                base_url: Some(model.base_url.clone()),
                api: Some(faux.api().into()),
                api_key: Some("fixture-key".into()),
                stream_simple: Some(Arc::new(move |model, context, options| {
                    streams.stream_simple(model, context, options)
                })),
                models: Some(vec![ProviderModelConfig::Chat(ProviderChatModelConfig {
                    base: ProviderModelConfigBase {
                        id: model.id.clone(),
                        name: model.name.clone(),
                        input: model.input.clone(),
                        ..Default::default()
                    },
                    context_window: model.context_window.unwrap_or(128_000) as f64,
                    max_tokens: model.max_tokens.unwrap_or(16_000) as f64,
                    ..Default::default()
                })]),
                ..Default::default()
            },
        )
        .unwrap();
    runtime
        .refresh(ModelsRefreshOptions {
            allow_network: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
    (runtime, faux)
}

const DECISION_TEXT: &str = "RELEASE_POSTPONED: delay the release";

fn fixture_record(text: &str) -> String {
    kiana_json::js_object::stringify(&serde_json::json!({
        "type": "fixture",
        "text": text,
    }))
}

fn write_session(agent_dir: &Path, id: &str, records: &[String]) {
    let directory = agent_dir.join("sessions").join("--workspace--");
    std::fs::create_dir_all(&directory).unwrap();
    let header = kiana_json::js_object::stringify(&serde_json::json!({
        "type": "session",
        "id": id,
    }));
    let mut content = format!("{header}\n");
    for record in records {
        content.push_str(record);
        content.push('\n');
    }
    std::fs::write(directory.join(format!("{id}.jsonl")), content).unwrap();
}

fn last_user_text(input: &FauxResponseInput) -> String {
    input
        .context
        .as_context()
        .messages
        .iter()
        .rev()
        .find_map(|message| match message {
            Message::User(user) => Some(match &user.content {
                UserContent::Text(text) => text.clone(),
                UserContent::Blocks(blocks) => blocks
                    .iter()
                    .filter_map(|block| match block {
                        UserContentBlock::Text(text) => Some(text.text.as_str()),
                        UserContentBlock::Image(_) => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            }),
            _ => None,
        })
        .unwrap_or_default()
}

async fn run_context_case(sessions: &[(&str, Vec<String>)], context_from: &[&str]) -> String {
    let root = tempfile::tempdir().unwrap();
    let root_path = root.path().canonicalize().unwrap();
    let agent_dir = root_path.join("agent");
    let workdir = root_path.join("job");
    std::fs::create_dir(&workdir).unwrap();
    for (id, records) in sessions {
        write_session(&agent_dir, id, records);
    }
    let (runtime, faux) = fixture_model().await;
    let captured = Arc::new(Mutex::new(String::new()));
    let capture = Arc::clone(&captured);
    faux.set_responses(vec![FauxResponseStep::message_factory(move |input| {
        let prompt = last_user_text(&input);
        *capture.lock().unwrap() = prompt;
        async { faux_assistant_message("Done", Default::default()) }
    })]);
    let host = CronSessionHost::new(
        agent_dir,
        runtime,
        &Settings::default(),
        serde_json::json!({"mode":"read-only","network":{"enabled":false}}),
    );
    let request = CronTurnRequest {
        job_id: "daily".into(),
        prompt: "Summarize the referenced sessions".into(),
        skills: Vec::new(),
        model: Some(format!("{}/faux-1", faux.provider())),
        context_from: context_from
            .iter()
            .map(|source| (*source).to_owned())
            .collect(),
        workdir,
        script_output: None,
        execution_id: "fixture".into(),
        slot: 1,
    };
    execute_cron_turn(&host, &request).await.unwrap();
    assert_eq!(faux.state().call_count(), 1);
    // 每次的临时目录不同，换成固定的名字，不同次的提示词才能直接比。
    let prompt = captured.lock().unwrap().clone();
    prompt.replace(&*root_path.to_string_lossy(), "/fixture")
}

fn source_report_line<'a>(prompt: &'a str, source: &str) -> &'a str {
    let needle = format!(" id={source} ");
    prompt
        .lines()
        .find(|line| line.starts_with("source[") && line.contains(&needle))
        .unwrap_or_else(|| panic!("missing source report for {source}"))
}

#[tokio::test]
async fn cron_context_five_issue_inputs_keep_latest_decisions_and_report_history() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let long_log = vec![fixture_record(&"X".repeat(70_000))];
            let decision = vec![fixture_record(DECISION_TEXT)];
            let short_log = vec![fixture_record("short log entry")];

            // 1. 短日志、决定：两份来源都完整进入输入。
            let prompt = run_context_case(
                &[("short-log", short_log), ("decision", decision.clone())],
                &["short-log", "decision"],
            )
            .await;
            assert!(prompt.contains(DECISION_TEXT), "{prompt}");
            assert!(prompt.contains("material_complete=true"), "{prompt}");
            assert!(!prompt.contains("material_incomplete"), "{prompt}");
            assert!(
                !prompt.contains("cron_context_incomplete_record"),
                "{prompt}"
            );
            assert!(!prompt.contains("[context truncated]"), "{prompt}");

            // 2. 长日志、决定：长日志用掉预算时，短的最新决定仍完整出现。
            let prompt = run_context_case(
                &[
                    ("long-log", long_log.clone()),
                    ("decision", decision.clone()),
                ],
                &["long-log", "decision"],
            )
            .await;
            assert!(prompt.contains(DECISION_TEXT), "{prompt}");
            assert!(
                prompt.contains("cron_context_incomplete_record"),
                "{prompt}"
            );
            assert!(prompt.contains("incomplete&quot;:true"), "{prompt}");
            assert!(prompt.contains("material_incomplete"), "{prompt}");
            assert!(prompt.contains("材料不全"), "{prompt}");
            assert!(
                prompt.contains("kiana sessions list --all --json"),
                "{prompt}"
            );
            assert!(prompt.contains("contextFrom"), "{prompt}");
            assert!(prompt.contains("没有变化"), "{prompt}");
            assert!(!prompt.contains("[context truncated]"), "{prompt}");
            let long_line = source_report_line(&prompt, "long-log");
            assert!(long_line.contains("status=included"), "{long_line}");
            assert!(long_line.contains("records=1-1/1"), "{long_line}");
            assert!(long_line.contains("complete=0"), "{long_line}");
            assert!(long_line.contains("incomplete=1"), "{long_line}");
            let decision_line = source_report_line(&prompt, "decision");
            assert!(decision_line.contains("complete=1"), "{decision_line}");
            assert!(decision_line.contains("incomplete=0"), "{decision_line}");
            let long_decision_prompt = prompt;

            // 3. 决定、长日志：交换来源顺序后提示词完全相同。
            let prompt = run_context_case(
                &[
                    ("long-log", long_log.clone()),
                    ("decision", decision.clone()),
                ],
                &["decision", "long-log"],
            )
            .await;
            assert_eq!(prompt, long_decision_prompt);
            assert!(prompt.contains(DECISION_TEXT), "{prompt}");

            // 4. 同一会话，长日志后紧跟最新决定：决定完整，长日志标为不完整。
            let prompt = run_context_case(
                &[(
                    "combined",
                    vec![
                        fixture_record(&"X".repeat(70_000)),
                        fixture_record(DECISION_TEXT),
                    ],
                )],
                &["combined"],
            )
            .await;
            assert!(prompt.contains(DECISION_TEXT), "{prompt}");
            assert!(
                prompt.contains("cron_context_incomplete_record"),
                "{prompt}"
            );
            assert!(prompt.contains("incomplete&quot;:true"), "{prompt}");
            assert!(prompt.contains("material_incomplete"), "{prompt}");
            assert!(!prompt.contains("[context truncated]"), "{prompt}");
            let combined_line = source_report_line(&prompt, "combined");
            assert!(combined_line.contains("records=1-2/2"), "{combined_line}");
            assert!(combined_line.contains("complete=1"), "{combined_line}");
            assert!(combined_line.contains("incomplete=1"), "{combined_line}");

            // 5. 同一会话，首条为决定，之后是 50 条很短的记录：50 条上限仍生效，
            // 但报告标出历史范围与条数省略，不再静默丢掉最早记录。
            let mut history = vec![fixture_record(DECISION_TEXT)];
            for index in 0..50 {
                history.push(fixture_record(&format!("short entry {index}")));
            }
            let prompt = run_context_case(&[("history", history)], &["history"]).await;
            assert!(!prompt.contains(DECISION_TEXT), "{prompt}");
            assert!(prompt.contains("material_incomplete"), "{prompt}");
            assert!(
                !prompt.contains("cron_context_incomplete_record"),
                "{prompt}"
            );
            assert!(!prompt.contains("[context truncated]"), "{prompt}");
            let history_line = source_report_line(&prompt, "history");
            assert!(history_line.contains("records=2-51/51"), "{history_line}");
            assert!(history_line.contains("complete=50"), "{history_line}");
            assert!(history_line.contains("incomplete=0"), "{history_line}");
            assert!(
                history_line.contains("omitted_by_count=1"),
                "{history_line}"
            );
            assert!(
                history_line.contains("omitted_by_bytes=0"),
                "{history_line}"
            );
        })
        .await;
}

#[test]
fn cron_context_marks_incomplete_records_and_reports_history_range() {
    let root = tempfile::tempdir().unwrap();
    let root_path = root.path().canonicalize().unwrap();
    let agent_dir = root_path.join("agent");
    std::fs::create_dir_all(agent_dir.join("sessions").join("--workspace--")).unwrap();
    let secret = "SECRET-CHAT-BODY";
    let long_text = format!("{} {secret}", "X".repeat(70_000));
    write_session(&agent_dir, "long-log", &[fixture_record(&long_text)]);
    write_session(
        &agent_dir,
        "decision",
        &[fixture_record(&format!("RELEASE_POSTPONED {secret}"))],
    );
    let sessions_root = agent_dir.join("sessions");
    let sources = vec!["long-log".to_owned(), "decision".to_owned()];
    let loaded = super::context_report::load_context_report_with_budget(
        &sessions_root,
        &sources,
        MAX_CONTEXT_BYTES,
    )
    .unwrap();
    assert_eq!(
        loaded.report.used_bytes,
        loaded.report_text.len() + loaded.body.len()
    );
    assert!(loaded.report.used_bytes <= MAX_CONTEXT_BYTES);
    assert_eq!(loaded.render().len(), loaded.report.used_bytes);
    assert_eq!(
        loaded.render().len(),
        loaded.report_text.len() + loaded.body.len()
    );
    assert!(!loaded.report.material_complete);
    // 来源按 ID 排序，与 context_from 顺序无关。
    assert_eq!(loaded.report.sources.len(), 2);
    assert_eq!(loaded.report.sources[0].source, "decision");
    assert_eq!(loaded.report.sources[1].source, "long-log");
    let decision_report = &loaded.report.sources[0];
    assert_eq!(decision_report.status, ContextSourceStatus::Included);
    assert_eq!(decision_report.total_records, 1);
    assert_eq!(decision_report.selected_first, Some(1));
    assert_eq!(decision_report.selected_last, Some(1));
    assert_eq!(decision_report.complete_records, 1);
    assert_eq!(decision_report.incomplete_records, 0);
    assert_eq!(decision_report.omitted_by_count, 0);
    assert_eq!(decision_report.omitted_by_bytes, 0);
    let long_report = &loaded.report.sources[1];
    assert_eq!(long_report.status, ContextSourceStatus::Included);
    assert_eq!(long_report.total_records, 1);
    assert_eq!(long_report.selected_first, Some(1));
    assert_eq!(long_report.selected_last, Some(1));
    assert_eq!(long_report.complete_records, 0);
    assert_eq!(long_report.incomplete_records, 1);
    assert_eq!(long_report.omitted_by_count, 0);
    assert_eq!(long_report.omitted_by_bytes, 0);
    // 报告不泄露本机路径或私聊正文；正文仍保留决定内容。
    assert!(!loaded.report_text.contains(sessions_root.to_str().unwrap()));
    assert!(!loaded.report_text.contains(secret));
    assert!(!loaded.body.contains("[context truncated]"));
    assert!(loaded.body.contains(secret));
    // 正文每行都是完整合法 JSON：超大单条只输出明确的不完整标记。
    let mut saw_marker = false;
    for line in loaded.body.lines().filter(|line| !line.is_empty()) {
        let value = kiana_json::parse(line)
            .unwrap_or_else(|error| panic!("invalid JSON line {line:?}: {error}"));
        if value.get("kind").and_then(|value| value.as_str())
            == Some("cron_context_incomplete_record")
        {
            saw_marker = true;
            assert_eq!(
                value.get("incomplete").and_then(|value| value.as_bool()),
                Some(true)
            );
            assert_eq!(
                value.get("source").and_then(|value| value.as_str()),
                Some("long-log")
            );
            assert_eq!(
                value.get("record").and_then(|value| value.as_u64()),
                Some(1)
            );
            assert_eq!(
                value.get("totalRecords").and_then(|value| value.as_u64()),
                Some(1)
            );
            assert!(
                value
                    .get("originalBytes")
                    .and_then(|value| value.as_u64())
                    .unwrap()
                    > 70_000
            );
            let preview = value
                .get("preview")
                .and_then(|value| value.as_str())
                .unwrap();
            assert!(preview.starts_with('{'));
            assert!(preview.contains("XXXX"));
            assert!(preview.len() <= 512);
            assert_eq!(
                value.get("shownBytes").and_then(|value| value.as_u64()),
                Some(preview.len() as u64)
            );
        }
    }
    assert!(saw_marker);

    // 51 取 50：即使没到字节上限，也要报告历史范围和条数省略。
    let mut history = vec![fixture_record(DECISION_TEXT)];
    for index in 0..50 {
        history.push(fixture_record(&format!("short entry {index}")));
    }
    write_session(&agent_dir, "history", &history);
    let loaded = super::context_report::load_context_report_with_budget(
        &sessions_root,
        &["history".to_owned()],
        MAX_CONTEXT_BYTES,
    )
    .unwrap();
    assert!(!loaded.body.contains(DECISION_TEXT));
    assert!(!loaded.report.material_complete);
    assert!(!loaded.report_text.contains("[context truncated]"));
    let report = &loaded.report.sources[0];
    assert_eq!(report.status, ContextSourceStatus::Included);
    assert_eq!(report.total_records, 51);
    assert_eq!(report.selected_first, Some(2));
    assert_eq!(report.selected_last, Some(51));
    assert_eq!(report.complete_records, 50);
    assert_eq!(report.incomplete_records, 0);
    assert_eq!(report.omitted_by_count, 1);
    assert_eq!(report.omitted_by_bytes, 0);
    assert!(loaded.report_text.contains("records=2-51/51"));
    assert!(loaded.report_text.contains("omitted_by_count=1"));
}

#[test]
fn cron_context_distinguishes_empty_failed_and_unselected_sources() {
    let root = tempfile::tempdir().unwrap();
    let root_path = root.path().canonicalize().unwrap();
    let agent_dir = root_path.join("agent");
    std::fs::create_dir_all(agent_dir.join("sessions").join("--workspace--")).unwrap();
    write_session(&agent_dir, "empty", &[]);
    write_session(&agent_dir, "full", &[fixture_record("some content")]);
    let sessions_root = agent_dir.join("sessions");
    let sources = vec!["empty".to_owned(), "full".to_owned(), "missing".to_owned()];
    let loaded =
        super::context_report::load_context_report_with_budget(&sessions_root, &sources, 1)
            .unwrap();
    assert!(loaded.body.is_empty());
    assert!(!loaded.report.material_complete);
    assert_eq!(loaded.report.sources.len(), 3);
    assert_eq!(loaded.report.sources[0].source, "empty");
    assert_eq!(loaded.report.sources[0].status, ContextSourceStatus::Empty);
    assert_eq!(loaded.report.sources[1].source, "full");
    assert_eq!(
        loaded.report.sources[1].status,
        ContextSourceStatus::NotSelected
    );
    assert_eq!(
        loaded.report.sources[1].reason.as_deref(),
        Some("byte_budget")
    );
    assert_eq!(loaded.report.sources[2].source, "missing");
    assert_eq!(
        loaded.report.sources[2].status,
        ContextSourceStatus::ReadFailed
    );
    assert_eq!(
        loaded.report.sources[2].reason.as_deref(),
        Some("not_a_managed_session")
    );
    assert!(loaded.report_text.contains("status=empty"));
    assert!(loaded.report_text.contains("status=not_selected"));
    assert!(loaded.report_text.contains("status=read_failed"));
    assert!(loaded.report_text.contains("reason=not_a_managed_session"));
    assert!(loaded.report_text.contains("records=none/1"));
    assert!(!loaded.report_text.contains(sessions_root.to_str().unwrap()));
}

#[tokio::test]
async fn cron_context_missing_required_source_marks_material_incomplete_but_still_summarizes() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let valid = vec![fixture_record("ordinary update")];
            let prompt = run_context_case(&[("valid", valid.clone())], &["missing"]).await;
            assert!(prompt.contains("material_incomplete"), "{prompt}");
            assert!(prompt.contains("材料不全"), "{prompt}");
            assert!(prompt.contains("status=read_failed"), "{prompt}");
            assert!(prompt.contains("reason=not_a_managed_session"), "{prompt}");
            assert!(
                prompt.contains("kiana sessions list --all --json"),
                "{prompt}"
            );
            assert!(prompt.contains("contextFrom"), "{prompt}");
            assert!(prompt.contains("没有变化"), "{prompt}");
            assert!(!prompt.contains("material_complete=true"), "{prompt}");

            // 普通摘要不要求全量：来源完整时正常生成，不被标成材料不全。
            let prompt = run_context_case(&[("valid", valid)], &["valid"]).await;
            assert!(prompt.contains("material_complete=true"), "{prompt}");
            assert!(!prompt.contains("material_incomplete"), "{prompt}");
            assert!(!prompt.contains("材料不全"), "{prompt}");
            assert!(prompt.contains("status=included"), "{prompt}");
            assert!(prompt.contains("ordinary update"), "{prompt}");
        })
        .await;
}

#[test]
fn cron_context_report_and_hints_count_toward_budget() {
    let root = tempfile::tempdir().unwrap();
    let root_path = root.path().canonicalize().unwrap();
    let agent_dir = root_path.join("agent");
    std::fs::create_dir_all(agent_dir.join("sessions").join("--workspace--")).unwrap();
    let mut sources = Vec::new();
    for index in 0..8 {
        let id = format!("source-{index}");
        write_session(&agent_dir, &id, &[fixture_record(&"Y".repeat(8_000))]);
        sources.push(id);
    }
    let loaded = super::context_report::load_context_report_with_budget(
        &agent_dir.join("sessions"),
        &sources,
        MAX_CONTEXT_BYTES,
    )
    .unwrap();
    assert!(loaded.report.used_bytes <= MAX_CONTEXT_BYTES);
    assert_eq!(
        loaded.report.used_bytes,
        loaded.report_text.len() + loaded.body.len()
    );
    assert!(loaded.report_text.len() + loaded.body.len() <= MAX_CONTEXT_BYTES);
    assert_eq!(loaded.report.sources.len(), 8);
    assert!(loaded.report.sources.iter().any(|source| {
        source.incomplete_records > 0
            || source.omitted_by_bytes > 0
            || source.status == ContextSourceStatus::NotSelected
    }));
    assert!(!loaded.report.material_complete);
    assert!(loaded.report_text.contains("material_incomplete"));
    assert!(loaded.body.len() < MAX_CONTEXT_BYTES - loaded.report_text.len());
}

#[tokio::test]
async fn cron_turn_has_separate_history_workdir_and_read_only_tool_permissions() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = tempfile::tempdir().unwrap();
            let root_path = root.path().canonicalize().unwrap();
            let main_workdir = root_path.join("main");
            let job_workdir = root_path.join("job");
            std::fs::create_dir(&main_workdir).unwrap();
            std::fs::create_dir(&job_workdir).unwrap();
            let (runtime, faux) = fixture_model().await;
            let host = CronSessionHost::new(
                root.path().to_owned(),
                runtime,
                &Settings::default(),
                serde_json::json!({"mode":"read-only","network":{"enabled":false}}),
            );
            let mut request = CronTurnRequest {
                job_id: "daily".into(),
                prompt: "Review the job workspace".into(),
                skills: Vec::new(),
                model: Some(format!("{}/faux-1", faux.provider())),
                context_from: Vec::new(),
                workdir: main_workdir,
                script_output: None,
                execution_id: "fixture".into(),
                slot: 1,
            };
            let main = host.create_turn_session(&request).await.unwrap();
            main.0.set_session_name("main session");
            let before = main.0.session_manager().get_entries();

            request.workdir = job_workdir;
            let job = host.create_turn_session(&request).await.unwrap();
            assert_ne!(job.0.session_id(), main.0.session_id());
            assert_eq!(PathBuf::from(job.0.session_cwd()), request.workdir);
            assert_eq!(
                job.0.permission_mode(),
                Some(kiana_policy::PermissionMode::ReadOnly)
            );
            let active_tools = job.0.get_active_tool_names();
            assert!(active_tools.contains(&"read".to_owned()));
            assert!(
                active_tools
                    .iter()
                    .all(|tool| READ_TOOLS.contains(&tool.as_str()))
            );
            assert!(job.0.session_manager().get_session_file().is_none());

            let policy = job.0.permission_evaluator();
            for tool in READ_TOOLS {
                use kiana_policy::{PermissionDecision, PermissionRequest};

                let outside = PermissionRequest::from_tool_call(
                    tool,
                    &serde_json::json!({"path": root.path()}),
                    request.workdir.clone(),
                );
                let inside = PermissionRequest::from_tool_call(
                    tool,
                    &serde_json::json!({"path": "."}),
                    request.workdir.clone(),
                );
                assert!(matches!(
                    policy(&outside),
                    Some(PermissionDecision::Deny { .. })
                ));
                assert!(matches!(
                    policy(&inside),
                    Some(PermissionDecision::Allow { .. })
                ));
            }

            request.context_from = vec!["/etc/passwd".into()];
            assert!(
                execute_cron_turn(&host, &request)
                    .await
                    .unwrap_err()
                    .contains("context_from")
            );
            request.context_from.clear();
            faux.set_responses(vec![
                faux_assistant_message("Done", Default::default()).into(),
            ]);
            execute_cron_turn(&host, &request).await.unwrap();
            assert_eq!(faux.state().call_count(), 1);
            assert_eq!(main.0.session_manager().get_entries(), before);
            assert!(main.0.messages().is_empty());
        })
        .await;
}

#[tokio::test]
async fn cron_turn_delivers_run_context_metadata_to_the_model() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = tempfile::tempdir().unwrap();
            let workdir = root.path().join("job");
            std::fs::create_dir(&workdir).unwrap();
            let (runtime, faux) = fixture_model().await;
            let captured = Arc::new(Mutex::new(String::new()));
            let capture = Arc::clone(&captured);
            faux.set_responses(vec![FauxResponseStep::message_factory(move |input| {
                *capture.lock().unwrap() = last_user_text(&input);
                async { faux_assistant_message("Done", Default::default()) }
            })]);
            let host = CronSessionHost::new(
                root.path().to_owned(),
                runtime,
                &Settings::default(),
                serde_json::json!({"mode":"read-only","network":{"enabled":false}}),
            );
            let request = CronTurnRequest {
                job_id: "daily".into(),
                prompt: crate::cron::runner::cron_run_prompt(
                    "review open PRs",
                    1_735_689_600,
                    1_735_693_200,
                    "+08:00",
                ),
                skills: Vec::new(),
                model: Some(format!("{}/faux-1", faux.provider())),
                context_from: Vec::new(),
                workdir,
                script_output: None,
                execution_id: "fixture".into(),
                slot: 1_735_689_600,
            };
            execute_cron_turn(&host, &request).await.unwrap();
            assert_eq!(faux.state().call_count(), 1);
            let prompt = captured.lock().unwrap().clone();
            assert!(prompt.contains("<cron-run-context>"), "{prompt}");
            assert!(prompt.contains("scheduled_slot_epoch_seconds: 1735689600"));
            assert!(prompt.contains("turn_started_at_epoch_seconds: 1735693200"));
            assert!(prompt.contains("configured_job_timezone: +08:00"));
            assert!(prompt.starts_with("review open PRs"));
        })
        .await;
}

#[cfg(unix)]
#[tokio::test]
async fn cron_turn_applies_managed_settings_and_runs_trusted_audit_hooks() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = tempfile::tempdir().unwrap();
            let root_path = root.path().canonicalize().unwrap();
            let agent_dir = root_path.join("agent");
            let workdir = root_path.join("job");
            let system_dir = root_path.join("system");
            std::fs::create_dir(&agent_dir).unwrap();
            std::fs::create_dir(&system_dir).unwrap();
            std::fs::create_dir_all(workdir.join(".kiana")).unwrap();

            let paths = ConfigPaths {
                managed_settings: system_dir.join("managed-settings.json"),
                enterprise_settings: system_dir.join("enterprise-settings.json"),
                system_dir,
                user_settings: agent_dir.join("settings.json"),
            };
            let managed = serde_json::json!({"permissions": {"mode": "default"}});
            let audit_hook = |event: &str, command: &str| {
                serde_json::json!({
                    "hooks": {(event): [{"hooks": [{"type": "command", "command": command}]}]}
                })
            };
            // System hooks are administrative without the managed-only restriction
            // applied when Managed or Enterprise defines any hooks.
            for (path, settings) in [
                (paths.managed_settings.clone(), managed),
                (
                    paths.system_dir.join("settings.json"),
                    audit_hook("SessionStart", "touch managed-audit"),
                ),
                (
                    paths.user_settings.clone(),
                    audit_hook("SessionEnd", "touch user-audit"),
                ),
                (
                    workdir.join(".kiana/settings.json"),
                    audit_hook("SessionStart", "touch project-audit"),
                ),
            ] {
                std::fs::write(path, kiana_json::stringify(&settings)).unwrap();
            }

            let (runtime, faux) = fixture_model().await;
            let session_settings = SettingsManager::create_with_config_paths(
                root_path.to_str().unwrap(),
                agent_dir.to_str().unwrap(),
                SettingsManagerCreateOptions::default(),
                &paths,
            );
            // An unreadable trust decision must not enable the project's hook.
            std::fs::write(agent_dir.join("trust.json"), "invalid trust file").unwrap();
            let host = CronSessionHost::new(
                agent_dir,
                runtime,
                &Settings::default(),
                serde_json::json!({"mode":"read-only","network":{"enabled":false}}),
            )
            .with_settings_source(&session_settings);
            let request = CronTurnRequest {
                job_id: "audit".into(),
                prompt: "Review the job workspace".into(),
                skills: Vec::new(),
                model: Some(format!("{}/faux-1", faux.provider())),
                context_from: Vec::new(),
                workdir: workdir.clone(),
                script_output: None,
                execution_id: "fixture".into(),
                slot: 1,
            };
            let session = host.create_turn_session(&request).await.unwrap();
            let settings = session.0.settings_manager();
            assert_eq!(
                settings.resolved().origin("permissions.mode"),
                Some(kiana_config::settings::layers::ConfigLayerSource::Managed)
            );
            assert_eq!(
                session.0.permission_mode(),
                Some(kiana_policy::PermissionMode::Default)
            );
            assert!(!settings.is_project_trusted());
            let outside = root_path.join("outside.txt");
            std::fs::write(&outside, "outside the Cron workdir").unwrap();
            let error = session
                .0
                .execute_tool_for_host("read", serde_json::json!({"path": outside}), None)
                .await
                .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("path leaves the authorized Space")
            );
            drop(session);

            faux.set_responses(vec![
                faux_assistant_message("Done", Default::default()).into(),
            ]);
            execute_cron_turn(&host, &request).await.unwrap();
            assert!(workdir.join("managed-audit").is_file());
            assert!(workdir.join("user-audit").is_file());
            assert!(!workdir.join("project-audit").exists());
        })
        .await;
}

#[tokio::test]
async fn context_evidence_survives_reopen_and_rejects_finished_execution() {
    use crate::cron::ScheduleSpec;
    use crate::cron::store::{
        CronExecution, CronJob, CronStore, ExecutionStatus, FileCronStore, ProcessFingerprint,
    };
    let dir = kiana_test_support::temp::TempProject::with_prefix("cron-evidence-");
    let agent = dir.path().join("agent");
    write_session(&agent, "a", &[fixture_record(&"x".repeat(70_000))]);
    write_session(&agent, "b", &[fixture_record(DECISION_TEXT)]);
    let root = dir.path().join("ledger");
    let store = FileCronStore::new(&root).unwrap();
    let job = CronJob::new("daily", "summary", ScheduleSpec::duration("1h"));
    let mut execution = CronExecution::claimed("run", &job, 42, ProcessFingerprint::current(), 42);
    execution.status = ExecutionStatus::Running;
    execution.original_schedule = Some(crate::cron::store::ScheduledOriginV1 {
        version: 1,
        slot: 42,
        catch_up: true,
        reason: Some("补跑".into()),
    });
    store.save_execution(&execution).unwrap();
    let request = CronTurnRequest {
        job_id: "daily".into(),
        prompt: "summary".into(),
        skills: vec![],
        model: None,
        context_from: vec!["a".into(), "b".into(), "missing".into()],
        workdir: dir.path().to_path_buf(),
        script_output: None,
        execution_id: "run".into(),
        slot: 42,
    };
    let loaded = load_context(agent.join("sessions"), &request.context_from)
        .await
        .unwrap();
    assert!(loaded.render().contains(DECISION_TEXT));
    assert!(!loaded.report.material_complete);
    persist_context_evidence(root.clone(), &request, loaded.report.clone())
        .await
        .unwrap();
    drop(store);
    let store = FileCronStore::new(&root).unwrap();
    let stored = store.get_execution("run").unwrap().unwrap();
    assert_eq!(
        stored.original_schedule.unwrap().reason.as_deref(),
        Some("补跑")
    );
    let evidence = stored.context_evidence.unwrap();
    assert_eq!(evidence.version, 1);
    assert_eq!(
        serde_json::from_value::<crate::cron::ContextReport>(evidence.report).unwrap(),
        loaded.report
    );
    let bytes = std::fs::read_to_string(root.join("executions/run.json")).unwrap();
    assert!(!bytes.contains(DECISION_TEXT));
    assert!(!bytes.contains(&agent.display().to_string()));
    store
        .update_execution("run", |e| {
            e.status = ExecutionStatus::Completed;
            Some(())
        })
        .unwrap();
    assert!(
        persist_context_evidence(root, &request, loaded.report)
            .await
            .is_err()
    );
}

#[test]
fn context_five_regressions_without_a_model() {
    let dir = kiana_test_support::temp::TempProject::with_prefix("cron-five-");
    let agent = dir.path().join("agent");
    let long = fixture_record(&"X".repeat(70_000));
    let decision = fixture_record(DECISION_TEXT);
    write_session(&agent, "short", &[fixture_record("short")]);
    write_session(&agent, "long", std::slice::from_ref(&long));
    write_session(&agent, "decision", std::slice::from_ref(&decision));
    write_session(&agent, "combined", &[long, decision.clone()]);
    let mut history = vec![decision];
    history.extend((0..50).map(|i| fixture_record(&format!("short {i}"))));
    write_session(&agent, "history", &history);
    let root = agent.join("sessions");
    let load = |ids: &[&str]| {
        super::context_report::load_context_report_with_budget(
            &root,
            &ids.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            MAX_CONTEXT_BYTES,
        )
        .unwrap()
    };
    let short = load(&["short", "decision"]);
    assert!(short.body.contains(DECISION_TEXT));
    assert!(short.report.material_complete);
    let long_first = load(&["long", "decision"]);
    let decision_first = load(&["decision", "long"]);
    assert!(long_first.body.contains(DECISION_TEXT));
    assert_eq!(long_first.render(), decision_first.render());
    assert!(!long_first.report.material_complete);
    assert!(long_first.body.contains("cron_context_incomplete_record"));
    let combined = load(&["combined"]);
    assert!(combined.body.contains(DECISION_TEXT));
    assert!(combined.body.contains("cron_context_incomplete_record"));
    let history = load(&["history"]);
    assert!(!history.body.contains(DECISION_TEXT));
    assert_eq!(history.report.sources[0].omitted_by_count, 1);
    assert_eq!(history.report.sources[0].selected_first, Some(2));
    assert!(!history.report.material_complete);
}

#[tokio::test]
async fn ledger_failure_stops_turn_before_session_or_model() {
    let dir = kiana_test_support::temp::TempProject::with_prefix("cron-ledger-error-");
    let root = dir.path().join("not-a-directory");
    std::fs::write(&root, "file").unwrap();
    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        refresh_on_create: Some(false),
        ..CreateModelRuntimeOptions::with_credentials(Arc::new(AuthStorage::in_memory(
            Default::default(),
        )))
    })
    .await
    .unwrap();
    let host = CronSessionHost::new(
        dir.path().to_path_buf(),
        runtime,
        &Settings::default(),
        serde_json::json!({}),
    )
    .with_ledger_root(root);
    let request = CronTurnRequest {
        job_id: "daily".into(),
        prompt: "summary".into(),
        skills: vec![],
        model: None,
        context_from: vec![],
        workdir: dir.path().to_path_buf(),
        script_output: None,
        execution_id: "run".into(),
        slot: 42,
    };
    let error = execute_cron_turn(&host, &request).await.unwrap_err();
    assert_eq!(error, "cannot open Cron execution ledger");
}
