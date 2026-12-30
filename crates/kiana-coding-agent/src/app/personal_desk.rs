//! 专用管理目录在加载项目设置、迁移、创建会话与工具之前确定。
//! 将目录作为运行时输入传递。嵌入式使用者和并发调用保留各自的进程目录。

use crate::cli::args::{Application, Args, Handoff, Mode, first_command_word};
use crate::cli::setup::{CliExit, CliResult, Output};
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};
use std::path::{Path, PathBuf};

pub(super) const HOME_HINT: &str = r#"有个人事务仍处于选中状态。要回到团队工作台，退出后在同一档案下运行 kiana work -p "/work home"，再启动 kiana work。旧事务会保留。"#;

/// Normalize only a leading Work command. Avoid treating help, a named
/// operation or an unknown option as a prompt to the personal model.
pub(super) fn normalize(args: &mut Vec<String>) -> Result<(), &'static str> {
    const USAGE: &str = "Use kiana work <command> before its options. Local Work commands accept only global flags before work. To send literal text, use -p or --.";
    let (_, tail) = super::GlobalFlags::parse(args);
    let Some(first) = tail.first() else {
        return Ok(());
    };
    let extra = if first == "work" {
        0
    } else {
        // Use the regular parser to skip option values (including --app work).
        // A misplaced option must not turn a management command into model input.
        if !first.starts_with('-') || !tail.iter().any(|arg| arg == "work") {
            return Ok(());
        }
        let Some(index) = first_command_word(tail).filter(|&i| tail[i] == "work") else {
            return Ok(());
        };
        index
    };
    let rest = &tail[extra + 1..];
    let start = args.len() - tail.len() + extra;
    let (_, remaining) = super::GlobalFlags::parse(rest);
    let offset = start + rest.len() - remaining.len();
    // Allow global flags on either side of "work". In particular,
    // "work --offline portfolio" must remain a local portfolio query.
    args[start..=offset].rotate_left(1);
    match args.get(offset + 1).map(String::as_str) {
        Some("desk") => {
            args.splice(offset..offset + 2, ["--pm-desk".to_owned()]);
        }
        Some(action @ ("take" | "reconcile" | "decision" | "result")) => {
            let flag = format!("--pm-{action}");
            args.splice(offset..offset + 2, [flag]);
        }
        None => args[offset] = "--pm-desk".to_owned(),
        Some(option)
            if matches!(
                option,
                "--web"
                    | "--classic"
                    | "-p"
                    | "--print"
                    | "--mode"
                    | "--provider"
                    | "--model"
                    | "--thinking"
                    | "--max-turns"
                    | "--max-tokens"
                    | "--max-cost-usd"
                    | "--max-wall-clock-ms"
                    | "--session-dir"
                    | "--profile"
                    | "--personal-settings"
                    | "--project-dir"
                    | "--device-handoffs"
                    | "--source-dir"
            ) || option.starts_with("--mode=") =>
        {
            args[offset] = "--pm-desk".to_owned();
            if let Some(i) = first_command_word(&args[offset..])
                && matches!(
                    args[offset + i].as_str(),
                    "home"
                        | "link"
                        | "unlink"
                        | "charter"
                        | "portfolio"
                        | "schedule-history"
                        | "schedule-policy"
                        | "team"
                        | "report"
                        | "dispatch"
                        | "cancel"
                        | "run"
                        | "take"
                        | "decision"
                        | "result"
                        | "reconcile"
                        | "list"
                        | "show"
                        | "check"
                        | "audit"
                        | "desk"
                        | "auto"
                )
            {
                return Err(USAGE);
            }
        }
        _ if extra != 0 => return Err(USAGE),
        _ => {}
    }
    Ok(())
}

