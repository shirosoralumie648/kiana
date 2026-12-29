//! 区分显式路径、本项目会话和其他项目的候选。只有所有选择分支都未命中时才走默认建会话路径。

use super::stdin::prompt_confirm;
use super::support::js_truthy;
use crate::cli::args::Args;
use crate::cli::session_picker::select_session;
use crate::cli::setup::{CliExit, CliResult, Output, Style};
use kiana_config::settings::SettingsManager;
use kiana_core::config::ENV_SESSION_DIR;
use kiana_session_core::session_manager::{NewSessionOptions, SessionInfo, SessionManager};
use kiana_tui::theme::stop_theme_watcher;
use std::io::IsTerminal;
use std::sync::Arc;

/// `ResolvedSession`。
///
/// `resolveSessionPath` 的返回：前三种都带可直接打开的 `path`，区别只在来源与调用方
/// 是否需要提示跨项目 fork；`NotFound` 携带原始参数用于错误文案。
#[derive(Debug, Clone, PartialEq, Eq)]
enum ResolvedSession {
    /// 直接文件路径。
    Path { path: String },
    /// 当前项目中的会话。
    Local { path: String },
    /// 其它项目中的会话。
    Global { path: String, cwd: String },
    /// 未找到。
    NotFound { arg: String },
}

/// `findLocalSessionByExactId(sessionId, cwd, sessionDir?)`。
///
/// 精确 id 查找不走会话列表（`SessionManager::find_by_id` 只扫描目录中的 header），
/// 因此不会加载消息体；找不到返回 `Ok(None)`，只有目录解析/创建失败才返回错误。
fn find_local_session_by_exact_id(
    session_id: &str,
    cwd: &str,
    session_dir: Option<&str>,
) -> CliResult<Option<ResolvedSession>> {
    match SessionManager::find_by_id(cwd, session_id, session_dir) {
        Ok(Some(path)) => Ok(Some(ResolvedSession::Local { path })),
        Ok(None) => Ok(None),
        Err(error) => Err(report_session_error(&Output::process(), &error)),
    }
}

/// `resolveSessionPath(sessionArg, cwd, sessionDir?)`。
///
/// 按 TS 的固定顺序解析 `--session`/`--fork` 的参数：
/// 1. 含路径分隔符（`/` 或 `\`）或以 `.jsonl` 结尾 → 视为文件路径，相对 `cwd` 解析；
///    这里不检查文件是否存在，是否存在/能否新建由后续的 `SessionManager::open` 或
///    `SessionManager::fork_from` 决定。
/// 2. 当前项目内精确 id 命中 → `Local`。
/// 3. 当前项目会话列表中第一个 id 前缀匹配 → `Local`（先后取决于
///    `SessionManager::list` 的返回顺序）。
/// 4. 全局会话列表先找精确 id、再找前缀 → `Global`（带该会话的 cwd）。
/// 5. 都不命中 → `NotFound`。
///
/// 空串 `session_dir` 按“未设置”处理，全局列表回退到默认目录（与 TS 的真值语义一致；
/// 见下方注释）。列表读取失败会打印 `Error: ...` 并返回退出码 1。
async fn resolve_session_path(
    session_arg: &str,
    cwd: &str,
    session_dir: Option<&str>,
) -> CliResult<ResolvedSession> {
    if session_arg.contains('/') || session_arg.contains('\\') || session_arg.ends_with(".jsonl") {
        return Ok(ResolvedSession::Path {
            path: kiana_core::paths::resolve_path(
                session_arg,
                cwd,
                &kiana_core::paths::PathInputOptions::default(),
            ),
        });
    }

    if let Some(exact) = find_local_session_by_exact_id(session_arg, cwd, session_dir)? {
        return Ok(exact);
    }

    let local_sessions = SessionManager::list(cwd, session_dir, None, None)
        .await
        .map_err(|error| report_list_error(&Output::process(), &error))?;
    if let Some(local_match) = local_sessions
        .iter()
        .find(|session| session.id.starts_with(session_arg))
    {
        return Ok(ResolvedSession::Local {
            path: local_match.path.clone(),
        });
    }

    // TS: `SessionManager.listAll(sessionDir)` 里 `customSessionDir` 用真值判断，
    // 空串是假值 → 回退到默认的全局 sessions 目录（而不是扫描 `""`）。
    let all_sessions = match session_dir.filter(|dir| !dir.is_empty()) {
        Some(dir) => SessionManager::list_all_in(dir, None, None).await,
        None => SessionManager::list_all(None, None).await,
    }
    .map_err(|error| report_list_error(&Output::process(), &error))?;
    let global_match = all_sessions
        .iter()
        .find(|session| session.id == session_arg)
        .or_else(|| {
            all_sessions
                .iter()
                .find(|session| session.id.starts_with(session_arg))
        });
    if let Some(global_match) = global_match {
        return Ok(ResolvedSession::Global {
            path: global_match.path.clone(),
            cwd: global_match.cwd.clone(),
        });
    }

    Ok(ResolvedSession::NotFound {
        arg: session_arg.to_string(),
    })
}

