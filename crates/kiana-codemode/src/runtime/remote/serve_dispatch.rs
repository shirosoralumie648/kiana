use super::*;

struct EndDispatchOnDrop(Option<Arc<ServeState>>);

impl Drop for EndDispatchOnDrop {
    fn drop(&mut self) {
        if let Some(state) = self.0.take() {
            state.end(None);
        }
    }
}

// exchange 的分发器：按 FIFO 逐批启动 exchange，并且**只有**当上一批的 exchange future
// 被轮询过一次（也就是消息已经交给宿主）之后才启动下一批。TS 里 `exchange(batch)` 的同步
// 前缀就是这个时刻，同一 stub 上的调用按序到达；Rust 的 future 在被轮询之前什么都不做，
// 所以需要这个握手，否则终态批次可能超车先前的输出批次（宿主结算后就会丢掉迟到的输出）。
//
// 分发器只持弱引用：`ServeState` 释放（serve 结束）后队列里剩余批次不再启动；已在途
// 批次的内层任务各持一个强引用，会跑完并安全地把回答交给可能已经 `ended` 的 state。
pub(super) fn spawn_dispatcher(
    state: &Arc<ServeState>,
    mut dispatch_rx: tokio::sync::mpsc::UnboundedReceiver<DispatchItem>,
) {
    let weak = Arc::downgrade(state);
    let cancelled = state.cancelled.clone();
    tokio::spawn(async move {
        loop {
            let item = tokio::select! {
                biased;
                () = cancelled.cancelled() => break,
                item = dispatch_rx.recv() => item,
            };
            let Some(item) = item else {
                break;
            };
            let Some(state) = weak.upgrade() else {
                break;
            };
            let DispatchItem {
                messages,
                delivered,
            } = item;
            let (polled_tx, polled_rx) = oneshot::channel::<()>();
            let task_state = Arc::clone(&state);
            let mut end_on_drop = EndDispatchOnDrop(Some(Arc::clone(&state)));
            tokio::spawn(async move {
                let exchange = Arc::clone(&task_state.exchange);
                let mut future = CatchUnwind::new(async move { exchange(messages).await });
                let mut polled_tx = Some(polled_tx);
                let exchange = std::future::poll_fn(move |context| {
                    let poll = std::pin::Pin::new(&mut future).poll(context);
                    if let Some(polled_tx) = polled_tx.take() {
                        let _ = polled_tx.send(());
                    }
                    poll
                });
                let outcome = tokio::select! {
                    biased;
                    () = task_state.cancelled.cancelled() => return,
                    outcome = exchange => outcome,
                };
                // `end()` 的 `delivered`：exchange future 结算（TS 里 Promise settle）。
                if let Some(delivered) = delivered {
                    let _ = delivered.send(());
                }
                match outcome {
                    Ok(reply) => task_state.reply(reply),
                    // exchange 拒绝 → `end(undefined)`。
                    Err(_) => task_state.end(None),
                }
                end_on_drop.0.take();
            });
            let _ = polled_rx.await;
        }
    });
}
