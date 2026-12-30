use super::*;

const LIMIT: usize = 3;

impl State {
    pub(super) fn observe_tool(&mut self, packet: &Value) {
        if packet["type"] != "tool_execution_end" || packet["isError"] == true {
            return;
        }
        let data = &packet["result"]["details"];
        let Some(id) = data["taskId"].as_str() else {
            return;
        };
        if matches!(
            packet["toolName"].as_str(),
            Some("wait" | "background_task")
        ) {
            if data["terminal"] == false
                && data["action"] == "wait"
                && self.enabled
                && self.launches.contains(id)
            {
                self.waiting.insert(id.to_owned());
                self.refresh = true;
            }
            if data["terminal"] == true
                && matches!(data["action"].as_str(), Some("wait" | "output"))
            {
                // The running turn has already received this result directly.
                self.launches.remove(id);
                self.waiting.remove(id);
                if self.ready.as_ref().is_some_and(|(task, _)| task == id) {
                    self.ready = None;
                }
            }
            return;
        }
        if packet["toolName"] == "bash"
            && data["outputPath"].is_string()
            && data["chargeSource"].is_string()
        {
            if data["promotedFromTimeout"] == true {
                let seconds = data["timeoutSeconds"].as_f64().unwrap_or_default();
                self.promoted
                    .insert(id.to_owned(), (seconds * 1000.0) as u64);
            }
            if self.enabled {
                self.launches.insert(id.to_owned());
            }
            self.refresh = true;
        }
    }

    pub(super) fn queue_receipt(
        &mut self,
        task: &Record,
        key: &(String, u64),
        source: Option<ChargeSource>,
        finite: bool,
    ) {
        if self.enabled
            && self.launches.contains(&task.task_id)
            && matches!(task.status, Status::Completed | Status::Failed)
            && matches!(
                source,
                Some(ChargeSource::Unknown | ChargeSource::LocalOnly)
            )
            && (self.waiting.remove(&task.task_id) || finite)
        {
            self.launches.remove(&task.task_id);
            self.ready = Some(key.clone());
        }
    }

    pub(in crate::agent_tui) fn reset_conversation(&mut self) {
        let usage = std::mem::take(&mut self.usage);
        *self = Self::default();
        self.usage = usage;
    }

    pub(in crate::agent_tui) fn disable(&mut self) {
        self.cancel.cancel();
        self.enabled = false;
        self.ready = None;
        self.launches.clear();
        self.waiting.clear();
    }

    pub(in crate::agent_tui) fn owns_turn(&self, turn: &str) -> bool {
        self.job
            .as_ref()
            .is_some_and(|(id, job)| id == turn && !job.is_finished())
    }

    pub(in crate::agent_tui) fn enabled(&self) -> bool {
        self.enabled
    }
}

impl Ui {
    fn review_count(&self) -> usize {
        self.background
            .usage
            .get(&self.session.session_id())
            .copied()
            .unwrap_or_default()
    }

    pub(in crate::agent_tui) fn background_setting(&mut self, value: &str) -> Result<(), String> {
        if !self.direct_agent() || self.session.background_task_manager().is_none() {
            return Err("后台任务未开启。".into());
        }
        match value {
            "on" => {
                self.ensure_writable()?;
                self.background.enabled = self.review_count() < LIMIT;
            }
            "off" => self.background.disable(),
            "" => {}
            _ => return Err("/settings background.followUp on | off".into()),
        }
        let left = LIMIT - self.review_count();
        self.notice = match (self.locale, self.background.enabled) {
            (Locale::Chinese, true) => {
                format!("本对话已开启后台结果续办，还可自动处理 {left} 轮，按模型用量计费。")
            }
            (Locale::Chinese, false) => format!("后台结果续办已关闭，本对话剩余 {left} 轮。"),
            (Locale::English, true) => format!(
                "Automatic result review on · {left} turns left in this chat · usage billed"
            ),
            (Locale::English, false) => {
                format!("Automatic result review off · {left} turns left in this chat")
            }
        };
        Ok(())
    }

