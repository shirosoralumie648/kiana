//! Keep processing local exits while offline. A task is first recorded
//! under a stable ticket, then spawned. Reopening the journal only reads
//! the ledger, never repeats a possibly completed side effect.
use super::*;
use super::{
    journal::{ApprovalOutbox, Entry, Files, Journal},
    link::Event,
    readiness::{self, Report},
    tickets::{self, Active},
};
use kiana_session::subagent::result::sha256_hex;

mod approval;
use approval::legacy_projection;

pub(super) struct Supervisor {
    files: Files,
    config: Config,
    user: Arc<DeviceSession>,
    journal: Journal,
    approvals: ApprovalOutbox,
    approvals_due: u64,
    approval_peers: std::collections::BTreeSet<String>,
    paused: bool,
    active: BTreeMap<String, Active>,
    socket: Option<mpsc::Sender<Frame>>,
    registration_due: u64,
    replay_at: Option<u64>,
    identity_due: u64,
    readiness: Report,
    refresh_due: u64,
    readiness_due: u64,
}

impl Supervisor {
    pub fn open(
        files: Files,
        config: Config,
        user: Arc<DeviceSession>,
        readiness: Report,
    ) -> Result<Self, String> {
        let owner = sha256_hex(
            format!("{}\0{}\0{}", user.origin, user.account_id, user.device_id).as_bytes(),
        );
        let mut journal = files.load()?;
        let mut approvals = files.load_approvals(&owner).map_err(|e| e.to_string())?;
        approvals.prune_expired(now_ms());
        files
            .save_approvals(&approvals)
            .map_err(|e| e.to_string())?;
        if journal.owner != owner {
            journal = Journal {
                owner,
                ..Default::default()
            };
        }
        let mut interrupted = 0usize;
        for entry in &mut journal.tasks {
            if entry.terminal.is_none() {
                entry.terminal = Some(tickets::verdict(&config, entry, Some("interrupted")));
                journal.last_error = Some("interrupted_check_work_ledger".into());
                interrupted += 1;
            }
        }
        if interrupted > 0 {
            kiana_core::tracing::warn!(
                target: "kiana::executor",
                "executor_interrupted_tasks count={interrupted}"
            );
        }
        let paused = files.paused()?;
        files.begin()?;
        journal.online = false;
        journal.projects = config.projects.keys().cloned().collect();
        journal.model = readiness.model.clone();
        journal.ready = Some(readiness.ready());
        journal.reason = readiness.reason().map(str::to_owned);
        files.save(&mut journal)?;
        let now = now_ms();
        Ok(Self {
            files,
            config,
            user,
            journal,
            approvals,
            approvals_due: 0,
            approval_peers: std::collections::BTreeSet::new(),
            paused,
            active: BTreeMap::new(),
            socket: None,
            identity_due: 0,
            registration_due: 0,
            replay_at: None,
            readiness,
            refresh_due: 0,
            readiness_due: now + 5_000,
        })
    }

    pub async fn run(&mut self) -> Result<(), String> {
        let (events, mut input) = mpsc::channel(128);
        let transport = tokio::spawn(link::drive(self.user.clone(), events));
        let result = self.serve(&mut input).await;
        // On explicit shutdown, make a best effort to return interrupted
        // receipts. Lost ACKs are safe to retry on the next start.
        let ids: Vec<_> = self.active.keys().cloned().collect();
        if !ids.is_empty() {
            kiana_core::tracing::info!(
                target: "kiana::executor",
                "executor_shutdown active={}",
                ids.len()
            );
        }
        for id in ids {
            let _ = self.finish(&id, Some("interrupted")).await;
        }
        self.flush();
        let _ = self
            .config
            .advertise(&self.user, false, self.readiness.reason())
            .await;
        transport.abort();
        let _ = transport.await;
        self.journal.online = false;
        self.files.save(&mut self.journal)?;
        result
    }

