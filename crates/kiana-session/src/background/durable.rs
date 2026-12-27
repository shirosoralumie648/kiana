//! `kiana_core::storage` 之上的后台任务 journal / notifier 适配。
//!
//! 本模块把 [`BackgroundTaskRecord`] 投影到 durable 的**会话文档**上，用 durable 的
//! `Session`/`Storage`（默认 JSONL 后端）提供原子读改写，因此：
//!
//! - `save` / `finish` / `record_attempt` / `mark_notified` 都在一个 durable 事务里完成；
//! - `list_recoverable` 从 durable 文档读取，进程崩溃后仍能看到运行中与未通知的记录；
//! - 每个 kiana 会话一个独立的 durable 存储目录（`<root>/<session-key>/`），与
//!   [`crate::execution`] 的 per-session claim 对应，避免跨会话互相覆盖；
//! - terminal 通知在 durable 里留一条 `deliveries` 记录（幂等键
//!   `task_id:terminal_seq`），同时放进进程内待投递队列；父会话在下一轮 run 开始时取走
//!   并作为自定义消息注入。在线 PM 还可以在空闲时直接收取所属对话的通知。
//!   通知失败/进程退出时，启动 sweep 会按
//!   `(task_id, terminal_seq)` 重发同一 key（at-least-once + 幂等 key）。
//!
//! 这里只做 id/状态映射：`BackgroundTaskRecord` 的 JSON 就是 durable 文档里的值，
//! record 的终态转换由 [`BackgroundTaskJournal::finish`] 的 CAS 语义保证只有一次赢家。
//! 没有新增队列，也没有第二份账本。
//!
//! 事务存储约束见 `docs/wiki/decisions/durable.md`。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use kiana_core::storage::{
    BoxError, DocDefinition, DocTarget, DocToken, DocumentSemantics, JsonObject, JsonValue,
    SessionChange, Tx, define_doc,
};
use serde_json::{Map, Value};

use crate::durable_store::{DurableSessionSlot, DurableSessionStore};

use super::journal::{
    BackgroundTaskError, BackgroundTaskJournal, BackgroundTaskNotification, BackgroundTaskNotifier,
    BackgroundTaskRecord, BackgroundTaskTerminal,
};

/// 后台任务 journal 文档（每个会话存储一个）。
static BACKGROUND_JOURNAL_DOC: LazyLock<DocToken> = LazyLock::new(|| {
    define_doc(
        DocDefinition::new("kiana.background_tasks", 1, DocumentSemantics::SESSION).with_initial(
            |_| {
                let mut value = JsonObject::new();
                value.insert("records".to_owned(), JsonValue::Object(Map::new()));
                value.insert("deliveries".to_owned(), JsonValue::Object(Map::new()));
                value.insert(
                    "consumedDeliveries".to_owned(),
                    JsonValue::Object(Map::new()),
                );
                value
            },
        ),
    )
});

fn journal_target() -> DocTarget {
    DocTarget::session(&BACKGROUND_JOURNAL_DOC)
}

/// 一个提交里要做的操作。
enum JournalOp {
    /// 首次写入。
    Save(BackgroundTaskRecord),
    /// Running -> terminal 的 CAS。
    Finish {
        task_id: String,
        terminal: BackgroundTaskTerminal,
        output_bytes: u64,
        output_truncated: bool,
    },
    /// 运行中任务 attempts +1。
    RecordAttempt { task_id: String },
    /// 标记通知已发出。
    MarkNotified { task_id: String, terminal_seq: u64 },
    /// 记录一份通知投递（幂等键 `task_id:terminal_seq`）。
    RecordDelivery(BackgroundTaskNotification),
    /// 标记投递已被父会话消费；重启后不再重放。
    ConsumeDeliveries { keys: Vec<String> },
}

struct JournalChange {
    op: JournalOp,
}

fn records_of(value: &JsonObject) -> Option<&Map<String, Value>> {
    value.get("records").and_then(JsonValue::as_object)
}

