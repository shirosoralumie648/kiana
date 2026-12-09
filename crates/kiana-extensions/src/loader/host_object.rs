use std::rc::Rc;

use rquickjs::{Ctx, Exception, Function, Object};

use crate::engine::EngineResult;

use super::api_entry::ApiEntry;
use super::api_events::API_ENTRIES;
use super::host_actions::install_actions;
use super::host_events::{install_event_bus, install_handlers};
use super::host_exec::install_exec;
use super::host_providers::{
    install_mcp_registration, install_provider_registration, install_virtual_model_registration,
};
use super::host_registration::{
    install_command_registration, install_flags, install_renderers, install_shortcut_registration,
    install_tool_registration,
};

// ===========================================================================
// `js/api.js` 的宿主对象（每个扩展一个）
// ===========================================================================

pub(super) fn throw_message<T>(ctx: &Ctx<'_>, message: impl Into<String>) -> EngineResult<T> {
    Err(Exception::throw_message(ctx, &message.into()))
}

/// 建一个扩展的宿主对象（`js/api.js` 的 `makeApi(host, path)` 的 `host`）。
///
/// 成员名是 `js/api.js` 的固定契约，按职责分组：
///
/// - `checkActive` / `commit` / `discard`：扩展事务的状态机；
/// - `on` / `off` / `eventsEmit` / `eventsOn` / `eventsOff`：handler 与事件总线；
/// - `register*` / `unregister*` / `getFlag` / `getMcpServers`：注册型 API；
/// - `action`：动作方法；`getAllTools` 走单独分支（每一项要带 JS 函数 `reachesTools`）；
/// - `setModel` / `exec`：返回 `__kiana.promise(...)`，由对应 host kind 异步完成；
/// - `isBound`：`bindCore` 是否已把动作绑定到本 runtime。
pub(super) fn build_host_object<'js>(
    ctx: &Ctx<'js>,
    entry: Rc<ApiEntry>,
    entry_id: u64,
) -> EngineResult<Object<'js>> {
    let host = Object::new(ctx.clone())?;

    install_activity_check(ctx, &host, &entry)?;
    install_handlers(ctx, &host, &entry)?;
    install_tool_registration(ctx, &host, &entry)?;
    install_command_registration(ctx, &host, &entry)?;
    install_shortcut_registration(ctx, &host, &entry)?;
    install_flags(ctx, &host, &entry)?;
    install_renderers(ctx, &host, &entry)?;
    install_provider_registration(ctx, &host, &entry)?;
    install_mcp_registration(ctx, &host, &entry)?;
    install_virtual_model_registration(ctx, &host, &entry)?;
    install_actions(ctx, &host, &entry, entry_id)?;
    install_exec(ctx, &host, &entry)?;
    install_event_bus(ctx, &host, &entry)?;
    install_transaction_methods(ctx, &host, &entry)?;

    API_ENTRIES.with(|entries| {
        entries.borrow_mut().insert(entry_id, Rc::downgrade(&entry));
    });

    Ok(host)
}

fn install_activity_check<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    entry: &Rc<ApiEntry>,
) -> EngineResult<()> {
    {
        let entry = Rc::clone(entry);
        host.set(
            "checkActive",
            Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> EngineResult<()> {
                match entry.check_active() {
                    Ok(()) => Ok(()),
                    Err(message) => throw_message(&ctx, message),
                }
            })?,
        )?;
    }
    Ok(())
}

fn install_transaction_methods<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    entry: &Rc<ApiEntry>,
) -> EngineResult<()> {
    {
        let entry = Rc::clone(entry);
        host.set(
            "commit",
            Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> EngineResult<()> {
                match entry.commit() {
                    Ok(()) => Ok(()),
                    Err(message) => throw_message(&ctx, message),
                }
            })?,
        )?;
    }
    {
        let entry = Rc::clone(entry);
        host.set(
            "discard",
            Function::new(ctx.clone(), move || {
                entry.discard();
            })?,
        )?;
    }
    Ok(())
}
