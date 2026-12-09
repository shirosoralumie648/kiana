use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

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
pub(super) struct RemoteChannel {
    pub(super) stopped: Arc<AtomicBool>,
    pub(super) waiting: Arc<Mutex<HashMap<u64, oneshot::Sender<CodemodeRemoteReply>>>>,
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
        self.stopped.store(true, Ordering::SeqCst);
        let waiters: Vec<oneshot::Sender<CodemodeRemoteReply>> = self
            .waiting
            .lock()
            .expect("waiting mutex")
            .drain()
            .map(|(_, sender)| sender)
            .collect();
        for sender in waiters {
            let _ = sender.send(CodemodeRemoteReply::Stop);
        }
        Box::pin(async {})
    }
}