/// `forkSessionOrExit(sourcePath, cwd, sessionDir?, sessionId?)`。
fn fork_session_or_exit(
    source_path: &str,
    cwd: &str,
    session_dir: Option<&str>,
    session_id: Option<String>,
    output: &Output,
) -> CliResult<SessionManager> {
    SessionManager::fork_from(
        source_path,
        cwd,
        session_dir,
        Some(NewSessionOptions {
            id: session_id,
            parent_session: None,
        }),
    )
    .map_err(|error| report_session_error(output, &error))
}

async fn open_path_handoff(
    path: &str,
    cwd: &str,
    session_dir: Option<&str>,
    settings_manager: &SettingsManager,
    output: &Output,
) -> CliResult<SessionManager> {
    super::session_handoff::open_path_with_handoff(path, cwd, session_dir, settings_manager, output)
        .await
}

async fn continue_handoff(
    cwd: &str,
    session_dir: Option<&str>,
    settings_manager: &SettingsManager,
    output: &Output,
) -> CliResult<SessionManager> {
    super::session_handoff::continue_with_handoff(cwd, session_dir, settings_manager, output).await
}

/// 根据用户的会话选择和项目目录创建或恢复会话。
///
/// 分支顺序固定为“先命中先返回”：
/// 1. `--no-session` / `--help` / `--list-models`：返回内存会话，不写盘
///    （`get_session_file()` 恒为 `None`）；`--session-id` 仍作为新会话 id，非法 id 会
///    报错。
/// 2. `--fork`：若同时给了 `--session-id` 且当前项目已存在该 id，直接报错退出 1；
///    否则解析源会话并 fork（源不存在 → 报错退出 1）。
/// 3. `--session`：`Path`/`Local` 直接打开；`Global` 先打印会话所在项目并提示是否
///    fork 到当前目录，拒绝或 stdin EOF 都以 0 返回。
/// 4. `--resume`：启动会话选择器；未选中时打印 `No session selected` 并以 0 返回。
/// 5. `--continue`：打开最近的会话。
/// 6. `--session-id`：当前项目已有同 id → 打开；否则打印 Warning 后新建。
/// 7. 未指定会话的本地 Work 复用当前目录的个人 PM 日志。其他情况新建会话。
///
/// `session_dir` 会原样传给会话查找/打开/新建入口（内存会话除外）。`Err(CliExit)`
/// 也可能表示用户取消选择，调用方应保留其中的退出码。
pub async fn create_session_manager(
    parsed: &Args,
    cwd: &str,
    session_dir: Option<&str>,
    settings_manager: &SettingsManager,
    output: &Output,
) -> CliResult<SessionManager> {
    // help/list-models 也需要一个可工作的 SessionManager，但绝不能持久化：否则会得到一个
    // 持久化的 `SessionManager`（`get_session_file()` 为 `Some`，文件本身仍要等到首条
    // user/assistant 消息才真正写盘，见 `kiana-session-core` 的 `persist_last_entry`）。
    // in-memory 会话的 `get_session_file()` 恒为 `None`，`tests/session_id_readonly.rs`
    // 对 help 路径断言 `get_session_file().is_none()`、对进程级路径断言磁盘上无该会话文件。
    if parsed.no_session || parsed.help || parsed.list_models.is_some() {
        return SessionManager::in_memory(
            cwd,
            parsed.session_id.clone().map(|id| NewSessionOptions {
                id: Some(id),
                parent_session: None,
            }),
            None,
        )
        .map_err(|error| report_session_error(output, &error));
    }

    if let Some(fork_arg) = js_truthy(parsed.fork.as_deref()).map(str::to_string) {
        if let Some(session_id) = js_truthy(parsed.session_id.as_deref()).map(str::to_string)
            && find_local_session_by_exact_id(&session_id, cwd, session_dir)?.is_some()
        {
            // 只在当前项目内查重：fork 出来的新会话必须能用这个 id 新建，因此已存在就
            // 直接失败，而不是像普通 `--session-id` 分支那样复用旧会话。
            output.write_line_stderr(
                &Style::detect().red(&format!("Session already exists with id '{session_id}'")),
            );
            return Err(CliExit::new(1));
        }

        let resolved = resolve_session_path(&fork_arg, cwd, session_dir).await?;
        return match resolved {
            ResolvedSession::Path { path }
            | ResolvedSession::Local { path }
            | ResolvedSession::Global { path, .. } => {
                fork_session_or_exit(&path, cwd, session_dir, parsed.session_id.clone(), output)
            }
            ResolvedSession::NotFound { arg } => {
                output.write_line_stderr(
                    &Style::detect().red(&format!("No session found matching '{arg}'")),
                );
                Err(CliExit::new(1))
            }
        };
    }

    if let Some(session_arg) = js_truthy(parsed.session.as_deref()).map(str::to_string) {
        let resolved = resolve_session_path(&session_arg, cwd, session_dir).await?;
        return match resolved {
            ResolvedSession::Path { path } | ResolvedSession::Local { path } => {
                open_path_handoff(&path, cwd, session_dir, settings_manager, output).await
            }
            ResolvedSession::Global {
                path,
                cwd: other_cwd,
            } => {
                output.write_line_stdout(
                    &Style::detect()
                        .yellow(&format!("Session found in different project: {other_cwd}")),
                );
                match prompt_confirm("Fork this session into current directory?", output).await {
                    Some(true) => {}
                    Some(false) => {
                        output.write_line_stdout(&Style::detect().dim("Aborted."));
                        return Err(CliExit::new(0));
                    }
                    // EOF 没有给出明确答复。静默退出，既不复制会话也不继续提示。
                    None => return Err(CliExit::new(0)),
                }
                fork_session_or_exit(&path, cwd, session_dir, None, output)
            }
            ResolvedSession::NotFound { arg } => {
                output.write_line_stderr(
                    &Style::detect().red(&format!("No session found matching '{arg}'")),
                );
                Err(CliExit::new(1))
            }
        };
    }

    if parsed.resume {
        return resume_session(cwd, session_dir, settings_manager, output).await;
    }

    if parsed.r#continue {
        return continue_handoff(cwd, session_dir, settings_manager, output).await;
    }

    if let Some(session_id) = js_truthy(parsed.session_id.as_deref()).map(str::to_string) {
        if let Some(existing) = find_local_session_by_exact_id(&session_id, cwd, session_dir)? {
            let ResolvedSession::Local { path } = existing else {
                unreachable!("find_local_session_by_exact_id only returns Local");
            };
            return open_path_handoff(&path, cwd, session_dir, settings_manager, output).await;
        }
        output.write_line_stderr(&Style::detect().yellow(&format!(
            "Warning: No project session found with id '{session_id}'; creating a new session with that id."
        )));
    }

    default_session(parsed, cwd, session_dir, settings_manager, output)
}

