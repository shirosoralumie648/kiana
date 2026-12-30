//! 把工具权限回调绑定到活动会话。会话已释放时返回不可用结果，避免回调延长会话寿命。

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::{Core, lookup_core};

const NO_ACTIVE_SESSION: &str =
    "permission context unavailable: tools cannot execute outside an active session";

pub(in crate::agent_session) fn bind(core: &Arc<Core>) {
    // 扩展直接执行工具（`ctx.tools[i].execute` / `create*Tool().execute`）绕过
    // `before_tool_call`。会话销毁时注销 id，旧引擎的权限闭包随即拒绝工具执行。
    let permission_core_id = core.registry_id.load(Ordering::SeqCst) as usize;
    let permission_core = Arc::downgrade(core);
    kiana_extensions::runner::set_tool_permission_check(Some(Rc::new(move |name, args, cwd| {
        let permission_core = permission_core.clone();
        Box::pin(async move {
            let Some(core) = lookup_core(permission_core_id)
                .filter(|core| Arc::as_ptr(core) == permission_core.as_ptr())
            else {
                return Some(NO_ACTIVE_SESSION.to_owned());
            };
            core.tool_permission_refusal(name, args, cwd).await
        })
    })));
}
