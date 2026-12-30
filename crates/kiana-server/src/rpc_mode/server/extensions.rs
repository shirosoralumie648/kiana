//! Projects extension errors and events for RPC clients.

use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

use kiana_ext_api::types::{
    ExtensionCommandContextActions, ExtensionError, ExtensionMode, NewSessionResult,
};
use kiana_ext_api::ui::ExtensionUiContext;
use kiana_extensions::{ExtensionErrorListener, ShutdownHandler};
use kiana_session::agent_session::{
    AgentSessionEvent, AgentSessionEventListener, ExtensionBindings, NavigateTreeOptions,
};
use kiana_session::approval_broker::now_ms;
use serde_json::{Map, Value, json};

use crate::json_event::serialize_event_line;
use crate::rpc_mode::approval::{HEADLESS_WORK_APPROVAL_REASON, serialize_rpc_event_line};
use crate::rpc_mode::publish_session_event;
use crate::rpc_mode::session_events::publish_session_fact;
use crate::rpc_mode::ui::RpcUiContext;
use crate::rpc_mode::wire::write_record;
use crate::rpc_types::RpcExtensionUIRequest;

use super::{AgentSessionFacade, RpcServer, lock};

impl RpcServer {
    /// `rebindSession()`：绑定扩展、重新订阅会话事件。
    #[doc(hidden)]
    pub async fn rebind_session(self: &Arc<Self>) {
        self.close_side().await;
        {
            let _enabled = lock(&self.question_enabled);
            self.question_epoch.fetch_add(1, Ordering::SeqCst);
            for (id, _sender) in lock(&self.question_pending).drain() {
                self.write_legacy(|io| {
                    write_record(io, &json!({"type":"extension_ui_closed", "id":id}))
                });
            }
        }
        self.projection_failed.store(false, Ordering::SeqCst);
        let session = self.host.session();
        *lock(&self.session) = Some(Arc::clone(&session));

        self.bind_extensions_for_rpc(&session).await;

        if let Some(unsubscribe) = lock(&self.unsubscribe).take() {
            unsubscribe();
        }
        if let Some(unsubscribe) = lock(&self.unsubscribe_backpressure).take() {
            unsubscribe();
        }
        let session = self.session();
        let approval_session = Arc::downgrade(&session);
        let listener_server = Arc::downgrade(self);
        let session_id = OnceLock::new();
        let listener: AgentSessionEventListener = Arc::new(move |event: &AgentSessionEvent| {
            let Some(listener_server) = listener_server.upgrade() else {
                return;
            };
            if listener_server.is_v3() {
                if let Some(session) = approval_session.upgrade() {
                    publish_session_event(
                        listener_server.v3.fanout(),
                        session_id.get_or_init(|| session.session_id()),
                        event,
                        now_ms(),
                    );
                }
                if matches!(event, AgentSessionEvent::AgentSettled { .. }) {
                    tokio::task::spawn_local(async move {
                        listener_server.check_shutdown_requested().await
                    });
                }
                return;
            }
            if let AgentSessionEvent::PermissionRequested {
                approval_id: Some(approval_id),
                ..
            } = event
                && !listener_server
                    .interactive_work_approval
                    .load(Ordering::SeqCst)
                && let Some(session) = approval_session.upgrade()
            {
                listener_server.deny_headless_work_approval(session, approval_id.clone());
                return;
            }
            // 投影错误（`toJsonEvent` 的两个 throw）：TS 的异常会冒出 `_emit` 并让 agent
            // run 失败，随后 `handleRunFailure` 合成一条 assistant 失败消息的
            // message_start/message_end/turn_end/agent_end。Rust 的监听器签名
            // （`Fn(&AgentSessionEvent)`）没有错误通道，无法让 agent loop 以“监听器失败”
            // 收场，也无法合成上述事件（spec §2.2.6 的近似）。
            //
            // 可观察行为尽量对齐 TS：畸形事件不写出、不写 stderr；该 run 的后续事件同样
            // 不写出（TS 的 run 已经结束），到真实的 `agent_settled` 恢复——TS 的失败
            // run 也会写出它，且 RPC 的 shutdown 检查依赖它。
            if listener_server.projection_failed.load(Ordering::SeqCst) {
                if matches!(event, AgentSessionEvent::AgentSettled { .. }) {
                    listener_server
                        .projection_failed
                        .store(false, Ordering::SeqCst);
                    if let Ok(line) = serialize_event_line(event) {
                        listener_server.write_legacy(|io| io.write_raw(&line));
                    }
                    let server = Arc::clone(&listener_server);
                    tokio::task::spawn_local(
                        async move { server.check_shutdown_requested().await },
                    );
                }
                return;
            }
            match serialize_rpc_event_line(event) {
                Ok(line) => {
                    listener_server.write_legacy(|io| io.write_raw(&line));
                    if matches!(event, AgentSessionEvent::AgentSettled { .. }) {
                        let server = Arc::clone(&listener_server);
                        tokio::task::spawn_local(
                            async move { server.check_shutdown_requested().await },
                        );
                    }
                }
                Err(_error) => {
                    listener_server
                        .projection_failed
                        .store(true, Ordering::SeqCst);
                }
            }
        });
        // TS 的 `session` 是闭包变量：`bindExtensions` 期间扩展可能触发嵌套 rebind
        // （`session_start` 里调用 newSession），嵌套 rebind 会把变量改写成新会话。
        // 外层恢复执行后必须订阅**最新**会话，而不是本函数开始时捕获的旧会话，
        // 否则事件会来自已被替换的会话（print 模式同样在订阅前重新读取当前会话）。
        let unsubscribe = session.subscribe(listener);
        *lock(&self.unsubscribe) = Some(unsubscribe);
        self.subscribe_backpressure(session.as_ref());
    }

