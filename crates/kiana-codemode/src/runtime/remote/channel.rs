use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::oneshot;

use crate::runtime::execution::VmChannel;
use crate::runtime::protocol::HostToWorkerMessage;
use crate::types::BoxFuture;

use super::CodemodeRemoteReply;

/// 客户端对远端 VM 的 channel：`post` 唤醒等待该调用的 exchange，`stop` 用 `stop` 回答全部
/// waiter。
///
/// `post` 只处理 `waiting` 里存在的 `id`：重复回答或 `stop` 之后到达的回答被忽略。
/// `stop` 可重复调用：置位 `stopped` 并排空当前 waiter 表（每个 waiter 收到一次 `Stop`）。
#[derive(Default)]
pub(super) struct RemoteChannel {
    stopped: AtomicBool,
    waiting: Mutex<HashMap<u64, oneshot::Sender<CodemodeRemoteReply>>>,
}

impl RemoteChannel {
    pub(super) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    pub(super) fn register(
        &self,
        call_id: Option<u64>,
    ) -> Result<Option<oneshot::Receiver<CodemodeRemoteReply>>, CodemodeRemoteReply> {
        let mut waiting = self.waiting.lock().expect("waiting mutex");
        if self.is_stopped() {
            return Err(CodemodeRemoteReply::Stop);
        }
        Ok(call_id.map(|id| {
            let (sender, receiver) = oneshot::channel();
            waiting.insert(id, sender);
            receiver
        }))
    }
}

impl VmChannel for RemoteChannel {
    fn post(&self, message: HostToWorkerMessage) {
        let id = message.id();
        let sender = self.waiting.lock().expect("waiting mutex").remove(&id);
        if let Some(sender) = sender {
            let _ = sender.send(CodemodeRemoteReply::Result(message));
        }
    }

    fn stop(&self) -> BoxFuture<'static, ()> {
        let waiters = {
            let mut waiting = self.waiting.lock().expect("waiting mutex");
            self.stopped.store(true, Ordering::SeqCst);
            std::mem::take(&mut *waiting)
        };
        for sender in waiters.into_values() {
            let _ = sender.send(CodemodeRemoteReply::Stop);
        }
        Box::pin(async {})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_resolves_calls_racing_registration() {
        let channel = std::sync::Arc::new(RemoteChannel::default());
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let register = tokio::spawn({
            let channel = channel.clone();
            let barrier = barrier.clone();
            async move {
                barrier.wait().await;
                match channel.register(Some(1)) {
                    Ok(Some(reply)) => reply.await.expect("stop must respond to a registered call"),
                    Err(reply) => reply,
                    Ok(None) => panic!("a call must register a receiver"),
                }
            }
        });
        barrier.wait().await;
        channel.stop().await;
        let reply = tokio::time::timeout(std::time::Duration::from_secs(1), register)
            .await
            .expect("no call should remain waiting after stop")
            .expect("registration task should complete");
        assert_eq!(reply, CodemodeRemoteReply::Stop);
        assert_eq!(
            channel.register(Some(2)).unwrap_err(),
            CodemodeRemoteReply::Stop
        );
        assert!(channel.waiting.lock().expect("waiting mutex").is_empty());
    }
}
