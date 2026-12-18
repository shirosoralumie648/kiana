//! Deliver and acknowledge persistent task completion notifications.

use super::*;

impl DurableTaskJournal {
    /// 取走待投递的 terminal 通知（父会话在下一轮 run 开始时消费）。
    pub fn take_notifications(&self) -> Vec<BackgroundTaskNotification> {
        let mut notifications = self
            .notifications
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *notifications)
    }

    /// 只取走属于指定父会话的 terminal 通知。
    ///
    /// durable journal 的根目录被同一进程里的多个会话共享：某个会话的启动 sweep
    /// 可能替另一个会话落定记录，并把通知放进这个进程级队列。按 `parentSessionId`
    /// 定向 drain，避免把兄弟会话的任务状态注入当前模型（并误 ack 它的投递）。
    pub fn take_notifications_for(
        &self,
        parent_session_id: &str,
    ) -> Vec<BackgroundTaskNotification> {
        let mut notifications = self
            .notifications
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut taken = Vec::new();
        let mut index = 0;
        while index < notifications.len() {
            if notifications[index].parent_session_id == parent_session_id {
                taken.push(notifications.remove(index));
            } else {
                index += 1;
            }
        }
        taken
    }

    /// 只取走属于指定父会话且匹配当前焦点 Work 作用域的 terminal 通知。
    ///
    /// 其它 Work 的通知（或聚焦 Work 期间未绑定 Work 的通知）保留在队列里，
    /// 等对应 Work 或未聚焦作用域重新激活后再投递。
    pub fn take_notifications_for_scope(
        &self,
        parent_session_id: &str,
        active_work_id: Option<i64>,
        active_work_uid: Option<&str>,
    ) -> Vec<BackgroundTaskNotification> {
        self.take_scoped(parent_session_id, active_work_id, active_work_uid, false)
    }

    /// Idle PM reports are only for actual Work runs. Shell jobs and other
    /// notifications keep their existing delivery on the next user turn.
    pub(crate) fn take_scoped(
        &self,
        parent_session_id: &str,
        active_work_id: Option<i64>,
        active_work_uid: Option<&str>,
        work_runs_only: bool,
    ) -> Vec<BackgroundTaskNotification> {
        let mut notifications = self
            .notifications
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut taken = Vec::new();
        let mut index = 0;
        while index < notifications.len() {
            if notifications[index].parent_session_id == parent_session_id
                && (!work_runs_only
                    || (notifications[index].work_id.is_some()
                        && notifications[index].run_id.is_some()))
                && notification_matches_scope(
                    &notifications[index],
                    active_work_id,
                    active_work_uid,
                )
            {
                taken.push(notifications.remove(index));
            } else {
                index += 1;
            }
        }
        taken
    }

    /// 当前待投递通知数量。
    pub fn pending_notifications(&self) -> usize {
        self.notifications
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    /// 把通知放进进程内待投递队列（按 `task_id:terminal_seq` 去重）。
    pub(super) fn enqueue_notification(&self, notification: BackgroundTaskNotification) {
        let key = notification_key(&notification);
        let mut notifications = self
            .notifications
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !notifications
            .iter()
            .any(|existing| notification_key(existing) == key)
        {
            notifications.push(notification);
            drop(notifications);
            self.ready.notify_one();
        }
    }

    /// 重新装载“已投递、但父会话尚未消费”的 terminal 通知。
    ///
    /// 进程在 `notify` 之后、父会话 `take_notifications` 之前退出时，通知只存在于
    /// durable 的 `deliveries` 里；这里在启动 sweep 时把它放回进程内队列，避免终态
    /// 事件跨重启丢失。消费后由 [`Self::mark_deliveries_consumed`] 记下 `consumed`
    /// 标记，下一次重启不再重放（消费确认是异步的，崩溃窗口内可能重复投递一次，
    /// 与 `(task_id, terminal_seq)` 幂等键的 at-least-once 语义一致）。
    ///
    /// `session_id` 限定扫描范围：durable journal 根目录被所有会话共享，不按父会话
    /// 过滤会把 A 会话的通知投进 B 会话，然后在 B 的消费路径上把 A 的投递标记为
    /// 已消费。
    pub async fn replay_unconsumed_deliveries(
        &self,
        session_id: Option<&str>,
    ) -> Result<(), BackgroundTaskError> {
        for (_, slot) in self.sessions_for(session_id).await? {
            let snapshot = slot
                .snapshot(&journal_target())
                .await
                .map_err(BackgroundTaskError::Journal)?;
            let Some(value) = snapshot.as_ref() else {
                continue;
            };
            let Some(deliveries) = value.get("deliveries").and_then(JsonValue::as_object) else {
                continue;
            };
            let consumed = value
                .get("consumedDeliveries")
                .and_then(JsonValue::as_object);
            for (key, encoded) in deliveries {
                if consumed.is_some_and(|consumed| consumed.contains_key(key)) {
                    continue;
                }
                let notification: BackgroundTaskNotification =
                    serde_json::from_value(encoded.clone()).map_err(|error| {
                        BackgroundTaskError::Journal(format!(
                            "decoding background notification: {error}"
                        ))
                    })?;
                self.enqueue_notification(notification);
            }
        }
        Ok(())
    }

    /// 确认这些通知已被父会话消费（持久化 `consumed` 标记）。
    pub async fn mark_deliveries_consumed(
        &self,
        notifications: &[BackgroundTaskNotification],
    ) -> Result<(), BackgroundTaskError> {
        let mut by_session: HashMap<String, Vec<String>> = HashMap::new();
        for notification in notifications {
            by_session
                .entry(notification.parent_session_id.clone())
                .or_default()
                .push(notification_key(notification));
        }
        for (session_id, keys) in by_session {
            self.commit(&session_id, JournalOp::ConsumeDeliveries { keys })
                .await?;
        }
        Ok(())
    }
}