    pub(in crate::agent_tui) fn background_choice(&self) -> Choice {
        let state = self.locale.text(if self.background.enabled {
            "native.settings.on"
        } else {
            "native.settings.off"
        });
        let (label, detail) = match self.locale {
            Locale::English => (
                "Review background tests and builds",
                "This chat · up to 3 billed turns",
            ),
            Locale::Chinese => (
                "后台测试和编译完成后继续",
                "仅本对话 · 最多 3 轮，按用量计费",
            ),
        };
        Choice::new("background.followUp", label, &format!("{state} · {detail}"))
    }

    pub(in crate::agent_tui) fn review_deadline(&self, now: Instant) -> Option<Instant> {
        self.background.ready.as_ref()?;
        let when = self.last_typed? + dialog::IDLE_HOLD;
        (when > now).then_some(when)
    }

    pub(super) fn can_review(&self) -> bool {
        self.direct_agent()
            && self.session.is_idle()
            && self.idle().is_ok()
            && !self.busy()
            && !self.overlay_open()
            && self.exit_prompt.is_none()
            && self.approval.is_none()
            && self.approvals.cards.is_empty()
            && self.events.pending_ids().is_empty()
            && self.draft.text.is_empty()
            && self.images.is_empty()
            && self.references.is_empty()
            && self.queue.is_empty()
            && self.rejected_steering.is_empty()
            && self
                .last_typed
                .is_none_or(|t| t.elapsed() >= dialog::IDLE_HOLD)
            && !self.bash.mode
            && self.interruption.is_none()
            && !self.retry.ready
            && !self.goal.pending()
            && self.flow.next_deadline(Instant::now()).is_none()
            && !self.session.plan_state().plan_mode
            && !self.session.goal_state().is_live()
            && self.background.job.is_none()
            && self.background.paid.is_empty()
    }

    pub(in crate::agent_tui) fn dispatch_background(&mut self, rpc: &Rpc) -> bool {
        if self.background.ready.is_none() || !self.can_review() {
            return false;
        }
        let Some(key) = self.background.ready.take() else {
            return false;
        };
        if !self.background.enabled
            || self.review_count() >= LIMIT
            || self.ensure_writable().is_err()
            || !self.session.pending_agent_commands().contains(&key)
        {
            return false;
        }
        let used = self.review_count() + 1;
        self.background
            .usage
            .insert(self.session.session_id(), used);
        if used == LIMIT {
            self.background.disable();
        }
        let id = Uuid::new_v4().to_string();
        let sid = self.session.session_id();
        self.events.start(&sid, &id);
        self.notifier.start();
        self.started = Instant::now();
        self.progress = Default::default();
        self.after_abort = None;
        self.retry = Default::default();
        self.idle.touch(Instant::now());
        self.background.cancel = Default::default();
        self.background.job = Some((
            id,
            rpc.review_background(sid, key, self.background.cancel.clone()),
        ));
        self.feed.note(
            false,
            match self.locale {
                Locale::Chinese => format!("正在处理后台结果（自动续办 {}/{LIMIT}）", used),
                Locale::English => format!("Reviewing background results ({}/{LIMIT})", used),
            },
        );
        true
    }

    pub(super) async fn reap_background_turn(&mut self) -> bool {
        if !self
            .background
            .job
            .as_ref()
            .is_some_and(|(_, job)| job.is_finished())
        {
            return false;
        }
        let Some((id, job)) = self.background.job.take() else {
            return false;
        };
        let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
        if let Err(error) = result
            && self.events.active()
            && self.events.turn_id() == id
        {
            for message in self.events.fail(&error) {
                self.feed.update(
                    message["method"].as_str().unwrap_or_default(),
                    &message["params"],
                );
            }
            self.background.disable();
            self.notifier.finish(&self.session, true);
        }
        true
    }

    pub(in crate::agent_tui) async fn stop_background_review(&mut self) {
        if let Some((_, mut job)) = self.background.job.take() {
            self.background.cancel.cancel();
            self.session.request_abort();
            if tokio::time::timeout(Duration::from_millis(750), &mut job)
                .await
                .is_err()
            {
                job.abort();
                drop(job.await);
            }
        }
    }
}
