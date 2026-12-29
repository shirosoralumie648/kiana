//! 一个个人档案只允许一个调度器持有 `teams.engine.lock`。界面可同时读取进度和提交变更。
//!
//! 调度器在更新团队文件时领取任务，释放文件写锁后才调用模型。返回结果时重新读取团队，
//! 按任务、步骤和尝试次数核对归属。取消或重试后的旧答复即使到达，也不能覆盖新一轮。
//! 调度器退出或接管中断的工作时标记失败，保留人工重试的选择，避免重复调用外部服务。
use super::*;
use futures::FutureExt;
use std::{cell::RefCell, panic::AssertUnwindSafe, rc::Rc};
use tokio::{sync::Notify, task::JoinSet, time::Instant};

#[derive(Clone)]
pub struct Office {
    session: AgentSession,
    pub(super) root: PathBuf,
    changed: Rc<Notify>,
    snapshots: Rc<RefCell<snapshot::Snapshots>>,
    diagnostic: Rc<RefCell<Option<String>>>,
}

#[derive(Clone, Debug, PartialOrd, Ord, PartialEq, Eq)]
pub(super) enum Job {
    Stage(String, usize, u32),
    Source(String, usize, u32),
    Talk(String),
}
type Completion = (Job, Result<model::Answer>);

impl Job {
    /// 步骤重试会复用下标，必须同时核对 attempt。成员对话则由独立的 turn id 标识。
    fn live(&self, b: &Board) -> bool {
        match self {
            Job::Stage(id, i, attempt) => b
                .run(id)
                .ok()
                .and_then(|r| r.stages.get(*i))
                .is_some_and(|s| s.attempt == *attempt && s.phase == Phase::Working),
            Job::Source(id, i, attempt) => b.run(id).ok().is_some_and(|r| {
                r.stages.get(*i).is_some_and(|s| {
                    s.attempt == *attempt
                        && s.phase == Phase::Queued
                        && r.source_writing.step == s.id
                }) && r.source_writing.extracting
            }),
            Job::Talk(id) => b
                .turns
                .iter()
                .any(|t| t.id == *id && t.state == TurnState::Working),
        }
    }