/// 取得 `records` 映射；损坏文档返回错误而不是 panic。
///
/// durable 文档可能被外部损坏（截断、手工编辑）。读路径对同一损坏返回空/报错，
/// 写路径若 `expect` 会让 finish 任务卡在 Running 且没有通知，因此一律 fail-closed。
fn records_mut(value: &mut JsonObject) -> Result<&mut Map<String, Value>, BoxError> {
    if !value.contains_key("records") {
        value.insert(
            "records".to_owned(),
            JsonValue::Object(serde_json::Map::new()),
        );
    }
    value
        .get_mut("records")
        .and_then(JsonValue::as_object_mut)
        .ok_or_else(|| -> BoxError { Box::new(std::io::Error::other(CORRUPT_RECORDS)) })
}

fn deliveries_mut(value: &mut JsonObject) -> Result<&mut Map<String, Value>, BoxError> {
    if !value.contains_key("deliveries") {
        value.insert(
            "deliveries".to_owned(),
            JsonValue::Object(serde_json::Map::new()),
        );
    }
    value
        .get_mut("deliveries")
        .and_then(JsonValue::as_object_mut)
        .ok_or_else(|| -> BoxError { Box::new(std::io::Error::other(CORRUPT_DELIVERIES)) })
}

fn consumed_deliveries_mut(value: &mut JsonObject) -> Result<&mut Map<String, Value>, BoxError> {
    if !value.contains_key("consumedDeliveries") {
        value.insert(
            "consumedDeliveries".to_owned(),
            JsonValue::Object(serde_json::Map::new()),
        );
    }
    value
        .get_mut("consumedDeliveries")
        .and_then(JsonValue::as_object_mut)
        .ok_or_else(|| -> BoxError { Box::new(std::io::Error::other(CORRUPT_CONSUMED)) })
}

const CORRUPT_RECORDS: &str = "background journal records must be an object";
const CORRUPT_DELIVERIES: &str = "background journal deliveries must be an object";
const CORRUPT_CONSUMED: &str = "background journal consumedDeliveries must be an object";

fn decode_record(value: &Value) -> Result<BackgroundTaskRecord, BackgroundTaskError> {
    serde_json::from_value(value.clone())
        .map_err(|error| BackgroundTaskError::Journal(format!("decoding task record: {error}")))
}

#[async_trait]
impl SessionChange for JournalChange {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn std::any::Any + Send>, BoxError> {
        let mut draft = tx.doc(&journal_target()).await?;
        let value = &mut *draft.value_mut();
        match &self.op {
            JournalOp::Save(record) => {
                let encoded = serde_json::to_value(record)
                    .map_err(|error| -> BoxError { Box::new(error) })?;
                records_mut(value)?.insert(record.task_id.clone(), encoded);
                Ok(Box::new(None::<BackgroundTaskRecord>))
            }
            JournalOp::Finish {
                task_id,
                terminal,
                output_bytes,
                output_truncated,
            } => {
                let Some(stored) = records_of(value).and_then(|records| records.get(task_id))
                else {
                    return Ok(Box::new(None::<BackgroundTaskRecord>));
                };
                let mut record = decode_record(stored)?;
                if record.is_terminal() {
                    return Ok(Box::new(None::<BackgroundTaskRecord>));
                }
                record.status = terminal.status;
                record.terminal_seq = record.terminal_seq.saturating_add(1);
                record.terminal = Some(terminal.clone());
                record.output_bytes = *output_bytes;
                record.output_truncated = *output_truncated;
                record.notified = false;
                record.updated_at_ms = now_millis();
                let encoded = serde_json::to_value(&record)
                    .map_err(|error| -> BoxError { Box::new(error) })?;
                records_mut(value)?.insert(task_id.clone(), encoded);
                Ok(Box::new(Some(record)))
            }
            JournalOp::RecordAttempt { task_id } => {
                let Some(stored) = records_of(value).and_then(|records| records.get(task_id))
                else {
                    return Ok(Box::new(None::<BackgroundTaskRecord>));
                };
                let mut record = decode_record(stored)?;
                if record.is_terminal() {
                    return Ok(Box::new(None::<BackgroundTaskRecord>));
                }
                record.attempts = record.attempts.saturating_add(1);
                record.updated_at_ms = now_millis();
                let encoded = serde_json::to_value(&record)
                    .map_err(|error| -> BoxError { Box::new(error) })?;
                records_mut(value)?.insert(task_id.clone(), encoded);
                Ok(Box::new(Some(record)))
            }
            JournalOp::MarkNotified {
                task_id,
                terminal_seq,
            } => {
                if let Some(stored) = records_of(value).and_then(|records| records.get(task_id)) {
                    let mut record = decode_record(stored)?;
                    if record.terminal_seq == *terminal_seq {
                        record.notified = true;
                        record.updated_at_ms = now_millis();
                        let encoded = serde_json::to_value(&record)
                            .map_err(|error| -> BoxError { Box::new(error) })?;
                        records_mut(value)?.insert(task_id.clone(), encoded);
                    }
                }
                Ok(Box::new(()))
            }
            JournalOp::RecordDelivery(notification) => {
                let key = format!("{}:{}", notification.task_id, notification.terminal_seq);
                let encoded = serde_json::to_value(notification)
                    .map_err(|error| -> BoxError { Box::new(error) })?;
                deliveries_mut(value)?.insert(key, encoded);
                Ok(Box::new(()))
            }
            JournalOp::ConsumeDeliveries { keys } => {
                let consumed = consumed_deliveries_mut(value)?;
                for key in keys {
                    consumed.insert(key.clone(), JsonValue::Bool(true));
                }
                Ok(Box::new(()))
            }
        }
    }
}

