//! 会话被另一个窗口占用时的中文选择器与打开方式。
//!
//! 同一个会话文件同一时刻只有一个写者。第二个窗口打开时先说明占用情况，再让用户
//! 选择接手、另开一份、继续只看或取消；非交互终端不猜测，直接给出明确的中文提示。

use super::session_selection::report_session_error;
use crate::cli::setup::{CliExit, CliResult, Output, Style};
use crate::cli::startup_ui::{StartupSelectorOption, show_startup_selector};
use kiana_config::settings::SettingsManager;
use kiana_session_core::session_manager::{
    SessionListError, SessionManager, SessionManagerError, SessionSelection,
};
use kiana_session_core::session_writer_lease::{SessionLeaseOwner, is_busy_with_owner};
use std::io::IsTerminal;
use std::path::Path;

/// 用户在占用提示里做出的选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HandoffChoice {
    Takeover,
    ForkCopy,
    ReadOnly,
    Cancel,
}

/// 把持有者描述成一句不暴露文件路径的中文提示。
pub(super) fn owner_notice(owner: Option<&SessionLeaseOwner>) -> String {
    match owner {
        Some(owner) if owner.pid != 0 => {
            format!("这个会话正在另一个窗口使用（进程 {}）。", owner.pid)
        }
        _ => "这个会话正在另一个窗口使用。".to_string(),
    }
}

fn interactive(output: &Output) -> bool {
    !output.is_capture() && std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

fn print_error(output: &Output, message: &str) -> CliExit {
    output.write_line_stderr(&Style::detect().red(message));
    CliExit::new(1)
}

fn sanitize_title(title: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        return "未命名对话".to_string();
    }
    title
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect::<String>()
}

/// 展示“正在另一个窗口使用”的选择器；非交互终端返回明确的中文错误。
pub(super) async fn choose_handoff(
    settings_manager: &SettingsManager,
    owner: Option<&SessionLeaseOwner>,
    output: &Output,
) -> CliResult<HandoffChoice> {
    let notice = owner_notice(owner);
    if !interactive(output) {
        output.write_line_stderr(&Style::detect().red(&format!(
            "{notice}当前不是交互终端，无法选择接手、另开一份或只看。请在交互终端里打开，或关闭原窗口后重试。"
        )));
        return Err(CliExit::new(1));
    }
    let title = format!("{notice}请选择接下来的操作：");
    let selected = show_startup_selector(
        settings_manager,
        &title,
        vec![
            StartupSelectorOption {
                label: "在这里接手".to_string(),
                value: HandoffChoice::Takeover,
            },
            StartupSelectorOption {
                label: "从这里另开一份".to_string(),
                value: HandoffChoice::ForkCopy,
            },
            StartupSelectorOption {
                label: "继续只看".to_string(),
                value: HandoffChoice::ReadOnly,
            },
            StartupSelectorOption {
                label: "取消".to_string(),
                value: HandoffChoice::Cancel,
            },
        ],
    )
    .await;
    Ok(selected.unwrap_or(HandoffChoice::Cancel))
}

fn mark_startup_takeover(
    mut manager: SessionManager,
) -> Result<SessionManager, SessionManagerError> {
    manager.request_startup_bound_takeover()?;
    Ok(manager)
}

fn prepare_path_takeover(
    path: &str,
    session_dir: Option<&str>,
) -> Result<SessionManager, SessionManagerError> {
    SessionManager::open_read_only(path, session_dir, None).and_then(mark_startup_takeover)
}

fn prepare_selected_takeover(
    selected: &SessionSelection,
    session_dir: Option<&str>,
) -> Result<SessionManager, SessionManagerError> {
    SessionManager::open_selected(selected, session_dir, true).and_then(mark_startup_takeover)
}

/// Complete a startup choice only after the session has resolved its model.
pub(super) async fn finish_startup_takeover(
    session: &kiana_session::agent_session::AgentSession,
    requested: bool,
) -> Result<(), kiana_session::agent_session_runtime::AgentSessionRuntimeError> {
    if requested {
        session
            .upgrade_to_writer_checked(
                kiana_session_core::session_writer_lease::DEFAULT_TAKEOVER_TIMEOUT,
            )
            .await
            .map_err(|error| {
                kiana_session::agent_session_runtime::AgentSessionRuntimeError::Other(
                    error.to_string(),
                )
            })?;
    }
    Ok(())
}

/// 已确认会话被占用后，按用户选择打开它。
pub(super) async fn open_busy_with_handoff(
    path: &str,
    cwd: &str,
    session_dir: Option<&str>,
    settings_manager: &SettingsManager,
    output: &Output,
) -> CliResult<SessionManager> {
    let owner = is_busy_with_owner(Path::new(path));
    let choice = choose_handoff(settings_manager, owner.as_ref(), output).await?;
    match choice {
        HandoffChoice::Takeover => prepare_path_takeover(path, session_dir)
            .map_err(|error| report_session_error(output, &error)),
        HandoffChoice::ForkCopy => SessionManager::fork_from(path, cwd, session_dir, None)
            .map_err(|error| report_session_error(output, &error)),
        HandoffChoice::ReadOnly => SessionManager::open_read_only(path, session_dir, None)
            .map_err(|error| report_session_error(output, &error)),
        HandoffChoice::Cancel => {
            output.write_line_stdout(&Style::detect().dim("已取消。"));
            Err(CliExit::new(0))
        }
    }
}

