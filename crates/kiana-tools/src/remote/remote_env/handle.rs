use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::remote::context::AbortSignal;
use serde_json::Value;

use crate::remote::connection::{Connection, Json, RemoteError, Reply, RequestOptions};
use crate::remote::errors::EnvError;

use super::RemoteExecutionEnv;

/// 一个 daemon handle：只在打开它的 session 里有效。
///
/// `id` 是 daemon 句柄表里的编号，`session` 是 `open`/`opendir` 回复里的 session id：每个
/// handle 请求都带上 `session`，连接丢失并重启后请求直接以 `lost` 失败，而不是把旧编号发给
/// 新 daemon。`path` 是打开时的解析结果，用于错误归属与 basename 计算。
pub(super) struct Handle {
    pub(super) connection: Arc<Connection>,
    id: u64,
    session: u64,
    pub(super) path: String,
    closed: AtomicBool,
}

impl Handle {
    pub(super) fn from_reply(
        connection: &Arc<Connection>,
        path: String,
        reply: Reply,
    ) -> (Self, Json) {
        let id = reply
            .json
            .get("handle")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let handle = Self {
            connection: Arc::clone(connection),
            id,
            session: reply.session,
            path,
            closed: AtomicBool::new(false),
        };
        (handle, reply.json)
    }

    pub(super) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// 发一个带 `handle` 字段的请求：`json` 里的同名键会被当前句柄编号覆盖。
    pub(super) async fn request(
        &self,
        op: &str,
        json: Json,
        signal: Option<AbortSignal>,
        payload: Option<Vec<u8>>,
    ) -> Result<crate::remote::connection::Reply, RemoteError> {
        let mut json = json;
        json.insert("handle".to_owned(), Value::from(self.id));
        self.connection
            .request(
                op,
                json,
                crate::remote::connection::RequestOptions {
                    signal,
                    payload,
                    session: Some(self.session),
                    ..crate::remote::connection::RequestOptions::default()
                },
            )
            .await
    }

    /// 立即发出、只等待回复的请求（见 [`crate::remote::connection::Connection::request_now`]）。
    ///
    /// TS 的 `Handle.request` 在调用时就写出帧；`pread`/`writeChunk` 依赖这一点同时保持多个
    /// 请求在途，并保持 `writeChunk` 的发送顺序（daemon 按到达顺序追加）。
    pub(super) fn request_now(
        &self,
        op: &str,
        json: Json,
        payload: Option<Vec<u8>>,
    ) -> crate::remote::connection::ReplyNow {
        let mut json = json;
        json.insert("handle".to_owned(), Value::from(self.id));
        self.connection.request_now(
            self.session,
            op,
            json,
            crate::remote::connection::RequestOptions {
                payload,
                session: Some(self.session),
                ..crate::remote::connection::RequestOptions::default()
            },
        )
    }

    /// 位置读取：给了 `offset` 就发送 `offset`；`None` 时省略该字段，daemon 从句柄的当前
    /// 文件位置顺序读（大小未知的文件用这种方式读到 EOF）。
    pub(super) async fn pread(
        &self,
        offset: Option<u64>,
        length: usize,
    ) -> Result<Vec<u8>, RemoteError> {
        let mut json = Json::new();
        if let Some(offset) = offset {
            json.insert("offset".to_owned(), Value::from(offset));
        }
        json.insert("length".to_owned(), Value::from(length));
        Ok(self.request("pread", json, None, None).await?.payload)
    }

    /// 立即发出的 `pread`，返回请求的回复 future。
    pub(super) fn pread_now(
        &self,
        offset: Option<u64>,
        length: usize,
    ) -> crate::remote::connection::ReplyNow {
        let mut json = Json::new();
        if let Some(offset) = offset {
            json.insert("offset".to_owned(), Value::from(offset));
        }
        json.insert("length".to_owned(), Value::from(length));
        self.request_now("pread", json, None)
    }

    fn begin_close(&self) -> Option<crate::remote::connection::ReplyNow> {
        if self.closed.swap(true, Ordering::SeqCst) {
            return None;
        }
        Some(self.connection.close_handle_now(self.session, self.id))
    }

    pub(super) async fn close(&self) {
        if let Some(reply) = self.begin_close() {
            let _ = reply.await;
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        drop(self.begin_close());
    }
}

impl RemoteExecutionEnv {
    /// 发送 `open` 请求（`path` + 调用方给的 `mode`/`noFollow` 等字段），返回句柄与完整回复。
    ///
    /// 这里用默认 `RequestOptions`（不固定 session），必要时 `Connection` 会先启动 daemon。
    /// 句柄编号取自回复的 `handle`，缺失或不是数字时按 0 处理；回复的 `session` 记进
    /// `Handle`，后续请求都固定在这个 session 上。
    pub(super) async fn open_handle(
        &self,
        resolved: &str,
        json: Json,
    ) -> Result<(Handle, Json), EnvError> {
        let mut body = Json::new();
        body.insert("path".to_owned(), Value::String(resolved.to_owned()));
        for (key, value) in json {
            body.insert(key, value);
        }
        let reply = self
            .connection
            .request_with_abandoned_handle("open", body, RequestOptions::default())
            .await
            .map_err(EnvError::Remote)?;
        Ok(Handle::from_reply(
            &self.connection,
            resolved.to_owned(),
            reply,
        ))
    }
}