/// An explicit session, fork, resume or continuation has precedence over the PM journal.
pub(super) fn default_session(
    parsed: &Args,
    cwd: &str,
    session_dir: Option<&str>,
    settings_manager: &SettingsManager,
    output: &Output,
) -> CliResult<SessionManager> {
    if parsed.application == Some(crate::cli::args::Application::Work)
        && parsed.session_id.is_none()
        && !parsed.ephemeral
        && parsed.remote.is_none()
    {
        use kiana_session::workspace_home::{WorkspaceHome, root};
        use std::path::Path;
        let home_root = root(&settings_manager.agent_dir(), session_dir.map(Path::new));
        return WorkspaceHome::prepare(&home_root, Path::new(cwd))
            .and_then(|home| home.open(cwd))
            .map_err(|error| {
                if parsed.pm_desk {
                    output.write_line_stderr(&format!(
                        "Cannot open Personal PM desk. {error}\nIf it is already running, use that terminal or browser link, or close it first."
                    ));
                } else {
                    output.write_line_stderr(&format!("Cannot open this project's PM Home. {error}"));
                }
                let busy = error.get_ref().is_some_and(|source| {
                    matches!(
                        source.downcast_ref::<kiana_session_core::session_writer_lease::SessionWriterLeaseError>(),
                        Some(kiana_session_core::session_writer_lease::SessionWriterLeaseError::Busy { .. })
                    )
                });
                let code = if busy
                    && matches!(parsed.pm_handoff.as_ref(), Some(crate::cli::args::Handoff::Reconcile { .. }))
                {
                    crate::work_cli::auto::RECONCILE_BUSY
                } else {
                    1
                };
                CliExit::new(code)
            });
    }
    SessionManager::create(
        cwd,
        session_dir,
        Some(NewSessionOptions {
            id: parsed.session_id.clone(),
            parent_session: None,
        }),
    )
    .map_err(|error| report_session_error(output, &error))
}