/// 打开指定会话；若被另一个窗口占用则进入中文选择器。
pub(super) async fn open_path_with_handoff(
    path: &str,
    cwd: &str,
    session_dir: Option<&str>,
    settings_manager: &SettingsManager,
    output: &Output,
) -> CliResult<SessionManager> {
    match SessionManager::open(path, session_dir, None) {
        Ok(manager) => {
            if is_busy_with_owner(Path::new(path)).is_some() {
                open_busy_with_handoff(path, cwd, session_dir, settings_manager, output).await
            } else {
                Ok(manager)
            }
        }
        Err(error) if error.is_session_busy() => {
            open_busy_with_handoff(path, cwd, session_dir, settings_manager, output).await
        }
        Err(error) => Err(report_session_error(output, &error)),
    }
}

/// `--continue`：最近的对话被占用时先说明，再让用户选择打开它还是上一个对话。
pub(super) async fn continue_with_handoff(
    cwd: &str,
    session_dir: Option<&str>,
    settings_manager: &SettingsManager,
    output: &Output,
) -> CliResult<SessionManager> {
    let sessions = SessionManager::list_selected(cwd, session_dir, None, None)
        .await
        .map_err(|error| report_list_error(output, &error))?;
    let Some(recent) = sessions.first() else {
        return SessionManager::create(cwd, session_dir, None)
            .map_err(|error| report_session_error(output, &error));
    };
    if is_busy_with_owner(Path::new(&recent.path)).is_some() {
        return choose_continue_session(
            recent,
            sessions.get(1),
            cwd,
            session_dir,
            settings_manager,
            output,
        )
        .await;
    }
    match SessionManager::open_selected(recent, session_dir, false) {
        Ok(manager) => Ok(manager),
        Err(error) if error.is_session_busy() => {
            choose_continue_session(
                recent,
                sessions.get(1),
                cwd,
                session_dir,
                settings_manager,
                output,
            )
            .await
        }
        Err(error) => Err(report_session_error(output, &error)),
    }
}

async fn choose_continue_session(
    recent: &SessionSelection,
    previous: Option<&SessionSelection>,
    cwd: &str,
    session_dir: Option<&str>,
    settings_manager: &SettingsManager,
    output: &Output,
) -> CliResult<SessionManager> {
    let owner = is_busy_with_owner(Path::new(&recent.path));
    let title = recent
        .name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(recent.first_message.as_str());
    let title = sanitize_title(title);
    let owner_text = match owner.as_ref() {
        Some(owner) if owner.pid != 0 => format!("（进程 {}）", owner.pid),
        _ => String::new(),
    };
    if !interactive(output) {
        output.write_line_stderr(&Style::detect().red(&format!(
            "最近的对话「{title}」正在另一个窗口使用{owner_text}。当前不是交互终端，无法选择只看打开或切换到上一个对话。请在交互终端里打开，或关闭原窗口后重试。"
        )));
        return Err(CliExit::new(1));
    }
    let mut options = vec![StartupSelectorOption {
        label: "打开这个对话（只看）".to_string(),
        value: "recent",
    }];
    if previous.is_some() {
        options.push(StartupSelectorOption {
            label: "打开上一个对话".to_string(),
            value: "previous",
        });
    }
    options.push(StartupSelectorOption {
        label: "取消".to_string(),
        value: "cancel",
    });
    let prompt = format!("最近的对话「{title}」正在另一个窗口使用{owner_text}。要打开哪一个？");
    let selected = show_startup_selector(settings_manager, &prompt, options)
        .await
        .unwrap_or("cancel");
    match selected {
        "recent" => SessionManager::open_selected(recent, session_dir, true)
            .map_err(|error| report_session_error(output, &error)),
        "previous" => match previous {
            Some(previous) => {
                open_selected_with_handoff(previous, cwd, session_dir, settings_manager, output)
                    .await
            }
            None => Err(print_error(output, "没有上一个对话可以打开。")),
        },
        _ => {
            output.write_line_stdout(&Style::detect().dim("已取消。"));
            Err(CliExit::new(0))
        }
    }
}

/// 打开列表中选定的会话，所有占用分支都保留同一份身份快照。
pub(super) async fn open_selected_with_handoff(
    selected: &SessionSelection,
    cwd: &str,
    session_dir: Option<&str>,
    settings_manager: &SettingsManager,
    output: &Output,
) -> CliResult<SessionManager> {
    match SessionManager::open_selected(selected, session_dir, false) {
        Ok(manager) => Ok(manager),
        Err(error) if error.is_session_busy() => {
            let owner = is_busy_with_owner(Path::new(&selected.path));
            match choose_handoff(settings_manager, owner.as_ref(), output).await? {
                HandoffChoice::Takeover => prepare_selected_takeover(selected, session_dir)
                    .map_err(|error| report_session_error(output, &error)),
                HandoffChoice::ReadOnly => {
                    SessionManager::open_selected(selected, session_dir, true)
                        .map_err(|error| report_session_error(output, &error))
                }
                HandoffChoice::ForkCopy => {
                    SessionManager::fork_selected(selected, cwd, session_dir)
                        .map_err(|error| report_session_error(output, &error))
                }
                HandoffChoice::Cancel => {
                    output.write_line_stdout(&Style::detect().dim("已取消。"));
                    Err(CliExit::new(0))
                }
            }
        }
        Err(error) => Err(report_session_error(output, &error)),
    }
}

fn report_list_error(output: &Output, error: &SessionListError) -> CliExit {
    output.write_line_stderr(&Style::detect().red(&format!("Error: {error}")));
    CliExit::new(1)
}

#[cfg(test)]
#[path = "session_handoff_tests.rs"]
mod tests;