    fn subscribe_backpressure(&self, session: &dyn AgentSessionFacade) {
        // TS 无条件订阅 `session.agent`：每个 agent 事件后等 stdout 写链清空。
        if let Some(agent) = session.agent() {
            let io = Arc::clone(&self.io);
            let listener: kiana_agent_core::AgentListener = Arc::new(move |_event, signal| {
                let io = Arc::clone(&io);
                Box::pin(async move {
                    // The terminal may be joining this turn on interrupt.
                    tokio::select! {
                        biased;
                        () = signal.cancelled() => {}
                        () = io.wait_for_backpressure() => {}
                    }
                })
            });
            let subscription = agent.subscribe(listener);
            *lock(&self.unsubscribe_backpressure) =
                Some(Box::new(move || subscription.unsubscribe()));
        }
    }

    async fn bind_extensions_for_rpc(self: &Arc<Self>, session: &Arc<dyn AgentSessionFacade>) {
        let ui_server = Arc::downgrade(self);
        let ui_context = RpcUiContext::new(
            Arc::new(move |request| {
                ui_server
                    .upgrade()
                    .is_some_and(|server| server.send_extension_ui(request))
            }),
            Arc::clone(&self.pending),
            self.io.structured_permissions().then(|| {
                let server = Arc::downgrade(self);
                Arc::new(move |request: &Value| {
                    server
                        .upgrade()
                        .is_some_and(|server| server.write_legacy(|io| write_record(io, request)))
                }) as Arc<super::super::ui::SendDialog>
            }),
        )
        .with_mcp_recovery_commands(self.io.supports_mcp_recovery_commands());
        let ui_context = if self.io.structured_permissions() {
            ui_context
        } else {
            let server = Arc::downgrade(self);
            let epoch = self.question_epoch.load(Ordering::SeqCst);
            ui_context.with_question_channel(
                Arc::clone(&self.question_enabled),
                Arc::clone(&self.question_pending),
                Arc::clone(&self.question_generation),
                Arc::new(move |generation, request: &Value| {
                    server.upgrade().is_some_and(|server| {
                        let enabled = lock(&server.question_enabled);
                        *enabled
                            && server.question_generation.load(Ordering::SeqCst) == generation
                            && server.question_epoch.load(Ordering::SeqCst) == epoch
                            && server.write_legacy(|io| write_record(io, request))
                    })
                }),
            )
        };
        if self.io.structured_permissions() {
            self.interactive_work_approval.store(true, Ordering::SeqCst);
            session
                .agent_session()
                .bind_worker_terminal(Arc::new(ui_context.worker()));
        }
        let ui_context: Arc<dyn ExtensionUiContext> = Arc::new(ui_context);
        let shutdown_server = Arc::downgrade(self);
        let error_server = Arc::downgrade(self);
        let shutdown_handler: ShutdownHandler = Arc::new(move || {
            if let Some(server) = shutdown_server.upgrade() {
                server.shutdown_requested.store(true, Ordering::SeqCst);
            }
        });
        let on_error: ExtensionErrorListener = Arc::new(move |error: ExtensionError| {
            if let Some(server) = error_server.upgrade()
                && !server.write_legacy(|io| write_record(io, &extension_error_value(&error)))
            {
                server.publish_attention(json!({
                    "kind": "extension_error", "extension_path": error.extension_path,
                    "event": error.event, "message": error.error,
                }));
            }
        });
        let actions = self.command_context_actions();
        session
            .bind_extensions(ExtensionBindings {
                ui_context: Some(ui_context),
                mode: Some(ExtensionMode::Rpc),
                command_context_actions: Some(actions),
                abort_handler: None,
                shutdown_handler: Some(shutdown_handler),
                on_error: Some(on_error),
            })
            .await;
    }

    fn send_extension_ui(&self, request: &RpcExtensionUIRequest) -> bool {
        if self.write_legacy(|io| write_record(io, request)) {
            return true;
        }
        // V3 clients receive the notice. They cannot reply using the legacy dialog protocol.
        self.publish_attention(json!({
            "kind": "extension_ui", "request_id": request.id, "method": request.method.as_str(),
            "title": request.title, "message": request.message, "level": request.notify_type,
        }));
        false
    }