async fn resume_session(
    cwd: &str,
    session_dir: Option<&str>,
    settings_manager: &SettingsManager,
    output: &Output,
) -> CliResult<SessionManager> {
    // stdout 不是终端（或测试捕获输出）时打不开会话选择 TUI，改输出当前项目的文字
    // 会话清单；`--mode json/rpc` 下 stdout 已被协议接管，清单会写到 stderr。
    if output.is_capture() || !std::io::stdout().is_terminal() {
        return resume_session_without_tty(cwd, session_dir, output).await;
    }
    let snapshots = super::resume_selection::ResumeSelections::default();
    let current_snapshots = snapshots.clone();
    let current_cwd = cwd.to_string();
    let current_session_dir = session_dir.map(str::to_string);
    let current_loader_cwd = current_cwd.clone();
    let current_loader_dir = current_session_dir.clone();
    let current_sessions_loader: kiana_selectors::components::session_selector::SessionsLoader =
        Arc::new(move |on_progress, signal| {
            let cwd = current_loader_cwd.clone();
            let session_dir = current_loader_dir.clone();
            let snapshots = current_snapshots.clone();
            Box::pin(async move {
                let progress = super::resume_selection::progress_without_partial(on_progress);
                let sessions = SessionManager::list_selected(
                    &cwd,
                    session_dir.as_deref(),
                    progress,
                    signal.as_ref(),
                )
                .await?;
                Ok(snapshots.record(sessions))
            })
        });
    let all_loader_dir = current_session_dir.clone();
    let all_snapshots = snapshots.clone();
    let all_sessions_loader: kiana_selectors::components::session_selector::SessionsLoader =
        Arc::new(move |on_progress, signal| {
            let session_dir = all_loader_dir.clone();
            let snapshots = all_snapshots.clone();
            Box::pin(async move {
                let progress = super::resume_selection::progress_without_partial(on_progress);
                let sessions = match session_dir.filter(|dir| !dir.is_empty()) {
                    Some(dir) => {
                        SessionManager::list_all_selected_in(&dir, progress, signal.as_ref()).await
                    }
                    None => SessionManager::list_all_selected(progress, signal.as_ref()).await,
                }?;
                Ok(snapshots.record(sessions))
            })
        });
    let selected = select_session(
        current_sessions_loader,
        all_sessions_loader,
        settings_manager,
    )
    .await;
    // 先停止主题 watcher，再把选择器的结果/错误向上传递（对应 TS 的 `finally`）；
    // 这样无论选中、取消还是读取列表失败，都不会遗留监听。
    stop_theme_watcher();
    let selected = selected?;
    let Some(selected_path) = selected else {
        output.write_line_stdout(&Style::detect().dim("No session selected"));
        return Err(CliExit::new(0));
    };
    let Some(selected) = snapshots.get(&selected_path) else {
        output.write_line_stderr(
            &Style::detect().red("所选会话在加载期间发生变化。请重新打开会话选择器后重试。"),
        );
        return Err(CliExit::new(1));
    };
    super::session_handoff::open_selected_with_handoff(
        &selected,
        cwd,
        session_dir,
        settings_manager,
        output,
    )
    .await
}