    async fn serve(&mut self, input: &mut mpsc::Receiver<Event>) -> Result<(), String> {
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let interrupt = tokio::signal::ctrl_c();
        tokio::pin!(interrupt);
        loop {
            tokio::select! {
                _=&mut interrupt=>break,
                _=tick.tick()=>{
                    if self.files.stopping()? {break;}
                    self.tick().await?;
                }
                event=input.recv()=>match event{
                    Some(Event::Offline)=>{
                        self.socket=None;
                        self.approval_peers.clear();
                        self.journal.online=false;
                        self.journal.last_error=Some("relay_disconnected".into());
                        self.files.save(&mut self.journal)?;
                        kiana_core::tracing::warn!(
                            target: "kiana::executor",
                            "executor_disconnected error=relay_disconnected active={}",
                            self.active.len()
                        );
                    }
                    Some(Event::Online(tx))=>{
                        self.replay_at = None;
                        self.approvals_due = 0;
                        self.approval_peers.clear();
                        self.socket=Some(tx);
                        self.journal.online=true;
                        self.registration_due=0;
                        for entry in &mut self.journal.tasks{entry.sent_at=0;}
                        for (id,active) in &mut self.active{
                            active.sent_cards.clear();
                            stream(&self.socket,id,active.running());
                        }
                        self.files.save(&mut self.journal)?;
                        self.flush();
                        kiana_core::tracing::info!(
                            target: "kiana::executor",
                            "executor_connected active={}",
                            self.active.len()
                        );
                    }
                    Some(Event::Received(frame))=>self.on_frame(*frame).await?,
                    None=>return Err("登录已过期，请重新登录。".into()),
                }
            }
        }
        Ok(())
    }

    fn verify_user(&self) -> Result<(), String> {
        if self.user.expires_at_ms <= now_ms()
            || !load_device_session()
                .map_err(|e| e.to_string())?
                .is_some_and(|s| {
                    s.device_id == self.user.device_id
                        && s.origin == self.user.origin
                        && s.account_id == self.user.account_id
                        && s.access_token() == self.user.access_token()
                })
        {
            return Err("登录信息已变更，本机执行者已停止。".into());
        }
        Ok(())
    }

    /// 重新检查模型、凭据和允许目录；启动时发现的沙箱问题保留到重启执行者。
    async fn recheck_readiness(&mut self) -> Result<(), String> {
        let mut report = readiness::recheck(&self.config).await;
        if let Some(sandbox) = self
            .readiness
            .problems
            .iter()
            .find(|problem| problem.code == kiana_pm_core::reasons::SANDBOX_FAILED)
        {
            report.problems.push(sandbox.clone());
        }
        report.problems.sort_by_key(|problem| match problem.code {
            kiana_pm_core::reasons::MODEL_AUTH_FAILED | kiana_pm_core::reasons::NO_MODEL => 0,
            kiana_pm_core::reasons::SANDBOX_FAILED => 1,
            _ => 2,
        });
        self.apply_readiness(report)
    }

    fn apply_readiness(&mut self, report: Report) -> Result<(), String> {
        let changed = self.readiness != report;
        let model_changed = self.journal.model != report.model;
        self.journal.model = report.model.clone();
        self.journal.ready = Some(report.ready());
        self.journal.reason = report.reason().map(str::to_owned);
        self.readiness = report;
        if changed {
            self.registration_due = 0;
            self.files.save(&mut self.journal)?;
        } else if model_changed {
            self.files.save(&mut self.journal)?;
        }
        Ok(())
    }

