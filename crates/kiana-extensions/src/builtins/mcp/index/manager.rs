//! 运行 `/mcp` 管理器与后台操作。
//! 处理项目服务器审批、菜单动作和状态刷新。

use std::rc::Rc;
#[cfg(feature = "tui")]
use std::sync::Arc;

use futures::future::join_all;
use kiana_config::{McpGovernance, McpGovernancePaths};
#[cfg(feature = "tui")]
use kiana_ext_api::LocalBoxFuture;
#[cfg(feature = "tui")]
use kiana_ext_api::types::ExtensionCommandContextApi;
use kiana_ext_api::types::ExtensionContextApi;
#[cfg(feature = "tui")]
use kiana_tui::components::select_list::SelectItem;

#[cfg(feature = "tui")]
use crate::builtins::mcp::approval::{APPROVAL_OPTIONS, ProjectApprovalChoice, approval_choice};
use crate::builtins::mcp::approval::{
    ApprovalPrompt, ProjectApprovalStatus, run_project_approvals,
};
#[cfg(feature = "tui")]
use crate::builtins::mcp::ui::{McpManagerView, McpMenu, McpMenuBuilder, McpUi, show_mcp_manager};
use crate::builtins::mcp::write_stderr_line;

use super::connection::start_connection;
#[cfg(feature = "tui")]
use super::login_ui::sign_in_with_ui;
#[cfg(feature = "tui")]
use super::lookup_local;
#[cfg(feature = "tui")]
use super::manager_menu::{choose_exposure, server_menu, servers_menu, show_tools};
#[cfg(feature = "tui")]
use super::server_actions::{reconnect, set_enabled, sign_out};
use super::state_helpers::{emit_change, track};
#[cfg(feature = "tui")]
use super::state_helpers::{find_server, menu_subscribe};
use super::tool_registration::ensure_discovery_active;
use super::{LocalOnly, McpExtensionOptions, SharedState, lock};

/// 在后台运行管理器动作，完成后更新消息并重建菜单。TS: `runInBackground`。
///
/// 在操作被轮询之前捕获 `attempt` 与 `session`；完成时若会话已取消、服务器已消失或
/// attempt 已变化，就丢弃结果。写入 `server.message` 后重新激活 discovery 并重绘。
#[cfg(feature = "tui")]
fn run_in_background(
    local: Rc<LocalOnly>,
    state: SharedState,
    ctx: Arc<dyn ExtensionCommandContextApi>,
    name: String,
    operation: LocalBoxFuture<'static, Option<String>>,
) {
    let (attempt, session) = {
        let guard = lock(&state);
        (
            guard
                .servers
                .iter()
                .find(|server| server.entry.name == name)
                .and_then(|server| server.attempt),
            guard.session.clone(),
        )
    };
    let local_for_task = Rc::clone(&local);
    let state_for_task = Arc::clone(&state);
    let ctx_for_task = Arc::clone(&ctx);
    let work: LocalBoxFuture<'static, ()> = Box::pin(async move {
        let message = operation.await;
        if session.is_cancelled() {
            return;
        }
        {
            let mut guard = lock(&state_for_task);
            let Some(server) = guard
                .servers
                .iter_mut()
                .find(|server| server.entry.name == name)
            else {
                return;
            };
            if server.attempt != attempt {
                return;
            }
            server.message = message;
        }
        ensure_discovery_active(&local_for_task, &state_for_task, ctx_for_task.as_ref());
        emit_change(&local_for_task);
    });
    drop(track(&local, work));
}

#[cfg(feature = "tui")]
struct ManagerApprovalPrompt<'a> {
    ui: &'a McpManagerView,
    ctx: &'a dyn ExtensionContextApi,
}

#[cfg(feature = "tui")]
impl ApprovalPrompt for ManagerApprovalPrompt<'_> {
    fn has_ui(&self) -> bool {
        self.ctx.has_ui()
    }

    fn ask(&mut self, server: &str) -> LocalBoxFuture<'_, ProjectApprovalChoice> {
        let title = format!("Allow project MCP server \"{server}\" to connect?");
        let ui = self.ui;
        Box::pin(async move {
            let menu = Rc::new(move || McpMenu {
                title: title.clone(),
                items: APPROVAL_OPTIONS
                    .iter()
                    .map(|(label, _)| SelectItem::with_label(*label, *label))
                    .collect(),
                confirm_label: "select".to_string(),
                cancel_label: "back".to_string(),
                ..McpMenu::default()
            });
            let selected = ui.menu(menu, None).await;
            approval_choice(selected.as_deref())
        })
    }
}