/// 非终端下的 `--resume`：列出当前项目会话后以退出码 0 结束，不创建选择器。
async fn resume_session_without_tty(
    cwd: &str,
    session_dir: Option<&str>,
    output: &Output,
) -> CliResult<SessionManager> {
    let sessions = SessionManager::list(cwd, session_dir, None, None)
        .await
        .map_err(|error| report_list_error(output, &error))?;
    write_session_list(&sessions, output);
    output.write_line_stdout("Use \"kiana --session <id>\" to open a session.");
    Err(CliExit::new(0))
}

/// 把会话信息渲染成纯文字表格；控制字符会转义，避免破坏终端/日志。
fn write_session_list(sessions: &[SessionInfo], output: &Output) {
    if sessions.is_empty() {
        output.write_line_stdout("No sessions");
        return;
    }
    output.write_line_stdout("ID\tTITLE\tUPDATED\tMESSAGES");
    for session in sessions {
        let title = session
            .name
            .as_deref()
            .filter(|name| !name.is_empty())
            .unwrap_or(session.first_message.as_str());
        let updated = if session.modified.is_finite() {
            kiana_ai::model_catalog::js_date_to_iso_string(session.modified as i64)
        } else {
            "-".to_string()
        };
        output.write_line_stdout(&format!(
            "{}\t{}\t{}\t{}",
            escape_cell(&session.id),
            escape_cell(title),
            updated,
            session.message_count,
        ));
    }
}

fn escape_cell(value: &str) -> String {
    let mut text = String::new();
    for character in value.chars() {
        if character.is_control() {
            text.extend(character.escape_default());
        } else {
            text.push(character);
        }
    }
    text
}

/// `Error: {message}` 并返回退出码 1。
pub(super) fn report_session_error(
    output: &Output,
    error: &kiana_session_core::session_manager::SessionManagerError,
) -> CliExit {
    output.write_line_stderr(&Style::detect().red(&format!("Error: {error}")));
    CliExit::new(1)
}

/// `Error: {message}` 并返回退出码 1（会话列表错误）。
fn report_list_error(
    output: &Output,
    error: &kiana_session_core::session_manager::SessionListError,
) -> CliExit {
    output.write_line_stderr(&Style::detect().red(&format!("Error: {error}")));
    CliExit::new(1)
}

pub(crate) fn resolve_session_dir(
    cli_dir: Option<&str>,
    settings: &SettingsManager,
) -> Option<String> {
    let env_session_dir = std::env::var(ENV_SESSION_DIR)
        .ok()
        .filter(|dir| !dir.is_empty());
    cli_dir
        .filter(|dir| !dir.is_empty())
        .map(|dir| kiana_core::paths::normalize_path(dir, &Default::default()))
        .or_else(|| {
            env_session_dir
                .as_deref()
                .map(kiana_core::config::expand_tilde_path)
        })
        .or_else(|| settings.get_session_dir())
}

/// Resolve the configured session root for commands that scan all projects by default.
pub(crate) fn all_sessions_root(
    agent_dir: &std::path::Path,
    settings: &SettingsManager,
) -> std::path::PathBuf {
    resolve_session_dir(None, settings)
        .filter(|path| !path.is_empty())
        .map_or_else(|| agent_dir.join("sessions"), std::path::PathBuf::from)
}
