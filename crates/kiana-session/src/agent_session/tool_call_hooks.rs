//! 把会话的调用前后处理接到 Agent 工具循环，供直接请求和嵌套工具共用。

use super::*;
use kiana_agent_core::agent_loop::{ToolCallHooks, ToolExecutionScope, ToolHookLease};

pub(super) fn session_tool_hooks(
    bridge: SessionThreadBridge,
    lookup: impl Fn() -> Option<Arc<Core>> + Send + Sync + 'static,
    parent: Option<String>,
) -> ToolCallHooks {
    let lookup = Arc::new(lookup);
    let before_tool_call = {
        let lookup = Arc::clone(&lookup);
        let bridge = bridge.clone();
        let parent = parent.clone();
        Arc::new(move |context, signal: Option<CancellationToken>| {
            let lookup = Arc::clone(&lookup);
            let bridge = bridge.clone();
            let parent = ToolExecutionScope::synthetic_tool_parent().or_else(|| parent.clone());
            let call_signal = signal.clone();
            let lease = ToolHookLease::current();
            Box::pin(async move {
                bridge
                    .dispatch(signal, move || async move {
                        match lookup() {
                            Some(core) => {
                                core.before_tool_call(
                                    context,
                                    parent,
                                    call_signal.as_ref(),
                                    lease.as_ref(),
                                )
                                .await
                            }
                            None => Some(blocked_tool_result(
                                "permission context unavailable: session closed".to_string(),
                            )),
                        }
                    })
                    .await
                    .unwrap_or_else(|error| {
                        Some(blocked_tool_result(format!(
                            "permission context unavailable: {error}"
                        )))
                    })
            }) as kiana_agent_core::types::BoxFuture<'static, _>
        }) as kiana_agent_core::types::BeforeToolCallFn
    };
    let after_tool_call = Arc::new(move |context, signal| {
        let lease = ToolHookLease::current();
        let lookup = Arc::clone(&lookup);
        let bridge = bridge.clone();
        let parent = ToolExecutionScope::synthetic_tool_parent().or_else(|| parent.clone());
        Box::pin(async move {
            bridge
                .dispatch(signal, move || async move {
                    match lookup() {
                        Some(core) => core.after_tool_call(context, parent, lease.as_ref()).await,
                        None => None,
                    }
                })
                .await
                .ok()
                .flatten()
        }) as kiana_agent_core::types::BoxFuture<'static, _>
    }) as kiana_agent_core::types::AfterToolCallFn;
    ToolCallHooks {
        before_tool_call: Some(before_tool_call),
        after_tool_call: Some(after_tool_call),
    }
}