/// durable 驱动的后台任务 journal + 通知投递队列。
pub struct DurableTaskJournal {
    store: DurableSessionStore,
    /// task id -> session id（避免每次 load 都扫描目录）。
    task_owner: tokio::sync::Mutex<HashMap<String, String>>,
    notifications: Mutex<Vec<BackgroundTaskNotification>>,
    pub(crate) ready: Arc<tokio::sync::Notify>,
    ready_versions: Mutex<HashMap<String, Arc<std::sync::atomic::AtomicU64>>>, // 每个父会话的版本号
}

impl std::fmt::Debug for DurableTaskJournal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DurableTaskJournal")
            .field("root", &self.store.root())
            .finish_non_exhaustive()
    }
}

mod deliveries;

impl DurableTaskJournal {
    /// 在 `root` 下为每个会话创建独立的 durable JSONL 存储。
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            store: DurableSessionStore::new(root),
            task_owner: tokio::sync::Mutex::new(HashMap::new()),
            notifications: Mutex::new(Vec::new()),
            ready: Arc::new(tokio::sync::Notify::new()),
            ready_versions: Mutex::new(HashMap::new()),
        }
    }

    /// 根目录。
    pub fn root(&self) -> &Path {
        self.store.root()
    }

    /// 释放缓存的会话槽位，让出目录租约（干净关停用）。
    ///
    /// 返回 `false` 表示有并发打开正在进行；租约最终由进程退出释放。
    pub(crate) fn release_sessions(&self) -> bool {
        self.store.release_sessions_blocking()
    }

    async fn slot_for(
        &self,
        session_id: &str,
    ) -> Result<Arc<DurableSessionSlot>, BackgroundTaskError> {
        self.store
            .slot_for(session_id)
            .await
            .map_err(BackgroundTaskError::Journal)
    }

    /// 找到 task 所属的会话；内存索引未命中时扫描所有会话目录（只在重启后的第一次
    /// load 发生）。
    async fn slot_for_task(
        &self,
        task_id: &str,
    ) -> Result<Option<Arc<DurableSessionSlot>>, BackgroundTaskError> {
        let known = self.task_owner.lock().await.get(task_id).cloned();
        if let Some(session_id) = known {
            return self.slot_for(&session_id).await.map(Some);
        }
        for (_, slot) in self.all_sessions().await? {
            let snapshot = slot
                .snapshot(&journal_target())
                .await
                .map_err(BackgroundTaskError::Journal)?;
            let Some(stored) = snapshot
                .as_ref()
                .and_then(|value| records_of(value))
                .and_then(|records| records.get(task_id))
            else {
                continue;
            };
            // `all_sessions` 返回的是目录名（清洗 + 哈希），不是可再次用于 `slot_for`
            // 的 session id；必须从记录正文取真实的 parentSessionId，否则下一次 load
            // 会按目录名重新哈希并打开一个空存储。
            let record = decode_record(stored)?;
            self.task_owner
                .lock()
                .await
                .insert(task_id.to_owned(), record.parent_session_id);
            return Ok(Some(slot));
        }
        Ok(None)
    }

    /// 需要扫描的会话存储：`Some(id)` 只打开该父会话，`None` 扫描根目录下全部会话。
    async fn sessions_for(
        &self,
        session_id: Option<&str>,
    ) -> Result<Vec<(String, Arc<DurableSessionSlot>)>, BackgroundTaskError> {
        match session_id {
            Some(session_id) => Ok(vec![(
                session_id.to_owned(),
                self.slot_for(session_id).await?,
            )]),
            None => self.all_sessions().await,
        }
    }

    /// 打开根目录下所有已有的会话存储。
    async fn all_sessions(
        &self,
    ) -> Result<Vec<(String, Arc<DurableSessionSlot>)>, BackgroundTaskError> {
        self.store
            .all_sessions()
            .await
            .map_err(BackgroundTaskError::Journal)
    }

    async fn commit(
        &self,
        session_id: &str,
        op: JournalOp,
    ) -> Result<Box<dyn std::any::Any + Send>, BackgroundTaskError> {
        self.store
            .commit(session_id, &JournalChange { op })
            .await
            .map_err(BackgroundTaskError::Journal)
    }
}