fn validate_desk_options(parsed: &Args, output: &Output) -> CliResult<()> {
    if parsed.pm_classic && (parsed.pm_web || parsed.print || parsed.mode.is_some()) {
        output.write_line_stderr("Use kiana work --classic in an interactive terminal.");
        return Err(CliExit::new(2));
    }
    if !parsed.pm_web && parsed.pm_device_handoffs {
        output.write_line_stderr("--device-handoffs requires kiana work --web.");
        return Err(CliExit::new(2));
    }
    if !parsed.pm_web && parsed.pm_personal_settings {
        output.write_line_stderr("--personal-settings requires kiana work desk --web.");
        return Err(CliExit::new(2));
    }
    if !parsed.pm_web
        && !parsed.pm_project_dirs.is_empty()
        && (!parsed.pm_desk
            || parsed.pm_classic
            || parsed.print
            || parsed.mode.is_some()
            || parsed.input_format.is_some()
            || parsed.output_format.is_some()
            || !parsed.file_args.is_empty()
            || !parsed.messages.is_empty()
            || !std::io::IsTerminal::is_terminal(&std::io::stdin()))
    {
        output.write_line_stderr(
            "--project-dir requires the interactive Work desk or kiana work --web.",
        );
        return Err(CliExit::new(2));
    }
    if !parsed.pm_source_dirs.is_empty()
        && parsed.pm_project_dirs.is_empty()
        && !matches!(
            parsed.pm_handoff,
            Some(
                Handoff::Take { .. }
                    | Handoff::Decision {
                        reply_key: Some(_),
                        ..
                    }
            )
        )
    {
        output.write_line_stderr(
            "Use --source-dir with work take, work decision --reply-stdin or work --project-dir.",
        );
        return Err(CliExit::new(2));
    }
    Ok(())
}

pub(super) fn workspace(
    parsed: &mut Args,
    cwd: String,
    agent_dir: &str,
    settings_policy: SettingsLoadPolicy,
    output: &Output,
) -> CliResult<String> {
    if !parsed.pm_desk && parsed.pm_handoff.is_none() {
        return Ok(cwd);
    }
    if parsed.application.is_some()
        || parsed.worktree.is_some()
        || parsed.remote.is_some()
        || parsed.session.is_some()
        || parsed.session_id.is_some()
        || parsed.resume
        || parsed.r#continue
        || parsed.fork.is_some()
        || parsed.ephemeral
        || parsed.no_session
        || parsed.serve
        || matches!(parsed.mode, Some(Mode::Acp))
    {
        output.write_line_stderr(
            "Personal PM owns its persistent local session. Remove --app, session selection, --worktree, --remote, --ephemeral, --no-session or ACP mode.",
        );
        return Err(CliExit::new(2));
    }
    validate_desk_options(parsed, output)?;
    if parsed.pm_web {
        if parsed.print
            || parsed.mode.is_some()
            || parsed.input_format.is_some()
            || parsed.output_format.is_some()
            || !parsed.messages.is_empty()
            || !parsed.file_args.is_empty()
            || parsed.serve_addr.is_some()
            || parsed.serve_token.is_some()
            || parsed.serve_control
        {
            output.write_line_stderr(
                "Use kiana work desk --web without prompt, protocol or daemon flags.",
            );
            return Err(CliExit::new(2));
        }
        parsed.print = true;
    }
    if parsed.pm_handoff.is_some() {
        prepare_handoff(parsed, output)?;
        return Ok(cwd);
    }
    parsed.application = Some(Application::Work);
    if parsed.help || parsed.version || parsed.list_models.is_some() {
        return Ok(cwd);
    }
    // Resolve the profile without borrowing project settings or project trust.
    // Pin a relative custom session root to the invoking directory only once.
    let settings = SettingsManager::create_with_policy_and_options(
        agent_dir,
        agent_dir,
        SettingsLoadPolicy {
            read_only: true,
            ..settings_policy
        },
        SettingsManagerCreateOptions {
            project_trusted: Some(false),
        },
    );
    let custom = super::resolve_session_dir(parsed.session_dir.as_deref(), &settings)
        .map(PathBuf::from)
        .map(|dir| Path::new(&cwd).join(dir));
    let root = kiana_session::workspace_home::root(Path::new(agent_dir), custom.as_deref());
    if crate::pm_remote::ide::check_local(&root).is_err() {
        output.write_line_stderr("管家已切换，请重新打开工作台。");
        return Err(CliExit::new(2));
    }
    let desk = kiana_session::personal_home::prepare_desk(&root).map_err(|error| {
        output.write_line_stderr(&format!("Cannot open Personal PM desk. {error}"));
        CliExit::new(1)
    })?;
    parsed.session_dir = custom.map(|path| path.to_string_lossy().into_owned());
    parsed.project_trust_override = Some(false);
    parsed.no_context_files = true;
    parsed.no_extensions = true;
    parsed.no_skills = true;
    parsed.no_prompt_templates = true;
    parsed.no_mcp = true;
    Ok(desk.to_string_lossy().into_owned())
}

