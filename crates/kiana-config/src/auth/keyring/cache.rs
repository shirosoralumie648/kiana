//! 整表读缓存。并发读者共享一次刷新，写入后的快照使旧刷新失效。

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::{BoxFuture, FutureExt, Shared, WeakShared};
use tokio::time::Instant;

use super::KeyringError;
use crate::auth::storage::{StorageDocument, lock_state};
use crate::logging::write_cli_stderr_line;

const TTL: Duration = Duration::from_secs(30);

pub(super) type Snapshot = Option<Arc<StorageDocument>>;
type ReadResult = Result<Snapshot, KeyringError>;
type ReadFuture = BoxFuture<'static, ReadResult>;

#[derive(Default)]
struct State {
    result: Option<ReadResult>,
    cached_at: Option<Instant>,
    generation: u64,
    read_in_flight: Option<WeakShared<ReadFuture>>,
}

impl State {
    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.cached_at = None;
        self.read_in_flight = None;
    }
}

#[derive(Default)]
pub(super) struct Cache {
    state: Arc<Mutex<State>>,
}

impl Cache {
    pub(super) async fn read(
        &self,
        load: impl Future<Output = ReadResult> + Send + 'static,
    ) -> ReadResult {
        let read_in_flight = {
            let mut state = lock_state(&self.state);
            if let Some((cached_at, result)) = state.cached_at.zip(state.result.as_ref())
                && cached_at.elapsed() < TTL
            {
                return result.clone();
            }

            match state.read_in_flight.as_ref().and_then(WeakShared::upgrade) {
                Some(in_flight) => in_flight,
                None => {
                    let generation = state.generation;
                    let in_flight = Self::refresh(Arc::clone(&self.state), generation, load)
                        .boxed()
                        .shared();
                    // 只保留弱引用。最后一个读者取消时，底层读取也会被取消。
                    state.read_in_flight = Shared::downgrade(&in_flight);
                    in_flight
                }
            }
        };
        read_in_flight.await
    }

    async fn refresh(
        state: Arc<Mutex<State>>,
        generation: u64,
        load: impl Future<Output = ReadResult>,
    ) -> ReadResult {
        let result = load.await;
        let mut state = lock_state(&state);
        if generation != state.generation {
            // 刷新期间的写入已发布新快照，旧查询不能覆盖它或向等待者返回旧凭据。
            return state.result.clone().unwrap_or(result);
        }

        let (result, serving_stale) = match (result, state.result.as_ref()) {
            (Err(_), Some(Ok(Some(previous)))) => (Ok(Some(Arc::clone(previous))), true),
            // 真正的缺失会清除旧值。没有可用旧值时缓存错误，保留 keyring 模式的硬失败语义。
            (result, _) => (result, false),
        };
        state.result = Some(result.clone());
        state.cached_at = Some(Instant::now());
        state.read_in_flight = None;
        drop(state);
        if serving_stale {
            write_cli_stderr_line("Warning: keyring read failed; serving stale cache");
        }
        result
    }

    pub(super) fn expire(&self) {
        lock_state(&self.state).invalidate();
    }

    pub(super) fn replace(&self, snapshot: Snapshot) {
        let mut state = lock_state(&self.state);
        state.invalidate();
        state.result = Some(Ok(snapshot));
        state.cached_at = Some(Instant::now());
    }
}