    async fn tick(&mut self) -> Result<(), String> {
        let now = now_ms();
        self.prune_approvals(now)?;
        if now >= self.identity_due {
            self.verify_user()?;
            self.identity_due = now + 3000;
        }
        // 新登记的项目无需重启执行者：定期重扫登记，变化后重新上报能力。
        if now >= self.refresh_due {
            self.refresh_due = now + 2_000;
            if let Ok(true) = self.config.refresh() {
                let names: Vec<_> = self.config.projects.keys().cloned().collect();
                if names != self.journal.projects {
                    self.journal.projects = names;
                    self.registration_due = 0;
                    self.files.save(&mut self.journal)?;
                }
            }
        }
        // 模型、凭据或允许目录变化后自动更新就绪状态，无需重启。
        if now >= self.readiness_due {
            self.readiness_due = now + 5_000;
            self.recheck_readiness().await?;
        }
        let paused = self.files.paused()?;
        if self.paused != paused {
            self.registration_due = 0;
            self.paused = paused;
        }
        if self.journal.online && now >= self.registration_due {
            if self
                .config
                .advertise(&self.user, !paused, self.readiness.reason())
                .await
                .is_err()
            {
                self.journal.last_error = Some("executor_registration_failed".into());
                self.registration_due = now + 10_000;
                kiana_core::tracing::warn!(
                    target: "kiana::executor",
                    "executor_register_retry error=executor_registration_failed retry_ms=10000 paused={paused}"
                );
            } else {
                self.registration_due = u64::MAX;
                kiana_core::tracing::info!(
                    target: "kiana::executor",
                    "executor_registered paused={paused}"
                );
            }
            self.files.save(&mut self.journal)?;
        }
        // A controlling peer may go offline while the executor remains
        // connected. Re-publish outstanding cards with the same request
        // IDs only after delivery failure. Never synthesize a new Ask.
        if self.replay_at.is_some_and(|due| now >= due) {
            self.replay_at = None;
            for (id, active) in &mut self.active {
                stream(&self.socket, id, active.running());
                active.sent_cards.clear();
            }
            kiana_core::tracing::info!(
                target: "kiana::executor",
                "executor_replay_cards active={}",
                self.active.len()
            );
        }
        let mut done = Vec::new();
        for (id, active) in &mut self.active {
            match active.child.try_wait() {
                Ok(Some(_)) => done.push((id.clone(), None)),
                Err(_) => done.push((id.clone(), Some("worker_wait_failed"))),
                Ok(None) if now >= active.expires => done.push((id.clone(), Some("expired"))),
                Ok(None) if self.socket.is_some() => {
                    for mut update in active.approvals().await {
                        legacy_projection(&mut update, self.approval_peers.contains(id));
                        stream(&self.socket, id, update);
                    }
                }
                _ => {}
            }
        }
        for (id, reason) in done {
            self.finish(&id, reason).await?;
        }
        self.flush();
        if now.saturating_sub(self.journal.updated_at) >= 10_000 {
            self.files.save(&mut self.journal)?;
        }
        Ok(())
    }