fn downcast_record(
    value: Box<dyn std::any::Any + Send>,
) -> Result<Option<BackgroundTaskRecord>, BackgroundTaskError> {
    value
        .downcast::<Option<BackgroundTaskRecord>>()
        .map(|boxed| *boxed)
        .map_err(|_| BackgroundTaskError::Journal("unexpected journal commit value".to_string()))
}

#[async_trait]
impl BackgroundTaskJournal for DurableTaskJournal {
    async fn save(&self, record: BackgroundTaskRecord) -> Result<(), BackgroundTaskError> {
        let task_id = record.task_id.clone();
        let session_id = record.parent_session_id.clone();
        self.commit(&session_id, JournalOp::Save(record)).await?;
        self.task_owner.lock().await.insert(task_id, session_id);
        Ok(())
    }

    async fn load(
        &self,
        task_id: &str,
    ) -> Result<Option<BackgroundTaskRecord>, BackgroundTaskError> {
        let Some(slot) = self.slot_for_task(task_id).await? else {
            return Ok(None);
        };
        let snapshot = slot
            .snapshot(&journal_target())
            .await
            .map_err(BackgroundTaskError::Journal)?;
        let Some(stored) = snapshot
            .as_ref()
            .and_then(|value| records_of(value))
            .and_then(|records| records.get(task_id))
        else {
            return Ok(None);
        };
        decode_record(stored).map(Some)
    }