    fn finish(&self, b: &mut Board, result: Result<model::Answer>) -> Result<()> {
        if !self.live(b) {
            return Ok(());
        }
        match self {
            Job::Stage(id, i, _) => {
                let r = b.run_mut(id)?;
                if let Err(e) = result.and_then(|a| {
                    r.deliver_with_evidence(*i, a.text, a.tokens, &a.decision, a.evidence)
                }) {
                    r.failed(*i, &e);
                }
            }
            Job::Source(id, i, _) => {
                let r = b.run_mut(id)?;
                match result {
                    Ok(a) => {
                        if let Err(e) = r.source_extracted(*i, &a.text) {
                            r.source_failed(*i, &e);
                        }
                    }
                    Err(e) => r.source_failed(*i, &e),
                }
            }
            Job::Talk(id) => {
                let i = b
                    .turns
                    .iter()
                    .position(|t| t.id == *id)
                    .ok_or("消息已删除。")?;
                let t = &b.turns[i];
                let current = b.turn_key(t).ok().as_ref() == Some(&t.key);
                let row = &mut b.turns[i];
                if !current {
                    row.state = TurnState::Failed;
                    row.answer =
                        if matches!(row.planning, Some(PlanningScope::Checkpoint { .. })) {
                            "任务进展已变化，请核对最新状态后重问。"
                        } else {
                            "成员配置已变化，请重新发送。"
                        }
                        .into();
                } else {
                    match result {
                        Ok(a) => {
                            row.state = TurnState::Done;
                            row.answer = a.text;
                            row.proposal = a.proposal;
                            row.suggestion = a.suggestion;
                            row.tokens = a.tokens;
                        }
                        Err(e) => {
                            row.state = TurnState::Failed;
                            row.answer = short(&e, 1024);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) fn interrupt_message(job: &Job, b: &Board) -> &'static str {
    match job {
        Job::Source(id, ..)
            if b.run(id)
                .is_ok_and(|r| r.source_writing.tries >= source_writing::MAX_TRIES) =>
        {
            "工作台已中断，资料要点提取已中止且次数已用完，请手动重试。"
        }
        Job::Source(..) => "工作台已中断，资料要点提取已中止，下次会自动重试。",
        _ => "工作台已中断，未自动重跑。请检查后决定是否重试。",
    }
}

impl Board {
    fn in_flight(&self) -> Vec<Job> {
        let mut jobs = vec![];
        for r in &self.runs {
            for (i, s) in r.stages.iter().enumerate() {
                if s.phase == Phase::Working {
                    jobs.push(Job::Stage(r.id.clone(), i, s.attempt));
                }
                if r.source_writing.extracting
                    && s.id == r.source_writing.step
                    && s.phase == Phase::Queued
                {
                    jobs.push(Job::Source(r.id.clone(), i, s.attempt));
                }
            }
        }
        for t in &self.turns {
            if t.state == TurnState::Working {
                jobs.push(Job::Talk(t.id.clone()));
            }
        }
        jobs
    }

    fn needs_tick(&self, root: &Path, slots: usize) -> bool {
        (slots > 0 && self.turns.iter().any(|t| t.state == TurnState::Queued))
            || self.runs.iter().any(|r| {
                !r.cancelled
                    && r.stages.iter().enumerate().any(|(i, s)| {
                        (r.ready(i) && (slots > 0 || !r.flow.steps[i].project.is_empty()))
                            || (s.phase == Phase::Project && r.project_changed(root, i))
                            || (slots > 0 && r.source_extract_needed(i))
                    })
            })
    }

    pub(super) fn claim(
        &mut self,
        root: &Path,
        slots: usize,
    ) -> Result<Vec<(Job, model::Request)>> {
        let mut claimed = vec![];
        for i in 0..self.turns.len() {
            if claimed.len() == slots {
                break;
            }
            if self.turns[i].state != TurnState::Queued {
                continue;
            }
            let row = &self.turns[i];
            let job = Job::Talk(row.id.clone());
            let request = self.chat(row);
            self.turns[i].state = TurnState::Working;
            match request {
                Ok(req) => claimed.push((job, req)),
                Err(e) => job.finish(self, Err(e))?,
            }
        }
        for r in &mut self.runs {
            if r.cancelled {
                continue;
            }
            for i in 0..r.stages.len() {
                if r.stages[i].phase == Phase::Project {
                    if let Err(reason) = r.advance_project(root, i) {
                        r.failed(i, &reason);
                    }
                    continue;
                }
                let text_only = r.flow.steps[i].project.is_empty();
                if r.source_extract_needed(i) {
                    if claimed.len() == slots {
                        continue;
                    }
                    match r.source_begin(i) {
                        Ok(()) => match r.source_request(i) {
                            Ok(req) => claimed
                                .push((Job::Source(r.id.clone(), i, r.stages[i].attempt), req)),
                            Err(e) => r.source_failed(i, &e),
                        },
                        Err(e) => r.source_failed(i, &e),
                    }
                    continue;
                }
                if !r.ready(i) {
                    r.note_agreement_block(i);
                    continue;
                }
                if text_only && claimed.len() == slots {
                    continue;
                }
                r.start(i)?;
                if text_only {
                    match r.draft(i) {
                        Ok(req) => {
                            claimed.push((Job::Stage(r.id.clone(), i, r.stages[i].attempt), req))
                        }
                        Err(e) => r.failed(i, &e),
                    }
                }
            }
        }
        Ok(claimed)
    }
}

impl Office {
    pub(crate) fn new(session: AgentSession, root: PathBuf) -> Self {
        Self {
            session,
            root,
            changed: Rc::new(Notify::new()),
            snapshots: Rc::default(),
            diagnostic: Rc::default(),
        }
    }

    /// Start a personal conversation even if the optional team file is
    /// unreadable. Never use this empty in-memory view for mutations.
    pub fn initial_board(&self) -> Rc<Board> {
        self.board().unwrap_or_else(|reason| {
            *self.diagnostic.borrow_mut() = Some(reason);
            Rc::new(Board::empty(String::new()))
        })
    }

    pub fn board(&self) -> Result<Rc<Board>> {
        self.ensure_home()?;
        self.snapshots.borrow_mut().read(&self.root)
    }

    fn ensure_home(&self) -> Result<()> {
        ensure(
            self.session.on_pm_home()
                && self.session.with_session_manager_mut(|manager| {
                    portfolio::desk_root(manager).as_ref() == Some(&self.root)
                }),
            "请先回到个人 Work 首页。",
        )
    }

    pub fn diagnostic(&self) -> Option<String> {
        self.diagnostic.borrow().clone()
    }

    pub fn view(&self) -> Result<Value> {
        let mut view = self.board()?.view();
        view["templates"] = json!(templates());
        view["diagnostic"] = json!(self.diagnostic());
        Ok(view)
    }

    fn has_model(&self) -> bool {
        crate::readonly_commands::selected_model_id(&self.session).is_some()
    }

    pub fn apply(&self, change: Change) -> Result<String> {
        self.ensure_home()?;
        // Reject a new interactive request before it consumes an attempt.
        // Existing schedules, local CLI submissions and approved follow-on
        // steps can wait for a model without blocking project receipts.
        let configured = self.has_model();
        let id = Board::update(&self.root, Some(change.revision), |board| {
            if !configured && board.requires_model(&change.command)? {
                return Err("请先选择模型。文字任务需要可用的模型。".into());
            }
            board.apply(&self.root, change.command)
        })?;
        self.changed.notify_one();
        Ok(id)
    }

    /// Invited visitors cannot choose steps or members, enqueue project work,
    /// change schedules, or use another flow after the invitation is issued.
    pub fn start_shared(
        &self,
        revision: u64,
        invited: &Team,
        flow: &str,
        goal: &str,
        visitor: &str,
    ) -> Result<String> {
        self.ensure_home()?;
        ensure(self.has_model(), "请让工作台所有者先选择模型。")?;
        let id = Board::update(&self.root, Some(revision), |b| {
            let team = b.team(&invited.id)?;
            let f = team.flow(flow)?;
            ensure(
                team == invited
                    && f.trigger == Trigger::Manual
                    && f.steps.iter().all(|s| s.project.is_empty())
                    && text(goal, 4096)
                    && label(visitor, 96),
                "协作范围已失效。",
            )?;
            let key = b.apply(
                &self.root,
                Action::Start {
                    team: invited.id.clone(),
                    flow: flow.into(),
                    goal: goal.into(),
                },
            )?;
            b.run_mut(&key)?.origin = format!("协作邀请 · {visitor}");
            Ok(key)
        })?;
        self.changed.notify_one();
        Ok(id)
    }

    fn interrupt(&self) -> Result<()> {
        if !Board::read(&self.root)?.in_flight().is_empty() {
            Board::update(&self.root, None, |b| {
                for job in b.in_flight() {
                    let message = interrupt_message(&job, b);
                    job.finish(b, Err(message.into()))?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    // 锁外检查只用来跳过过期结果。等待文件锁期间用户仍可取消，finish 必须在锁内重查。
    fn commit(&self, job: Job, answer: Result<model::Answer>) -> Result<()> {
        if job.live(&Board::read(&self.root)?)
            && let Err(e) = Board::update(&self.root, None, |b| job.finish(b, answer))
        {
            Board::update(&self.root, None, |b| {
                job.finish(b, Err(format!("结果未能保存 · {e}")))
            })?;
        }
        Ok(())
    }

    fn tick(
        &self,
        active: &mut BTreeMap<Job, CancellationToken>,
        tasks: &mut JoinSet<Completion>,
        check_triggers: bool,
    ) -> Result<()> {
        let snapshot = self.board()?;
        for (job, cancel) in active.iter() {
            if !job.live(&snapshot) {
                cancel.cancel();
            }
        }
        snapshot.admission()?;
        let local = chrono::Local::now();
        // 先在副本上试算，空闲时不争抢写锁。进入写锁后用相同时间在最新状态上重算。
        let due = check_triggers
            && !snapshot.clocks.is_empty()
            && (*snapshot).clone().fire(&self.root, local);
        let slots = if self.has_model() {
            MAX_JOBS.saturating_sub(active.len())
        } else {
            0
        };
        if !due && !snapshot.needs_tick(&self.root, slots) {
            return Ok(());
        }
        let work = Board::update(&self.root, None, |b| {
            b.admission()?;
            if due {
                b.fire(&self.root, local);
            }
            b.claim(&self.root, slots)
        })?;
        for (job, request) in work {
            let token = CancellationToken::new();
            active.insert(job.clone(), token.clone());
            let session = self.session.clone();
            tasks.spawn_local(async move {
                let run = AssertUnwindSafe(Box::pin(request.execute(&session, token.clone())))
                    .catch_unwind();
                let answer = tokio::select! {
                    biased;
                    _=token.cancelled()=>Err("已取消。".into()),
                    result=tokio::time::timeout(Duration::from_secs(600),run)=>match result{
                        Ok(Ok(answer))=>answer,
                        Ok(Err(_))=>Err("成员执行中断。".into()),
                        Err(_)=>{token.cancel();Err("单次模型请求超过十分钟。".into())}
                    },
                };
                (job, answer)
            });
        }
        Ok(())
    }

    async fn run(&self, stop: CancellationToken) -> Result<()> {
        let _owner =
            FileLock::try_acquire_exclusive(directory(&self.root).join("teams.engine.lock"))
                .map_err(error)?
                .ok_or("另一工作台正在运行这个团队。")?;
        self.interrupt()?;
        let mut tasks = JoinSet::<Completion>::new();
        let mut active = BTreeMap::new();
        let mut next = Instant::now();
        while !stop.is_cancelled() {
            let check_triggers = Instant::now() >= next;
            if check_triggers {
                next = Instant::now() + Duration::from_secs(3);
            }
            let result = self.tick(&mut active, &mut tasks, check_triggers);
            *self.diagnostic.borrow_mut() = result.err();
            tokio::select! {
                biased;
                _=stop.cancelled()=>break,
                Some(result)=tasks.join_next(), if !tasks.is_empty()=>{
                    let (job,answer)=result.map_err(|_|"成员任务意外中断。")?;
                    active.remove(&job);
                    self.commit(job,answer)?;
                }
                _=self.changed.notified()=>{},
                _=tokio::time::sleep(Duration::from_millis(750))=>{},
            }
        }
        for cancel in active.values() {
            cancel.cancel();
        }
        tasks.shutdown().await;
        self.interrupt()
    }

    /// 与所属 AgentSession 共用 LocalSet。存储故障只影响团队调度，个人首页仍可用。
    /// 每次重试都重新争取档案的独占锁，收到停止信号后不再重试。
    pub async fn serve(&self, stop: CancellationToken) {
        while !stop.is_cancelled() {
            if let Err(e) = self.run(stop.clone()).await {
                *self.diagnostic.borrow_mut() = Some(e);
                // A repaired team file can become available while the PM
                // remains open. Never bypass the exclusive engine lock.
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_writing_waits_without_a_model_but_projects_can_advance() {
        let desk = tempfile::tempdir().unwrap();
        let site = tempfile::tempdir().unwrap();
        let root = desk.path();
        super::super::super::prepare(root).unwrap();
        portfolio::link(root, site.path(), "demo").unwrap();
        let mut board = Board::read(root).unwrap();
        let mut team = templates().remove(0);
        team.projects.push("demo".into());
        team.roles[0].tools = vec!["read".into()];
        board.teams.push(team.clone());
        let writing = Action::Start {
            team: team.id.clone(),
            flow: team.flows[0].id.clone(),
            goal: "安排分工".into(),
        };
        assert!(board.requires_model(&writing).unwrap());
        board.apply(root, writing).unwrap();
        assert!(!board.needs_tick(root, 0));
        let site_task = Action::Assign {
            team: team.id.clone(),
            role: team.roles[0].id.clone(),
            goal: "查看说明文件".into(),
            review: true,
            project: "demo".into(),
            checks: vec!["file:README.md exists".into()],
        };
        assert!(!board.requires_model(&site_task).unwrap());
        board.apply(root, site_task).unwrap();
        assert!(board.needs_tick(root, 0));
        assert!(board.claim(root, 0).unwrap().is_empty());
        assert_eq!(board.runs[1].stages[0].phase, Phase::Project);
        assert_eq!(board.runs[0].stages[0].phase, Phase::Queued);
        assert_eq!(board.runs[0].stages[0].attempt, 0);
        assert!(board.needs_tick(root, 1));
        assert_eq!(board.claim(root, 1).unwrap().len(), 1);
        assert_eq!(board.runs[0].stages[0].attempt, 1);
    }
}