fn prepare_handoff(parsed: &mut Args, output: &Output) -> CliResult<()> {
    let Some(handoff) = &mut parsed.pm_handoff else {
        return Ok(());
    };
    if parsed.pm_desk
        || !parsed.file_args.is_empty()
        || !parsed.messages.is_empty()
        || parsed.input_format.is_some()
        || parsed.mode.is_some()
        || uuid::Uuid::parse_str(handoff.id()).is_err()
        || handoff.reads_stdin() && parsed.api_key_stdin
    {
        output.write_line_stderr("Use one handoff ID in the receiving project without a prompt, shared stdin or protocol mode.");
        return Err(CliExit::new(2));
    }
    if matches!(
        handoff,
        Handoff::Decision {
            reply_key: None,
            ..
        } | Handoff::Result { .. }
    ) {
        // Local question and result lookups never need project prompts or tools.
        parsed.no_context_files = true;
        parsed.no_extensions = true;
        parsed.no_skills = true;
        parsed.no_prompt_templates = true;
        parsed.no_mcp = true;
    }
    if !parsed.help
        && !parsed.version
        && let Handoff::Decision {
            reply_key: Some(_),
            answer,
            ..
        } = handoff
    {
        *answer = Some(read_answer().map_err(|message| {
            output.write_line_stderr(message);
            CliExit::new(2)
        })?);
    }
    parsed.application = Some(Application::Work);
    parsed.print = true;
    Ok(())
}

// Consume the answer before extensions or any ordinary prompt handling.
fn read_answer() -> Result<crate::ephemeral::SecretString, &'static str> {
    use std::io::{IsTerminal, Read};
    let stdin = std::io::stdin();
    let mut value = String::new();
    let invalid = "请从标准输入提供单行答复，最多 768 字节。";
    if stdin.is_terminal() || stdin.lock().take(771).read_to_string(&mut value).is_err() {
        return Err(invalid);
    }
    let line = value
        .strip_suffix("\r\n")
        .or_else(|| value.strip_suffix('\n'))
        .unwrap_or(&value);
    if line.trim().is_empty() || line.len() > 768 || line.chars().any(char::is_control) {
        return Err(invalid);
    }
    Ok(line.to_owned().into())
}

fn approval_timeout() -> Result<Option<u64>, String> {
    std::env::var("KIANA_WORK_APPROVAL_TIMEOUT_MS")
        .ok()
        .map(|value| {
            value
                .parse::<u64>()
                .ok()
                .filter(|n| (100..=86_400_000).contains(n))
                .ok_or_else(|| {
                    "KIANA_WORK_APPROVAL_TIMEOUT_MS 应在 100 到 86400000 毫秒之间。".to_owned()
                })
        })
        .transpose()
}

pub(super) async fn receive(
    session: &kiana_session::agent_session::AgentSession,
    handoff: &Handoff,
    source_dirs: &[String],
) -> Result<String, String> {
    use kiana_session::personal_home::portfolio;
    let engine = session.work_engine();
    if engine
        .active_work_uid()
        .await
        .map_err(|error| error.to_string())?
        .is_some()
    {
        return Err(
            "Another Work is focused here. Return to this project's PM Home before claiming."
                .into(),
        );
    }
    engine.open_pm_home().map_err(|error| error.to_string())?;
    let sources: Vec<_> = source_dirs.iter().map(PathBuf::from).collect();
    // Only user-reviewed dispatches have an owner capable of receiving Ask.
    // Headless direct work take retains its fail-closed behavior.
    let _approvals = match handoff {
        Handoff::Take {
            id,
            reviewed: Some(_),
        }
        | Handoff::Decision {
            id,
            reply_key: Some(_),
            ..
        } => {
            let ttl = approval_timeout()?;
            Some(kiana_server::daemon::dispatch_approvals::bind(session, id, ttl).await?)
        }
        _ => None,
    };
    match handoff {
        Handoff::Reconcile { id } => portfolio::reconcile(session, id).await,
        Handoff::Result { id } => {
            let (state, lifecycle, reply) = portfolio::ProjectReply::for_result(session, id)
                .await
                .map_err(|e| e.to_string())?;
            let mut value = serde_json::json!(reply);
            if state != kiana_pm_core::State::Accepted {
                value["state"] = serde_json::json!(state);
                value["accepted"] = serde_json::json!(false);
                value["notice"] = serde_json::json!(if lifecycle.as_str() == "rejected" {
                    "尚未通过验收，项目已拒绝本次交付。"
                } else {
                    "尚未通过验收，请核对执行记录。"
                });
            }
            Ok(kiana_json::stringify_native(&value))
        }
        Handoff::Take { id, reviewed } => {
            crate::work_cli::batch::card::check(session, id)?;
            portfolio::take_reviewed_with_sources(session, id, reviewed.as_deref(), &sources).await
        }
        Handoff::Decision {
            id,
            reply_key: None,
            ..
        } => {
            let question = portfolio::review_decision(session, id).await?;
            Ok(kiana_json::stringify_native(&serde_json::json!(question)))
        }
        Handoff::Decision {
            id,
            reply_key: Some(key),
            answer,
        } => {
            let text = answer.as_deref().ok_or("请提供答复。")?;
            portfolio::answer_decision_with_sources(session, id, key, text.to_owned(), &sources)
                .await
        }
    }
}

