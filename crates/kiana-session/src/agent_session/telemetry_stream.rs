//! 在会话模型请求出入口挂接模型 span：请求发出建 span，流结束由事件流收尾。

use std::sync::Arc;

use kiana_agent_core::SessionTelemetry;
use kiana_agent_core::types::StreamFn;

pub(super) fn wrap(inner: StreamFn, telemetry: &Arc<SessionTelemetry>) -> StreamFn {
    let telemetry = Arc::clone(telemetry);
    Arc::new(move |model, context, options| {
        let inner = Arc::clone(&inner);
        let telemetry = Arc::clone(&telemetry);
        Box::pin(async move {
            telemetry
                .begin_api_call(&context, &model.provider, &model.id)
                .await;
            inner(model, context, options).await
        })
    })
}