/// Apply persisted decisions to the pending servers, and start connections for newly approved entries.
pub(super) async fn approve_project_servers(
    local: &Rc<LocalOnly>,
    state: &SharedState,
    options: &McpExtensionOptions,
    ctx: &dyn ExtensionContextApi,
    prompt: &mut dyn ApprovalPrompt,
    selected: Option<&str>,
) -> Result<(), String> {
    let (session, candidates) = {
        let guard = lock(state);
        let candidates: Vec<_> = guard
            .servers
            .iter()
            .filter(|server| {
                server.project_approval == Some(ProjectApprovalStatus::Pending)
                    && selected.is_none_or(|name| server.entry.name == name)
            })
            .map(|server| server.entry.clone())
            .collect();
        (guard.session.clone(), candidates)
    };
    if session.is_cancelled() || candidates.is_empty() {
        return Ok(());
    }
    let cwd = ctx.cwd();
    let paths = McpGovernancePaths::default();
    let mut governance = McpGovernance::load_with_paths(cwd, &paths)
        .map_err(|error| format!("Could not load MCP governance: {error}"))?;
    let result = tokio::select! {
        biased;
        () = session.cancelled() => return Ok(()),
        result = run_project_approvals(prompt, cwd, &paths, &mut governance, &candidates, write_stderr_line) => result,
    };

    let mut newly_available = Vec::new();
    {
        let mut guard = lock(state);
        if session.is_cancelled() {
            return Ok(());
        }
        for server in &mut guard.servers {
            if server.project_approval == Some(ProjectApprovalStatus::Pending) {
                server.project_approval = Some(ProjectApprovalStatus::from_governance(
                    &server.entry,
                    Some(&governance),
                ));
                if server.is_available() {
                    newly_available.push(server.entry.name.clone());
                }
            }
        }
    }
    ensure_discovery_active(local, state, ctx);
    emit_change(local);
    let starts: Vec<_> = newly_available
        .into_iter()
        .map(|name| start_connection(local, state, options, name, None))
        .collect();
    if !starts.is_empty() {
        drop(track(
            local,
            Box::pin(async move {
                join_all(starts).await;
            }),
        ));
    }
    result
}