    async fn on_frame(&mut self, frame: Frame) -> Result<(), String> {
        match frame {
            Frame::TaskDispatch(task) => self.dispatch(task).await?,
            Frame::TaskCancel { task_id } => self.finish(&task_id, Some("cancelled")).await?,
            Frame::StreamChunk { task_id, content } => match WorkMessage::parse(&content) {
                Ok(WorkMessage::TaskAck {}) => {
                    if let Some(entry) = self.journal.find(&task_id)
                        && entry.terminal.is_some()
                        && !entry.acknowledged
                    {
                        entry.acknowledged = true;
                        self.files.save(&mut self.journal)?;
                        kiana_core::tracing::info!(
                            target: "kiana::executor",
                            "executor_task_ack task_id={task_id}"
                        );
                    }
                }
                Ok(
                    message @ (WorkMessage::ApprovalCapabilityProbeV2 {}
                    | WorkMessage::ApprovalReceiptAckV2 { .. }
                    | WorkMessage::ApprovalPresenceQuery { .. }
                    | WorkMessage::ApprovalDecisionV2 { .. }),
                ) => {
                    self.approval_message(&task_id, message).await?;
                }
                Ok(WorkMessage::ApprovalDecision {
                    request_id,
                    decision,
                    reason,
                }) => {
                    self.verify_user()?;
                    if self
                        .journal
                        .tasks
                        .iter()
                        .find(|e| e.task_id == task_id)
                        .is_none_or(|e| e.expires_at <= self.approvals.watermark)
                    {
                        return Ok(());
                    }
                    // A downgrade or delayed legacy frame must not bypass a recorded V2 decision.
                    if self
                        .approvals
                        .receipts
                        .iter()
                        .any(|r| r.task_id == task_id && r.request_id == request_id)
                    {
                        return Ok(());
                    }
                    match self.active.get(&task_id) {
                        Some(active) => {
                            if active.decide(&request_id, decision, reason).await {
                                kiana_core::tracing::info!(
                                    target: "kiana::executor",
                                    "executor_approval_decided task_id={task_id} request_id={request_id} decision={decision:?} applied=true"
                                );
                            } else {
                                self.journal.last_error = Some("approval_not_pending".into());
                                self.files.save(&mut self.journal)?;
                                kiana_core::tracing::warn!(
                                    target: "kiana::executor",
                                    "executor_approval_decided task_id={task_id} request_id={request_id} decision={decision:?} applied=false error=approval_not_pending"
                                );
                            }
                        }
                        None => {
                            kiana_core::tracing::warn!(
                                target: "kiana::executor",
                                "executor_approval_decided task_id={task_id} request_id={request_id} decision={decision:?} applied=false error=no_active_task"
                            );
                        }
                    }
                }
                _ => {}
            },
            Frame::ControlError { code, .. } => {
                let mut replay_scheduled = false;
                if code == "device_offline" && !self.active.is_empty() {
                    self.replay_at.get_or_insert(now_ms() + 3000);
                    replay_scheduled = true;
                }
                self.journal.last_error = Some("relay_delivery_pending".into());
                self.files.save(&mut self.journal)?;
                kiana_core::tracing::warn!(
                    target: "kiana::executor",
                    "executor_delivery_pending code={code} active={} replay_scheduled={replay_scheduled}",
                    self.active.len()
                );
            }
            _ => {}
        }
        self.flush();
        Ok(())
    }

    async fn dispatch(&mut self, task: MeshTaskDispatch) -> Result<(), String> {
        self.verify_user()?;
        let id = task.task_id.clone();
        kiana_core::tracing::info!(
            target: "kiana::executor",
            "executor_dispatch_received task_id={id}"
        );
        if let Some(index) = self.journal.tasks.iter().position(|e| e.task_id == id) {
            if let Some(active) = self.active.get(&id) {
                log_duplicate(&id, true);
                stream(&self.socket, &id, active.running());
                return Ok(());
            }
            // 因设备未就绪被拒绝的派工可以在修复后重新检查、再次接单；
            // 其它已拒绝或已完成的派工保持幂等。
            let rejected_not_ready = matches!(
                &self.journal.tasks[index].terminal,
                Some(Frame::TaskResult {
                    error_message: Some(error),
                    ..
                }) if kiana_pm_core::reasons::not_ready_reason(error).is_some()
            );
            if rejected_not_ready {
                self.journal.tasks.remove(index);
            } else {
                if self.journal.tasks[index].expires_at == task.expires_at {
                    self.journal.tasks[index].sent_at = 0;
                }
                log_duplicate(&id, false);
                return Ok(());
            }
        }
        if !self.journal.room() {
            if let Some(tx) = &self.socket {
                let _ = tx.try_send(tickets::reject(id.clone(), "outbox_full"));
            }
            kiana_core::tracing::warn!(
                target: "kiana::executor",
                "executor_dispatch_rejected task_id={id} error=outbox_full"
            );
            return Ok(());
        }
        let mut entry = Entry {
            task_id: id.clone(),
            ticket_id: None,
            project: None,
            expires_at: task.expires_at,
            terminal: None,
            acknowledged: false,
            sent_at: 0,
        };
        let plan = if self.files.paused()? || self.files.stopping()? {
            Err("executor_paused".to_owned())
        } else {
            // 接单前再查一次：凭据过期或模型被删时拒绝接单，让管家换设备。
            self.recheck_readiness().await?;
            if let Some(reason) = self.readiness.reason() {
                Err(kiana_pm_core::reasons::not_ready_code(reason))
            } else {
                self.config
                    .plan(&task, &self.user.device_id)
                    .map_err(str::to_owned)
                    .and_then(|plan| {
                        if self.active.len() >= 4
                            || self.active.values().any(|a| a.project == plan.project())
                        {
                            return Err("project_busy".to_owned());
                        }
                        plan.reserve(&self.config, &mut entry, &self.journal.owner)
                            .map_err(str::to_owned)?;
                        Ok(plan)
                    })
            }
        };
        self.journal.tasks.push(entry);
        self.files.save(&mut self.journal)?;
        let entry = self.journal.tasks.last_mut().ok_or("执行者状态丢失。")?;
        match plan.and_then(|p| p.launch(&self.config, entry).map_err(str::to_owned)) {
            Ok(job) => {
                kiana_core::tracing::info!(
                    target: "kiana::executor",
                    "executor_dispatch_accepted task_id={id} ticket_id={} project={}",
                    job.ticket,
                    job.project
                );
                stream(&self.socket, &id, job.running());
                self.active.insert(id, job);
            }
            Err(code) => {
                kiana_core::tracing::warn!(
                    target: "kiana::executor",
                    "executor_dispatch_rejected task_id={id} error={code}"
                );
                entry.terminal = Some(tickets::reject(id, &code));
                self.journal.last_error = Some(code);
                self.files.save(&mut self.journal)?;
            }
        }
        Ok(())
    }

