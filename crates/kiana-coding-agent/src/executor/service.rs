//! Keep processing local exits while offline. A task is first recorded
//! under a stable ticket, then spawned. Reopening the journal only reads
//! the ledger, never repeats a possibly completed side effect.
use super::*;
use super::{
    journal::{Entry, Files, Journal},
    link::Event,
    tickets::{self, Active},
};
use kiana_session::subagent::result::sha256_hex;

pub(super) struct Supervisor {
    files: Files,
    config: Config,
    user: Arc<DeviceSession>,
    journal: Journal,
    paused: bool,
    active: BTreeMap<String, Active>,
    socket: Option<mpsc::Sender<Frame>>,
    registration_due: u64,
    replay_at: Option<u64>,
    identity_due: u64,
}

impl Supervisor {
    pub fn open(files: Files, config: Config, user: Arc<DeviceSession>) -> Result<Self, String> {
        let owner = sha256_hex(
            format!("{}\0{}\0{}", user.origin, user.account_id, user.device_id).as_bytes(),
        );
        let mut journal = files.load()?;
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
        files.save(&mut journal)?;
        Ok(Self {
            files,
            config,
            user,
            journal,
            paused,
            active: BTreeMap::new(),
            socket: None,
            identity_due: 0,
            registration_due: 0,
            replay_at: None,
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
        let _ = self.config.advertise(&self.user, false).await;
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
                        self.socket=Some(tx);
                        self.journal.online=true;
                        self.registration_due=0;
                        for entry in &mut self.journal.tasks{entry.sent_at=0;}
                        for (id,active) in &mut self.active{
                            active.cards.clear();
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
            || !load_device_session()?.is_some_and(|s| {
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

    async fn tick(&mut self) -> Result<(), String> {
        let now = now_ms();
        if now >= self.identity_due {
            self.verify_user()?;
            self.identity_due = now + 3000;
        }
        let paused = self.files.paused()?;
        if self.paused != paused {
            self.registration_due = 0;
            self.paused = paused;
        }
        if self.journal.online && now >= self.registration_due {
            if self.config.advertise(&self.user, !paused).await.is_err() {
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
                active.cards.clear();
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
                    for update in active.approvals().await {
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
            Frame::TaskDispatch(task) => self.dispatch(task)?,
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
                Ok(WorkMessage::ApprovalDecision {
                    request_id,
                    decision,
                    reason,
                }) => {
                    self.verify_user()?;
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

    fn dispatch(&mut self, task: MeshTaskDispatch) -> Result<(), String> {
        self.verify_user()?;
        let id = task.task_id.clone();
        kiana_core::tracing::info!(
            target: "kiana::executor",
            "executor_dispatch_received task_id={id}"
        );
        if let Some(entry) = self.journal.find(&id) {
            if let Some(active) = self.active.get(&id) {
                stream(&self.socket, &id, active.running());
            } else if entry.expires_at == task.expires_at {
                entry.sent_at = 0;
            }
            kiana_core::tracing::info!(
                target: "kiana::executor",
                "executor_dispatch_duplicate task_id={id} active={}",
                self.active.contains_key(&id)
            );
            return Ok(());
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
            Err("executor_paused")
        } else {
            self.config
                .plan(&task, &self.user.device_id)
                .and_then(|plan| {
                    if self.active.len() >= 4
                        || self.active.values().any(|a| a.project == plan.project())
                    {
                        return Err("project_busy");
                    }
                    plan.reserve(&self.config, &mut entry, &self.journal.owner)?;
                    Ok(plan)
                })
        };
        self.journal.tasks.push(entry);
        self.files.save(&mut self.journal)?;
        let entry = self.journal.tasks.last_mut().ok_or("执行者状态丢失。")?;
        match plan.and_then(|p| p.launch(&self.config, entry)) {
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
                entry.terminal = Some(tickets::reject(id, code));
                self.journal.last_error = Some(code.into());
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
        let Some(tx) = &self.socket else { return };
        let now = now_ms();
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