    async fn list_for_session(
        &self,
        parent_session_id: &str,
    ) -> Result<Vec<BackgroundTaskRecord>, BackgroundTaskError> {
        // 只读查询不能为了让“没有任务的会话”返回空列表而创建 durable 目录；先看目录
        // 是否存在，缺失等价于空列表（与 `MemoryTaskJournal` 的语义一致）。
        if !self.store.session_path(parent_session_id).exists() {
            return Ok(Vec::new());
        }
        let slot = self.slot_for(parent_session_id).await?;
        let snapshot = slot
            .snapshot(&journal_target())
            .await
            .map_err(BackgroundTaskError::Journal)?;
        let Some(records) = snapshot.as_ref().and_then(|value| records_of(value)) else {
            return Ok(Vec::new());
        };
        let mut records: Vec<BackgroundTaskRecord> = records
            .values()
            .map(decode_record)
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|record| record.parent_session_id == parent_session_id)
            .collect();
        records.sort_by(|left, right| {
            left.created_at_ms
                .cmp(&right.created_at_ms)
                .then_with(|| left.task_id.cmp(&right.task_id))
        });
        Ok(records)
    }

    async fn list_recoverable(&self) -> Result<Vec<BackgroundTaskRecord>, BackgroundTaskError> {
        let mut recoverable = Vec::new();
        for (_, slot) in self.all_sessions().await? {
            let snapshot = slot
                .snapshot(&journal_target())
                .await
                .map_err(BackgroundTaskError::Journal)?;
            let Some(records) = snapshot.as_ref().and_then(|value| records_of(value)) else {
                continue;
            };
            for (task_id, stored) in records {
                let record = decode_record(stored)?;
                if !record.is_terminal() || !record.notified {
                    self.task_owner
                        .lock()
                        .await
                        .insert(task_id.clone(), record.parent_session_id.clone());
                    recoverable.push(record);
                }
            }
        }
        Ok(recoverable)
    }

    /// `all_sessions` 跳过其他存活进程持锁的会话目录，由持有者在启动时清理。
    async fn list_delivered(&self) -> Result<Vec<BackgroundTaskRecord>, BackgroundTaskError> {
        let mut delivered = Vec::new();
        for (_, slot) in self.all_sessions().await? {
            let snapshot = slot
                .snapshot(&journal_target())
                .await
                .map_err(BackgroundTaskError::Journal)?;
            let Some(records) = snapshot.as_ref().and_then(|value| records_of(value)) else {
                continue;
            };
            for stored in records.values() {
                let record = decode_record(stored)?;
                if record.is_terminal() && record.notified {
                    delivered.push(record);
                }
            }
        }
        Ok(delivered)
    }

    async fn finish(
        &self,
        task_id: &str,
        terminal: BackgroundTaskTerminal,
        output_bytes: u64,
        output_truncated: bool,
    ) -> Result<Option<BackgroundTaskRecord>, BackgroundTaskError> {
        let Some(record) = self.load(task_id).await? else {
            return Ok(None);
        };
        let session_id = record.parent_session_id.clone();
        let value = self
            .commit(
                &session_id,
                JournalOp::Finish {
                    task_id: task_id.to_owned(),
                    terminal,
                    output_bytes,
                    output_truncated,
                },
            )
            .await?;
        downcast_record(value)
    }

    async fn record_attempt(
        &self,
        task_id: &str,
    ) -> Result<Option<BackgroundTaskRecord>, BackgroundTaskError> {
        let Some(record) = self.load(task_id).await? else {
            return Ok(None);
        };
        let value = self
            .commit(
                &record.parent_session_id,
                JournalOp::RecordAttempt {
                    task_id: task_id.to_owned(),
                },
            )
            .await?;
        downcast_record(value)
    }

    async fn mark_notified(
        &self,
        task_id: &str,
        terminal_seq: u64,
    ) -> Result<(), BackgroundTaskError> {
        let Some(record) = self.load(task_id).await? else {
            return Ok(());
        };
        self.commit(
            &record.parent_session_id,
            JournalOp::MarkNotified {
                task_id: task_id.to_owned(),
                terminal_seq,
            },
        )
        .await?;
        Ok(())
    }

    async fn replay_pending_deliveries(
        &self,
        session_id: Option<&str>,
    ) -> Result<(), BackgroundTaskError> {
        DurableTaskJournal::replay_unconsumed_deliveries(self, session_id).await
    }
}

#[async_trait]
impl BackgroundTaskNotifier for DurableTaskJournal {
    async fn notify(
        &self,
        notification: &BackgroundTaskNotification,
    ) -> Result<(), BackgroundTaskError> {
        // 先在 durable 里留一条投递记录（幂等键），再把通知放进进程内队列。投递记录是
        // 审计与重启去重依据；队列本身是短生命周期的进程内投递通道。
        self.commit(
            &notification.parent_session_id,
            JournalOp::RecordDelivery(notification.clone()),
        )
        .await?;
        self.enqueue_notification(notification.clone());
        Ok(())
    }
}

fn notification_matches_scope(
    notification: &BackgroundTaskNotification,
    active_work_id: Option<i64>,
    active_work_uid: Option<&str>,
) -> bool {
    let notif_scoped =
        notification.scope_work_uid.is_some() || notification.scope_work_id.is_some();
    let active_scoped = active_work_uid.is_some() || active_work_id.is_some();
    match (notif_scoped, active_scoped) {
        (false, false) => true,
        (true, true) => {
            if let (Some(notif_uid), Some(active_uid)) =
                (notification.scope_work_uid.as_deref(), active_work_uid)
            {
                notif_uid == active_uid
            } else if let (Some(notif_id), Some(active_id)) =
                (notification.scope_work_id, active_work_id)
            {
                notif_id == active_id
            } else {
                false
            }
        }
        _ => false,
    }
}

fn notification_key(notification: &BackgroundTaskNotification) -> String {
    format!("{}:{}", notification.task_id, notification.terminal_seq)
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