    fn publish_attention(&self, payload: Value) {
        publish_session_fact(
            self.v3.fanout(),
            &self.session().session_id(),
            "attention",
            payload,
            now_ms(),
        );
    }

    pub(super) fn deny_headless_work_approval(
        self: &Arc<Self>,
        session: Arc<dyn AgentSessionFacade>,
        approval_id: String,
    ) {
        if !lock(&self.headless_work_approvals).insert(approval_id.clone()) {
            return;
        }
        let server = Arc::clone(self);
        tokio::task::spawn_local(async move {
            let _guard = server.work_approval_decision.lock().await;
            let pending = session.pending_approvals(false).await;
            if pending
                .iter()
                .any(|view| view.record.approval_id == approval_id)
                && session
                    .deny_work(
                        &approval_id,
                        Some(HEADLESS_WORK_APPROVAL_REASON.to_string()),
                    )
                    .await
                    .is_err()
            {
                session.release_denied_work_approval(&approval_id);
            }
            lock(&server.headless_work_approvals).remove(&approval_id);
        });
    }

    /// 扩展命令上下文的 6 个动作（options 原样转发给 host / session）。
    ///
    /// TS 的这些动作是普通 async 闭包：`runtimeHost.newSession()` 等 reject 时异常会抛回
    /// 等待中的扩展（扩展可以 `catch`），且不写 stderr。Rust 的冻结签名
    /// [`ExtensionCommandContextActions`] 把结果固定成 [`NewSessionResult`]
    /// （只有 `cancelled`）或 `()`，没有错误通道；这里按“取消”收场并且**不写 stderr**
    /// （与 TS 的可观察 stdout/stderr 一致）。扩展无法区分取消与错误属冻结类型的限制。
    fn command_context_actions(self: &Arc<Self>) -> ExtensionCommandContextActions {
        let idle = Arc::downgrade(self);
        let new = Arc::downgrade(&self.host);
        let fork = Arc::downgrade(&self.host);
        let navigate = Arc::downgrade(self);
        let switch = Arc::downgrade(&self.host);
        let reload = Arc::downgrade(self);
        ExtensionCommandContextActions {
            wait_for_idle: Arc::new(move || {
                let session = idle.upgrade().map(|server| server.session());
                Box::pin(async move {
                    if let Some(session) = session {
                        session.wait_for_idle().await;
                    }
                })
            }),
            new_session: Arc::new(move |options| {
                let host = new.upgrade();
                Box::pin(async move {
                    let Some(host) = host else {
                        return NewSessionResult { cancelled: true };
                    };
                    let result = host.new_session(options).await;
                    NewSessionResult {
                        cancelled: result.map_or(true, |value| value.cancelled),
                    }
                })
            }),
            fork: Arc::new(move |entry_id, options| {
                let host = fork.upgrade();
                Box::pin(async move {
                    let Some(host) = host else {
                        return NewSessionResult { cancelled: true };
                    };
                    let result = host.fork(entry_id, options).await;
                    NewSessionResult {
                        cancelled: result.map_or(true, |value| value.cancelled),
                    }
                })
            }),
            navigate_tree: Arc::new(move |target_id, options| {
                let session = navigate.upgrade().map(|server| server.session());
                Box::pin(async move {
                    let Some(session) = session else {
                        return NewSessionResult { cancelled: true };
                    };
                    let options = options.unwrap_or_default();
                    let result = session
                        .navigate_tree(
                            target_id,
                            NavigateTreeOptions {
                                summarize: options.summarize,
                                custom_instructions: options.custom_instructions,
                                replace_instructions: options.replace_instructions,
                                label: options.label,
                            },
                        )
                        .await;
                    NewSessionResult {
                        cancelled: result.map_or(true, |value| value.cancelled),
                    }
                })
            }),
            switch_session: Arc::new(move |session_path, options| {
                let host = switch.upgrade();
                Box::pin(async move {
                    let Some(host) = host else {
                        return NewSessionResult { cancelled: true };
                    };
                    let result = host.switch_session(session_path, options).await;
                    NewSessionResult {
                        cancelled: result.map_or(true, |value| value.cancelled),
                    }
                })
            }),
            reload: Arc::new(move || {
                let session = reload.upgrade().map(|server| server.session());
                Box::pin(async move {
                    if let Some(session) = session {
                        let _ = session.reload().await;
                    }
                })
            }),
        }
    }
}

/// `extension_error` 记录（键序 `type`、`extensionPath`、`event`、`error`；无 `stack`）。
fn extension_error_value(error: &ExtensionError) -> Value {
    let mut value = Map::new();
    value.insert(
        "type".to_string(),
        Value::String("extension_error".to_string()),
    );
    value.insert(
        "extensionPath".to_string(),
        Value::String(error.extension_path.clone()),
    );
    value.insert("event".to_string(), Value::String(error.event.clone()));
    value.insert("error".to_string(), Value::String(error.error.clone()));
    Value::Object(value)
}
