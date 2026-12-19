//! Join provider refreshes without making caller cancellation discard cached results.
use super::{AbortScope, AiError, race_with_abort_signal};

#[cfg(not(target_arch = "wasm32"))]
type Task = tokio::task::JoinHandle<()>;
#[cfg(target_arch = "wasm32")]
type Task = futures::channel::oneshot::Receiver<()>;

#[allow(clippy::result_large_err)] // Preserve the existing model refresh error type.
pub(super) async fn wait(tasks: Vec<Task>, caller_signal: &AbortScope) -> Result<(), AiError> {
    // 第 4 步：等待全部任务。调用方 signal 中止时 `race_with_abort_signal` 返回中止错误，
    // 这里不把它当成失败（各任务会自行收敛并清理 controller），而是继续返回部分结果。
    let all = futures::future::join_all(tasks);
    match race_with_abort_signal(all, caller_signal).await {
        #[cfg(target_arch = "wasm32")]
        Ok(_) => (),
        #[cfg(not(target_arch = "wasm32"))]
        Ok(joined) => {
            for result in joined {
                if let Err(error) = result
                    && error.is_panic()
                {
                    // provider 代码 panic 属于实现 bug，按 TS 的未处理 rejection 原样传播。
                    std::panic::resume_unwind(error.into_panic());
                }
            }
        }
        Err(error) => {
            if !caller_signal.is_aborted() {
                return Err(error);
            }
        }
    }

    // 第 5 步：交出错误快照与中止状态；`aborted` 取结束时刻的 signal 状态（而非进入时）。
    Ok(())
}
