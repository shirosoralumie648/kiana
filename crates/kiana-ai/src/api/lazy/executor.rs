//! Provider initialization and event forwarding share a single executor.
use std::pin::Pin;
use std::sync::{Mutex, atomic::AtomicBool};
use std::task::Poll;

use super::{
    AiError, AssistantMessageEventStream, LazySetup, LazyStreamObserver, Model, TranscriptContext,
    complete_lazy_stream, now_ms,
};

/// 在后台执行 setup 并转发。
///
/// 这是适配器启动「生产者循环」的统一入口：有 tokio runtime 时 `spawn` 到当前 runtime，
/// 否则起一个专用线程并用 current-thread runtime 驱动。future 必须是 `Send + 'static`。
/// 没有错误返回通道：future 内部负责把错误写进事件流。
pub(crate) fn spawn_forward<F>(future: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    spawn_forward_with_runtime(future, None);
}

/// 同 [`spawn_forward`]，但可沿用调用方提前创建并 enter 过的 runtime。
///
/// `runtime` 只在当前线程没有 tokio 上下文时使用：由 [`lazy_stream`] 为「没有 ambient
/// runtime」的调用方提前创建，保证 setup 同步前缀里注册的 IO/定时器与后续 `block_on` 用
/// 的是同一个 runtime。若当前线程已有 ambient runtime，则直接 `spawn`，不会使用传入的
/// `runtime`。
#[cfg(target_arch = "wasm32")]
fn spawn_forward_with_runtime<F>(future: F, _runtime: Option<tokio::runtime::Runtime>)
where
    F: Future<Output = ()> + Send + 'static,
{
    wasm_bindgen_futures::spawn_local(inherit_model_dispatch(future));
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_forward_with_runtime<F>(future: F, runtime: Option<tokio::runtime::Runtime>)
where
    F: Future<Output = ()> + Send + 'static,
{
    let future = inherit_model_dispatch(future);
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(future);
        return;
    }
    // TS 的 `setup().then(...)` 不要求调用方处于事件循环；Rust 在没有 runtime 时用
    // 专用线程 + current-thread runtime 跑完转发（同步返回语义不变）。
    //
    // `runtime` 是 [`lazy_stream`] 为了同步执行 setup 前缀而提前创建、并已用于 enter 的
    // runtime（若有）；沿用它可以保证同步前缀里注册的定时器/IO 仍被驱动。
    std::thread::spawn(move || match runtime {
        Some(runtime) => {
            runtime.block_on(future);
        }
        None => {
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                runtime.block_on(future);
            }
            // 构建 runtime 失败（资源耗尽级别）：future 在这里被丢弃，调用方的事件流
            // 不会结束。本函数没有错误返回通道，无法把该失败上报给流。
        }
    });
}

fn inherit_model_dispatch<F: Future>(future: F) -> impl Future<Output = F::Output> {
    let dispatch = crate::http::current_model_dispatch();
    async move {
        match dispatch {
            Some(dispatch) => crate::http::with_model_dispatch(dispatch, future).await,
            None => future.await,
        }
    }
}

/// 同步 poll `setup` 一次（TS 在 [`lazy_stream`] 里直接调用 `setup()`）。
///
/// 用 `Waker::noop()` 构造一次性 context，目的是让 setup 在第一个 `await` 之前的同步前缀
/// 在 [`lazy_stream`] 返回前执行。`Poll::Ready` 表示 setup 已完成；`Poll::Pending` 表示
/// 前缀已执行、future 仍需继续 poll，之后由后台任务 `await` 同一份 future（正常的异步
/// 原语在每次 poll 时会重新注册唤醒源，因此这次 noop waker 不构成唤醒丢失）。
///
/// 是否具备 runtime 上下文由 [`lazy_stream`] 决定；本函数自身不做检查，也不创建 runtime。
pub(super) fn poll_once<F: Future + ?Sized>(setup: Pin<&mut F>) -> Poll<F::Output> {
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    setup.poll(&mut context)
}

pub(super) struct Started {
    future: LazySetup,
    ready: Option<Result<AssistantMessageEventStream, AiError>>,
}

impl Started {
    pub(super) fn poll(mut future: LazySetup, can_poll: bool) -> Self {
        if can_poll && let Poll::Ready(result) = poll_once(future.as_mut()) {
            return Self {
                future,
                ready: Some(result),
            };
        }
        Self::pending(future)
    }

    pub(super) fn pending(future: LazySetup) -> Self {
        Self {
            future,
            ready: None,
        }
    }
}

/// 在 lazy_stream 的计时和 runtime 内建立模型流，允许同步选择实现时借用本轮历史。
/// 后台只能拿到独立的 setup，调用方无需延长请求的生命周期。
pub fn lazy_stream_with_context(
    model: &Model,
    context: &TranscriptContext,
    setup: impl FnOnce(&Model, &TranscriptContext) -> LazySetup + Send + 'static,
) -> AssistantMessageEventStream {
    start_stream(model, None, |can_poll| {
        if can_poll {
            return Started::poll(setup(model, context), true);
        }
        let model = model.clone();
        let context = context.clone();
        Started::pending(Box::pin(async move { setup(&model, &context).await }))
    })
}

/// 只有创建 runtime 失败时才把整个 setup 留到后台，不在缺少 runtime 时 poll。
fn start(setup: impl FnOnce(bool) -> Started) -> (Option<tokio::runtime::Runtime>, Started) {
    // 沿用调用方的 tokio runtime；没有 runtime 时按 spawn_forward 的线程路径提前创建，
    // 以便同步 poll 里的定时器/IO 注册到同一个 runtime。
    #[cfg(target_arch = "wasm32")]
    let (runtime, continuation) = (None, setup(true));
    #[cfg(not(target_arch = "wasm32"))]
    let (runtime, continuation) = match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            let _entered = handle.enter();
            (None, setup(true))
        }
        Err(_) => match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => {
                let continuation = {
                    let _entered = runtime.enter();
                    setup(true)
                };
                (Some(runtime), continuation)
            }
            Err(_) => (None, setup(false)),
        },
    };

    (runtime, continuation)
}

pub(super) fn start_stream(
    model: &Model,
    observer: Option<LazyStreamObserver>,
    setup: impl FnOnce(bool) -> Started,
) -> AssistantMessageEventStream {
    let started_at = now_ms();
    let outer = AssistantMessageEventStream::new();
    let outer_for_task = outer.clone();
    let model = model.clone();
    let observer = Mutex::new(observer);
    // TS `observedResult`：`observeResult` 至多真正调用一次 `onResult`。
    let observed_result = AtomicBool::new(false);

    let (runtime, Started { future, ready }) = start(setup);

    spawn_forward_with_runtime(
        async move {
            // Ready 不能二次 poll。保留原 future 到转发结束，以免提前释放自定义 setup 的资源。
            let result = match ready {
                Some(result) => result,
                None => future.await,
            };
            complete_lazy_stream(
                outer_for_task,
                model,
                started_at,
                observer,
                &observed_result,
                result,
            )
            .await;
        },
        runtime,
    );
    outer
}
