//! 在会话模型请求出入口挂接模型 span：请求发出建 span，流结束由事件流收尾。

use std::sync::Arc;

use kiana_agent_core::SessionTelemetry;
use kiana_agent_core::types::StreamFn;
use kiana_telemetry::error_class::RetryObserver;

pub(super) fn wrap(inner: StreamFn, telemetry: &Arc<SessionTelemetry>) -> StreamFn {
    let telemetry = Arc::clone(telemetry);
    Arc::new(move |model, context, mut options| {
        let inner = Arc::clone(&inner);
        let telemetry = Arc::clone(&telemetry);
        let retry_telemetry = Arc::clone(&telemetry);
        if let Some(options) = options.as_mut() {
            options.base.on_retry = Some(RetryObserver::new(move |event| {
                retry_telemetry.record_retry_event(&event);
            }));
        }
        Box::pin(async move {
            telemetry
                .begin_api_call(&context, &model.provider, &model.id)
                .await;
            inner(model, context, options).await
        })
    })
}