/// A separate loopback surface. The user can opt in to reviewed handoffs
/// in named local directories. No workspace APIs or command interpreter.
pub(super) async fn browser(
    session: &kiana_session::agent_session::AgentSession,
    parsed: &Args,
    agent_dir: &str,
    no_config: bool,
    output: &Output,
) -> i32 {
    use tokio_util::sync::CancellationToken;
    let engine = session.work_engine();
    let active = engine.active_work_uid().await;
    if matches!(active, Ok(Some(_))) {
        output.write_line_stderr(HOME_HINT);
        return 2;
    }
    if session.durable_work_store().is_none()
        || active.is_err()
        || (!session.on_pm_home() && engine.open_pm_home().is_err())
    {
        output.write_line_stderr("未能打开个人工作台首页，请检查个人档案和工作记录。");
        return 2;
    }
    let executor = match crate::work_cli::batch::BrowserProjects::open(
        &parsed.pm_project_dirs,
        &parsed.pm_source_dirs,
        Path::new(agent_dir),
        parsed.session_dir.as_deref(),
        no_config,
        false,
    ) {
        Ok(value) => value,
        Err(error) => {
            output.write_line_stderr(&error);
            return 2;
        }
    };
    if let Some(exec) = &executor {
        output.write_line_stderr(&format!(
            "本次链接持有人可确认接单、查看和答复现场规划问题，可能启动执行。项目使用各自的权限和模型。允许的项目有 {}。",
            exec.projects().join("、")
        ));
        if !parsed.pm_source_dirs.is_empty() {
            output.write_line_stderr("额外的上游目录仅用于核对验收版本，不授权接单。");
        }
    }
    if parsed.pm_personal_settings {
        output.write_line_stderr("本次链接持有人可查看和修改本机个人记忆、个人安排与汇报偏好。");
    }
    if parsed.pm_device_handoffs {
        if !session.desk_channel_enabled() {
            output.write_line_stderr(
                "使用 --device-handoffs 前请先在 pm-sync.json 中启用工作台频道。",
            );
            return 2;
        }
        output.write_line_stderr(
            "本次链接持有人可以确认跨设备提议。发送的内容对账号服务及有权读取频道的设备可见。",
        );
    }
    let shutdown = CancellationToken::new();
    let web = kiana_server::daemon::serve_personal_desk(
        session.clone(),
        executor,
        parsed.pm_personal_settings,
        parsed.pm_device_handoffs,
        |url| {
            output.write_line_stderr(
                "在本机浏览器打开个人工作台。链接可访问本次会话，请勿分享。按 Ctrl+C 关闭。",
            );
            output.write_line_stderr(&url);
        },
        shutdown.clone(),
    );
    tokio::pin!(web);
    let result = tokio::select! {
        result = &mut web => result,
        signal = tokio::signal::ctrl_c() => {
            shutdown.cancel();
            signal.and(web.await)
        }
    };
    if let Err(error) = result {
        output.write_line_stderr(&format!("无法运行个人工作台网页。{error}"));
        return 1;
    }
    0
}