    async fn finish(&mut self, id: &str, reason: Option<&str>) -> Result<(), String> {
        let Some(mut active) = self.active.remove(id) else {
            return Ok(());
        };
        if reason.is_some() {
            let _ = active.child.kill().await;
        }
        for card in active.cards {
            stream(
                &self.socket,
                id,
                WorkMessage::ApprovalClosed {
                    request_id: card.request_id,
                },
            );
        }
        if let Some(entry) = self.journal.find(id) {
            let frame = tickets::verdict(&self.config, entry, reason);
            let error = match &frame {
                Frame::TaskResult { error_message, .. } => error_message.clone(),
                _ => None,
            };
            entry.terminal = Some(frame);
            let log_error = error.clone();
            if error.is_some() {
                self.journal.last_error = error;
            }
            self.files.save(&mut self.journal)?;
            match log_error {
                Some(error) => kiana_core::tracing::warn!(
                    target: "kiana::executor",
                    "executor_task_finished task_id={id} error={error}"
                ),
                None => kiana_core::tracing::info!(
                    target: "kiana::executor",
                    "executor_task_finished task_id={id}"
                ),
            }
        }
        Ok(())
    }

    fn flush(&mut self) {
        let now = now_ms();
        self.flush_approvals(now);
        let Some(tx) = &self.socket else { return };
        let mut resent = 0usize;
        for entry in &mut self.journal.tasks {
            if entry.waiting()
                && now.saturating_sub(entry.sent_at) >= 5_000
                && let Some(frame) = &entry.terminal
                && tx.try_send(frame.clone()).is_ok()
            {
                entry.sent_at = now;
                resent += 1;
            }
        }
        if resent > 0 {
            kiana_core::tracing::info!(
                target: "kiana::executor",
                "executor_result_resend count={resent}"
            );
        }
    }
}

fn stream(socket: &Option<mpsc::Sender<Frame>>, id: &str, update: WorkMessage) {
    if let Some(tx) = socket
        && let Ok(frame) = update.frame(id)
    {
        let _ = tx.try_send(frame);
    }
}

fn log_duplicate(id: &str, active: bool) {
    kiana_core::tracing::info!(
        target: "kiana::executor",
        "executor_dispatch_duplicate task_id={id} active={active}"
    );
}
