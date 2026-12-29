//! Provider initialization and event forwarding share a single executor.
use super::{AiError, AssistantMessageEventStream, LazySetup, Poll};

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
pub(crate) fn spawn_forward_with_runtime<F>(future: F, _runtime: Option<tokio::runtime::Runtime>)
where
    F: Future<Output = ()> + Send + 'static,
{
    wasm_bindgen_futures::spawn_local(inherit_model_dispatch(future));
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn spawn_forward_with_runtime<F>(future: F, runtime: Option<tokio::runtime::Runtime>)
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
fn poll_setup_once(setup: &mut LazySetup) -> Poll<Result<AssistantMessageEventStream, AiError>> {
    let waker = std::task::Waker::noop();
    let mut context = std::task::Context::from_waker(waker);
    setup.as_mut().poll(&mut context)
}

type FirstPoll = Poll<Result<AssistantMessageEventStream, AiError>>;

pub(super) fn start(setup: &mut LazySetup) -> (Option<tokio::runtime::Runtime>, Option<FirstPoll>) {
    // 沿用调用方的 tokio runtime；没有 runtime 时按 spawn_forward 的线程路径提前创建，
    // 以便同步 poll 里的定时器/IO 注册到同一个 runtime。
    #[cfg(target_arch = "wasm32")]
    let (runtime, first_poll) = (None, Some(poll_setup_once(setup)));
    #[cfg(not(target_arch = "wasm32"))]
    let (runtime, first_poll) = match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            let _entered = handle.enter();
            (None, Some(poll_setup_once(setup)))
        }
        Err(_) => match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => {
                let first_poll = {
                    let _entered = runtime.enter();
                    poll_setup_once(setup)
                };
                (Some(runtime), Some(first_poll))
            }
            Err(_) => (None, None),
        },
    };

    (runtime, first_poll)
}