/// 管理器的动作。TS: `runAction`。`Err` 是管理器该上报并关闭的错误（TS 的 reject 路径）。
///
/// `signin`/`exposure` 的结果成为 `server.message`；`reconnect` 与启用/禁用交给
/// `run_in_background`（`reconnect` 的错误只反映在连接状态里，启用/禁用则把保存失败消息
/// 写回 message）；`signout` 的存储错误用 `?` 返回；`tools` 只展示子菜单。动作完成后
/// （会话未取消时）更新 message、激活 discovery 并重绘。
#[cfg(feature = "tui")]
async fn run_action(
    ui: &McpManagerView,
    ctx: &Arc<dyn ExtensionCommandContextApi>,
    local: &Rc<LocalOnly>,
    state: &SharedState,
    options: &Arc<McpExtensionOptions>,
    name: &str,
    action: &str,
) -> Result<(), String> {
    let session = lock(state).session.clone();
    let mut message: Option<String> = None;
    match action {
        "approve" => {
            let mut prompt = ManagerApprovalPrompt {
                ui,
                ctx: ctx.as_ref(),
            };
            message = approve_project_servers(
                local,
                state,
                options,
                ctx.as_ref(),
                &mut prompt,
                Some(name),
            )
            .await
            .err();
        }
        "signin" => {
            message = sign_in_with_ui(local, state, options, ui, name).await;
        }
        "reconnect" => {
            let local_for_task = Rc::clone(local);
            let state_for_task = Arc::clone(state);
            let name_for_task = name.to_string();
            let operation: LocalBoxFuture<'static, Option<String>> = Box::pin(async move {
                let _ = reconnect(&local_for_task, &state_for_task, &name_for_task).await;
                None
            });
            run_in_background(
                Rc::clone(local),
                Arc::clone(state),
                Arc::clone(ctx),
                name.to_string(),
                operation,
            );
        }
        "signout" => {
            // TS 的 `await signOut(server)`：存储错误让 runAction reject，管理器上报后关闭。
            sign_out(state, name).await?;
        }
        "tools" => {
            show_tools(ui, state, name).await;
        }
        "exposure" => {
            message = choose_exposure(ui, local, state, options, name).await;
        }
        "enable" | "disable" | "enable-project" | "disable-project" => {
            let enable = action.starts_with("enable");
            let in_project = action.ends_with("-project");
            // 与 TS 的 `operation()` 一样先执行同步前缀，再交给后台完成：
            // `runInBackground` 捕获的 attempt 与下面的 `ensureDiscoveryActive` 都看到改动后的状态。
            let operation = set_enabled(
                Rc::clone(local),
                Arc::clone(state),
                Arc::clone(options),
                name.to_string(),
                enable,
                in_project,
            );
            run_in_background(
                Rc::clone(local),
                Arc::clone(state),
                Arc::clone(ctx),
                name.to_string(),
                operation,
            );
        }
        _ => {}
    }
    // 会话期间结束（例如登录中），ctx 已过期。
    if session.is_cancelled() {
        return Ok(());
    }
    if let Some(server) = lock(state)
        .servers
        .iter_mut()
        .find(|server| server.entry.name == name)
    {
        server.message = message;
    }
    ensure_discovery_active(local, state, ctx.as_ref());
    emit_change(local);
    Ok(())
}

/// 管理器主循环。TS: `manage`。
///
/// 外层循环是服务器列表，内层循环是该服务器的动作菜单；内层在用户取消、服务器从配置中
/// 消失或 `run_action` 返回错误时结束。错误经 `?` 传出 `manage_loop`，由
/// `show_mcp_manager` 捕获并以 `NotifyKind::Error` 通知用户后结束视图。
#[cfg(feature = "tui")]
async fn manage_loop(
    ui: &McpManagerView,
    ctx: Arc<dyn ExtensionCommandContextApi>,
    local: Rc<LocalOnly>,
    state: SharedState,
    options: Arc<McpExtensionOptions>,
) -> Result<(), String> {
    loop {
        let builder: McpMenuBuilder = {
            let state = Arc::clone(&state);
            Rc::new(move || servers_menu(&state))
        };
        let name = ui
            .menu(builder, Some(menu_subscribe(Rc::clone(&local))))
            .await;
        let Some(name) = name else {
            return Ok(());
        };
        loop {
            let builder: McpMenuBuilder = {
                let state = Arc::clone(&state);
                let name = name.clone();
                Rc::new(move || server_menu(&state, &name))
            };
            let action = ui
                .menu(builder, Some(menu_subscribe(Rc::clone(&local))))
                .await;
            let Some(action) = action else {
                break;
            };
            if find_server(&state, &name).is_none() {
                break;
            }
            run_action(ui, &ctx, &local, &state, &options, &name, &action).await?;
        }
    }
}

/// 打开 `/mcp` 管理器。TS: `showMcpManager(ctx, ui => manage(ui, ctx))`。
#[cfg(feature = "tui")]
pub(super) async fn show_manager(
    ctx: Arc<dyn ExtensionCommandContextApi>,
    local: &Rc<LocalOnly>,
    state: &SharedState,
    options: &Arc<McpExtensionOptions>,
) {
    let token = local.token;
    let state_manage = Arc::clone(state);
    let options_manage = Arc::clone(options);
    let ctx_manage = Arc::clone(&ctx);
    let manage = move |ui: McpManagerView| {
        let state = Arc::clone(&state_manage);
        let options = Arc::clone(&options_manage);
        let ctx = Arc::clone(&ctx_manage);
        async move {
            let Some(local) = lookup_local(token) else {
                return Ok(());
            };
            manage_loop(&ui, ctx, local, state, options).await
        }
    };
    show_mcp_manager(ctx, manage).await;
}
