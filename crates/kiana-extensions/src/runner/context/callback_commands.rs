use super::*;

pub(super) fn process_callback_command(
    apply: &crate::engine::HostCallback,
    release: &crate::engine::HostCallback,
    command: CallbackCommand,
) {
    match command {
        CallbackCommand::Invoke {
            callback_id,
            args,
            call_id,
            ctx_handle,
            record_error,
            reply,
        } => {
            // 先登记等待者，再调用 JS：`applyCallback` 在回调同步抛出（或返回
            // 已决 Promise）时会**同步**调用 `__kiana_ctx_callback_done`，之后
            // 再登记就永远等不到结果。
            if let Some(reply) = reply {
                lock(&CALLBACK_WAITERS).insert(call_id, reply);
            }
            let sent = apply.invoke(vec![
                HostValue::Number(callback_id as f64),
                HostValue::Json(args),
                HostValue::Number(call_id as f64),
                HostValue::Number(ctx_handle as f64),
                HostValue::Bool(record_error),
            ]);
            if !sent && let Some(reply) = lock(&CALLBACK_WAITERS).remove(&call_id) {
                let _ = reply.send(Err("extension runtime is shut down".to_owned()));
            }
        }
        CallbackCommand::Release { callback_id } => {
            release.invoke(vec![HostValue::Number(callback_id as f64)]);
        }
    }
}
