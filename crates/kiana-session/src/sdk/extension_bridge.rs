//! 向 SDK 暴露扩展运行时的请求与响应回调，把同步和异步负载处理接入同一宿主。

use std::sync::{Arc, Mutex};

use kiana_agent_core::types::TransformContextFn;
use kiana_ai::models::TransformHeadersFn;
use kiana_ai::types::{OnPayloadAsyncFn, OnPayloadFn, OnProviderStreamEventFn, OnResponseFn};
use kiana_ext_api::events::{
    AfterProviderResponseEvent, AfterProviderResponseEventType, ExtensionEvent,
    ProviderStreamEvent, ProviderStreamEventType,
};
use kiana_extensions::runner::ExtensionRunner;

mod quota;
use super::lock;
use crate::agent_session::SessionThreadBridge;

#[derive(Clone)]
pub(super) struct SdkExtensionBridge {
    runner: Arc<Mutex<Option<Arc<ExtensionRunner>>>>,
    pub(super) thread: SessionThreadBridge,
}

impl SdkExtensionBridge {
    pub(super) fn new(runner: Arc<Mutex<Option<Arc<ExtensionRunner>>>>) -> Self {
        Self {
            runner,
            thread: SessionThreadBridge::bind(),
        }
    }

    pub(super) fn runner(&self) -> Option<Arc<ExtensionRunner>> {
        lock(&self.runner).clone()
    }

    pub(super) fn on_payload(&self) -> OnPayloadAsyncFn {
        let bridge = self.clone();
        Arc::new(move |payload, _model| {
            let bridge = bridge.clone();
            Box::pin(async move {
                let runner = bridge.runner()?;
                bridge
                    .thread
                    .dispatch(None, move || async move {
                        if runner.has_handlers("before_provider_request") {
                            runner.emit_before_provider_request(payload).await.ok()
                        } else {
                            None
                        }
                    })
                    .await
                    .ok()
                    .flatten()
            })
        })
    }

    // Extension providers expose a synchronous callback. Native adapters use on_payload instead.
    pub(super) fn on_payload_sync(&self) -> OnPayloadFn {
        let bridge = self.clone();
        Arc::new(move |payload, _model| {
            let runner = bridge.runner()?;
            bridge
                .thread
                .run_blocking(move || async move {
                    if runner.has_handlers("before_provider_request") {
                        runner.emit_before_provider_request(payload).await.ok()
                    } else {
                        None
                    }
                })
                .ok()
                .flatten()
        })
    }

    pub(super) fn on_response(&self) -> OnResponseFn {
        let bridge = self.clone();
        Arc::new(move |response, model| {
            if let Some(runner) = bridge.runner() {
                let notices = quota::labels(&model.provider, &response);
                let _ = bridge.thread.spawn(move || async move {
                    if !notices.is_empty() {
                        let message = format!(
                            "Kiana 云端额度已用到 {}。可用 /model 切换自有渠道。",
                            notices.join("、")
                        );
                        runner
                            .get_ui_context()
                            .notify(&message, Some(kiana_ext_api::ui::NotifyKind::Warning));
                    }
                    if runner.has_handlers("after_provider_response") {
                        let event =
                            ExtensionEvent::AfterProviderResponse(AfterProviderResponseEvent {
                                event_type: AfterProviderResponseEventType::AfterProviderResponse,
                                status: response.status,
                                headers: response.headers,
                            });
                        let _ = runner.emit(event).await;
                    }
                });
            }
        })
    }

    pub(super) fn on_provider_stream_event(&self) -> OnProviderStreamEventFn {
        let bridge = self.clone();
        Arc::new(move |data, model| {
            if let Some(runner) = bridge.runner() {
                let event = ExtensionEvent::ProviderStreamEvent(ProviderStreamEvent {
                    event_type: ProviderStreamEventType::ProviderStreamEvent,
                    provider: model.provider.clone(),
                    api: model.api.clone(),
                    model: model.id.clone(),
                    data,
                });
                let _ = bridge.thread.spawn(move || async move {
                    if runner.has_handlers("provider_stream_event") {
                        let _ = runner.emit(event).await;
                    }
                });
            }
        })
    }

    pub(super) fn transform_context(&self) -> TransformContextFn {
        let bridge = self.clone();
        Arc::new(move |messages, signal| {
            let bridge = bridge.clone();
            Box::pin(async move {
                let Some(runner) = bridge.runner() else {
                    return messages;
                };
                let shared = Arc::new(messages);
                let fallback = Arc::clone(&shared);
                let transformed = bridge
                    .thread
                    .dispatch(signal, move || async move {
                        // 无 context/context_with_system handler 时零 clone 返回原消息；
                        // 检查必须在 owner/session 线程（本 closure 内）执行。
                        if !kiana_extensions::runner::dispatch::has_context_handlers(&runner) {
                            return Ok(None);
                        }
                        let owned =
                            Arc::try_unwrap(shared).unwrap_or_else(|shared| (*shared).clone());
                        runner.emit_context(owned).await.map(Some)
                    })
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .flatten();
                match transformed {
                    Some(messages) => messages,
                    None => Arc::try_unwrap(fallback).unwrap_or_else(|shared| (*shared).clone()),
                }
            })
        })
    }

    pub(super) fn transform_headers(&self) -> TransformHeadersFn {
        let bridge = self.clone();
        Arc::new(move |headers| {
            let bridge = bridge.clone();
            Box::pin(async move {
                let Some(runner) = bridge.runner() else {
                    return headers;
                };
                let fallback = headers.clone();
                bridge
                    .thread
                    .dispatch(None, move || async move {
                        if runner.has_handlers("before_provider_headers") {
                            runner.emit_before_provider_headers(headers).await
                        } else {
                            Ok(headers)
                        }
                    })
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or(fallback)
            })
        })
    }
}
