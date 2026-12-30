use super::*;
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Queued,
    Working,
    Project,
    Review,
    Done,
    Failed,
    Cancelled,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Running,
    Waiting,
    Paused,
    Completed,
    Failed,
    Cancelled,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Delivery {
    pub attempt: u32,
    pub at: u64,
    pub text: String,
    pub edited: Option<String>,
    pub ticket: Option<String>,
    pub author: String,
    pub decision: String,
    pub tokens: u64,
    pub superseded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
}
impl Delivery {
    pub fn content(&self) -> &str {
        self.edited.as_deref().unwrap_or(&self.text)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Stage {
    pub id: String,
    pub phase: Phase,
    pub attempt: u32,
    pub started: Option<u64>,
    pub ticket: Option<String>,
    pub feedback: String,
    pub problem: String,
    pub deliveries: Vec<Delivery>,
}

impl Stage {
    pub(super) fn pending(id: &str) -> Self {
        Self {
            id: id.into(),
            phase: Phase::Queued,
            attempt: 0,
            started: None,
            ticket: None,
            feedback: String::new(),
            problem: String::new(),
            deliveries: vec![],
        }
    }

    pub fn output(&self) -> Option<&Delivery> {
        self.deliveries
            .last()
            .filter(|x| !x.superseded && x.attempt == self.attempt)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Event {
    pub at: u64,
    pub step: String,
    pub note: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Run {
    pub id: String,
    pub team: String,
    pub team_name: String,
    pub brief: String,
    pub roles: Vec<Role>,
    pub flow: Flow,
    pub goal: String,
    pub origin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    pub created: u64,
    pub updated: u64,
    pub projects: BTreeMap<String, String>,
    pub stages: Vec<Stage>,
    pub events: Vec<Event>,
    pub cancelled: bool,
    pub paused: bool,
    #[serde(default, skip_serializing_if = "agreement::Ledger::is_empty")]
    pub(super) agreement: agreement::Ledger,
    #[serde(default, skip_serializing_if = "source_writing::Ledger::is_empty")]
    pub(super) source_writing: source_writing::Ledger,
}

impl Run {
    pub fn status(&self) -> Status {
        if self.cancelled {
            Status::Cancelled
        } else if self.stages.iter().all(|s| s.phase == Phase::Done) {
            Status::Completed
        } else if self.paused {
            Status::Paused
        } else if self.stages.iter().any(|s| s.phase == Phase::Working) {
            Status::Running
        } else if self.stages.iter().any(|s| s.phase == Phase::Failed) {
            Status::Failed
        } else if self
            .stages
            .iter()
            .any(|s| matches!(s.phase, Phase::Review | Phase::Project))
            && !(0..self.stages.len()).any(|i| self.ready(i))
        {
            Status::Waiting
        } else {
            Status::Running
        }
    }

    pub(super) fn live(&self) -> bool {
        !matches!(self.status(), Status::Completed | Status::Cancelled)
    }

    pub(super) fn index(&self, id: &str) -> Result<usize> {
        self.stages
            .iter()
            .position(|s| s.id == id)
            .ok_or_else(|| "未找到步骤。".into())
    }

    pub(super) fn ready(&self, i: usize) -> bool {
        !self.cancelled
            && !self.paused
            && self.stages[i].phase == Phase::Queued
            && self.flow.steps[i].after.iter().all(|id| {
                self.stages
                    .iter()
                    .any(|s| s.id == *id && s.phase == Phase::Done)
            })
            && (self.required_inputs_ready(i)
                && self.agreement_ready(i)
                && self.source_writing_ready(i))
    }

    pub(super) fn role(&self, i: usize) -> Result<&Role> {
        self.roles
            .iter()
            .find(|r| r.id == self.flow.steps[i].role)
            .ok_or_else(|| "缺少执行者。".to_owned())
    }

    pub(super) fn log(&mut self, i: usize, note: impl Into<String>) {
        self.updated = now();
        // Keep stop and recovery available after repeated pause/resume operations.
        if self.events.len() == 1024 {
            self.events.remove(0);
        }
        self.events.push(Event {
            at: self.updated,
            step: self.stages[i].id.clone(),
            note: note.into(),
        });
    }

    fn validate(&self) -> Result<()> {
        let team = Team {
            id: self.team.clone(),
            name: self.team_name.clone(),
            brief: self.brief.clone(),
            roles: self.roles.clone(),
            projects: self.projects.keys().cloned().collect(),
            flows: vec![self.flow.clone()],
        };
        team.validate()?;
        if let Some(source) = &self.source {
            source.validate(self)?;
        }
        agreement::validate_ledger(self)?;
        source_writing::validate_ledger(self)?;
        ensure(
            definition::slug(&self.id)
                && text(&self.goal, 8192)
                && self.events.len() <= 1024
                && self.stages.len() == self.flow.steps.len()
                && self
                    .projects
                    .values()
                    .all(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit())),
            "团队任务或项目版本无效。",
        )?;
        for i in 0..self.stages.len() {
            self.validate_stage(i)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Copy)]
#[serde(rename_all = "snake_case")]
pub enum TurnState {
    Queued,
    Working,
    Done,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Turn {
    pub id: String,
    pub team: String,
    pub role: String,
    pub key: String,
    pub input: String,
    pub answer: String,
    pub state: TurnState,
    pub created: u64,
    pub configure: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planning: Option<PlanningScope>,
    /// Explicit owner-selected predecessor, never inferred from recency.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refines: Option<String>,
    pub proposal: Option<Team>,
    pub suggestion: Option<model::Suggestion>,
    pub tokens: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Board {
    /// Read-only accounting. Never accept a client's estimate of free space.
    #[serde(skip)]
    pub(super) bytes_on_disk: usize,
    version: u32,
    profile: String,
    pub revision: u64,
    pub teams: Vec<Team>,
    pub runs: Vec<Run>,
    pub turns: Vec<Turn>,
    pub(super) clocks: BTreeMap<String, triggers::Clock>,
}

impl Board {
    pub fn team(&self, id: &str) -> Result<&Team> {
        self.teams
            .iter()
            .find(|t| t.id == id)
            .ok_or_else(|| NO_TEAM.to_owned())
    }

    pub fn run(&self, id: &str) -> Result<&Run> {
        self.runs
            .iter()
            .find(|t| t.id == id)
            .ok_or_else(|| "未找到当前任务。".to_owned())
    }

    pub(super) fn run_mut(&mut self, id: &str) -> Result<&mut Run> {
        let hit = self.runs.iter_mut().find(|t| t.id == id);
        hit.ok_or_else(|| "未找到当前任务。".to_owned())
    }

    pub(super) fn empty(profile: String) -> Self {
        Self {
            bytes_on_disk: 0,
            version: VERSION,
            profile,
            revision: 0,
            teams: vec![],
            runs: vec![],
            turns: vec![],
            clocks: BTreeMap::new(),
        }
    }

    pub(super) fn read(root: &Path) -> Result<Self> {
        let profile = load(root).map_err(error)?.ok_or(NO_TEAM)?.profile_id;
        let file = directory(root).join("teams.json");
        let bytes = match private_bytes(&file, MAX_FILE as u64) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(Self::empty(profile));
            }
            Err(e) => return Err(error(e)),
        };
        let mut state: Self =
            serde_json::from_slice(&bytes).map_err(|_| "无法读取团队记录。请检查格式和版本。")?;
        ensure(
            state.profile == profile && matches!(state.version, VERSION | PLANNING_VERSION),
            "团队档案或版本不匹配。",
        )?;
        state.bytes_on_disk = bytes.len();
        state.validate()?;
        Ok(state)
    }

    // Leave room for in-flight answers, interrupted states and cancellation.
    // Throttle before launching models instead of losing a completed answer.
    pub(super) fn admission(&self) -> Result<()> {
        ensure(
            self.bytes_on_disk < MAX_FILE - 2 * 1024 * 1024,
            "团队记录接近 24 MiB，已暂停新工作。请导出并删除已结束的任务或清理旧对话。",
        )
    }

    fn validate(&self) -> Result<()> {
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        ensure(
            self.teams.len() <= 24
                && self.runs.len() <= 128
                && self.turns.len() <= 300
                && self.revision < 9_007_199_254_740_990
                && self.clocks.len() <= 576,
            "工作台记录已满，请先清理结束的任务或旧对话。",
        )?;
        for t in &self.teams {
            ensure(
                ids.insert(&t.id) && names.insert(&t.name),
                "同名团队或标识已存在。",
            )?;
            t.validate()?;
        }
        self.validate_clocks()?;
        for r in &self.runs {
            ensure(ids.insert(&r.id), "重复的任务编号。")?;
            ensure(
                !r.live() || self.team(&r.team).is_ok(),
                "任务失去所属团队。",
            )?;
            r.validate()?;
            if let Some(source) = &r.source {
                source.verify(self, r)?;
            }
        }
        for t in &self.turns {
            ensure(
                t.planning.is_none() || self.version == PLANNING_VERSION,
                "旧版团队记录不能包含带范围的组队委托。",
            )?;
            ensure(
                ids.insert(&t.id)
                    && definition::slug(&t.id)
                    && text(&t.input, 8192)
                    && t.answer.len() <= MAX_TEXT,
                "无效的成员对话。",
            )?;
            self.validate_turn(t)?;
        }
        Ok(())
    }

    pub(super) fn update<T>(
        root: &Path,
        revision: Option<u64>,
        act: impl FnOnce(&mut Board) -> Result<T>,
    ) -> Result<T> {
        let dir = directory(root);
        let _lock = FileLock::acquire_with_timeout(dir.join("teams.lock"), Duration::from_secs(2))
            .map_err(error)?;
        let mut board = Self::read(root)?;
        ensure(
            revision.is_none_or(|v| v == board.revision),
            "工作状态已变化，请刷新后再确认。",
        )?;
        let result = act(&mut board)?;
        // Keep old desks readable by v1 clients until the owner requests a
        // typed plan. Never let an older scheduler replay it as generic design.
        if board.turns.iter().any(|turn| turn.planning.is_some()) {
            board.version = PLANNING_VERSION;
        }
        board.validate()?;
        board.revision += 1;
        let data = private_json(&board).map_err(error)?;
        ensure(
            data.len() <= MAX_FILE,
            "团队空间已满，请先导出并删除不再需要的任务。",
        )?;
        write_atomic(&dir.join("teams.json"), &data, AtomicWriteMode::Private).map_err(error)?;
        Ok(result)
    }

    /// Only the local owner receives full deliverables. No profile id, directory
    /// path, project pin or trigger deduplication key crosses the UI boundary.
    pub fn view(&self) -> Value {
        let runs = self
            .runs
            .iter()
            .map(|r| {
                let mut row = json!(r);
                let o = row.as_object_mut().expect("Run serializes as an object");
                o.remove("projects");
                o.remove("roles");
                o.insert(
                    "participants".into(),
                    json!(
                        r.roles
                            .iter()
                            .map(|p| json!({"id":p.id,"name":p.name}))
                            .collect::<Vec<_>>()
                    ),
                );
                let checks = r
                    .flow
                    .steps
                    .iter()
                    .filter_map(|step| {
                        let criteria = r.input_checks(step);
                        (!criteria.is_empty()).then_some((&step.id, criteria))
                    })
                    .collect::<BTreeMap<_, _>>();
                if !checks.is_empty() {
                    o.insert("inputChecks".into(), json!(checks));
                }
                required_inputs::add_view(r, o);
                agreement::add_view(r, o);
                source_writing::add_view(r, self.team(&r.team).ok(), o);
                o.insert("status".into(), json!(r.status()));
                o.insert(
                    "handoffs".into(),
                    json!(
                        (0..r.stages.len())
                            .map(|i| r.handoff_line(i).unwrap_or_default())
                            .collect::<Vec<_>>()
                    ),
                );
                row
            })
            .collect::<Vec<_>>();
        let alerts = self
            .clocks
            .iter()
            .filter_map(|(k, c)| c.blocked.as_ref().map(|v| (k, v)))
            .collect::<BTreeMap<_, _>>();
        let turns = self
            .turns
            .iter()
            .map(|t| {
                let mut row = json!(t);
                row.as_object_mut().expect("Turn is a struct").remove("key");
                if self.report_outdated(t) {
                    row["reportOutdated"] = json!(true);
                }
                if t.planning.is_some() && t.proposal.is_some() {
                    match self.staffing_preview(t) {
                        Ok(lines) => row["staffingPreview"] = json!(lines),
                        Err(_) => row["staffingStale"] = json!(true),
                    }
                } else if t.state == TurnState::Done
                    && matches!(
                        t.planning,
                        Some(PlanningScope::Create | PlanningScope::Package { .. })
                    )
                    && self.turn_key(t).as_ref().ok() != Some(&t.key)
                {
                    row["staffingStale"] = json!(true);
                }
                row
            })
            .collect::<Vec<_>>();
        json!({"revision":self.revision,"teams":self.teams,"turns":turns,"runs":runs,"alerts":alerts,
            "responsibilities": self.responsibilities("").unwrap_or_default(), "pmp": responsibilities::skill_cards(),"pmpRequests":PMP_REQUESTS,
            "staffable": self.teams.iter().flat_map(Team::staffable).collect::<Vec<_>>()})
    }
}

impl Board {
    /// Resolve names against the current roster, not the old labels in run
    /// snapshots. An archived team remains addressable by its stable id.
    pub(super) fn status_runs(&self, target: &str) -> Option<Vec<&Run>> {
        let rows = self.runs.iter().rev();
        if target.is_empty() {
            return Some(rows.collect());
        }
        let teams: BTreeSet<_> = self
            .teams
            .iter()
            .filter(|t| t.name == target || t.id == target)
            .map(|t| t.id.as_str())
            .chain(
                self.runs
                    .iter()
                    .filter(|r| r.team == target)
                    .map(|r| r.team.as_str()),
            )
            .collect();
        if let Ok(run) = self.run(target) {
            return teams.is_empty().then_some(vec![run]);
        }
        if teams.len() != 1 {
            return None;
        }
        let id = teams.first()?;
        Some(rows.filter(|r| r.team == *id).collect())
    }

    fn status_row(&self, r: &Run) -> Value {
        let focus = r
            .stages
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                matches!(
                    s.phase,
                    Phase::Working | Phase::Review | Phase::Project | Phase::Failed
                )
            })
            .take(4)
            .map(|(i, s)| {
                json!({
                    "step": r.flow.steps[i].name,
                    "role": r.role(i).ok().map(|r| &r.name),
                    "state": s.phase,
                    "ticket": s.ticket,
                })
            })
            .collect::<Vec<_>>();
        let name = self.team(&r.team).map_or(&r.team_name, |t| &t.name);
        json!({
            "id": r.id, "team": name, "flow": r.flow.name, "state": r.status(), "attention": focus,
            "done": r.stages.iter().filter(|s| s.phase == Phase::Done).count(), "total": r.stages.len()
        })
    }
}

/// A status question is a scoped read, never a grant to dispatch or a
/// reason to attach role instructions, knowledge, private DMs or project replies.
pub(crate) fn attachment(root: &Path, query: &str) -> Option<String> {
    let q = query.trim();
    let q = q
        .strip_prefix("只读：")
        .or_else(|| q.strip_prefix("只读:"))
        .unwrap_or(q)
        .trim();
    let filter = [
        "团队进展",
        "团队任务",
        "团队情况",
        "团队看板",
        "团队分工",
        "团队阻塞",
    ]
    .into_iter()
    .find_map(|s| {
        q.strip_prefix(s).filter(|rest| {
            rest.is_empty() || rest.starts_with([' ', '：', ':', '，', '?', '？', '。'])
        })
    })?;
    let filter = filter
        .strip_prefix(['：', ':', '，'])
        .unwrap_or(filter)
        .trim_start();
    let Ok(board) = Board::read(root) else {
        return Some("<work-teams unavailable=\"true\"/>".to_owned());
    };
    let target = if board.teams.iter().any(|t| t.name == filter) {
        filter
    } else {
        filter.trim_end_matches(['？', '?', '。']).trim_end()
    };
    let Some(runs) = board.status_runs(target) else {
        return Some(
            r#"<work-teams unavailable="true" reason="specify_exact_team_or_task_id"/>"#.to_owned(),
        );
    };
    let duties = Board::duty_context(runs.iter().copied());
    let rows = runs
        .into_iter()
        .take(6)
        .map(|r| board.status_row(r))
        .collect::<Vec<_>>();
    let data = kiana_json::stringify_native(&json!({"tasks":rows, "responsibilities":duties}))
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    Some(format!(
        "<work-teams>{data}</work-teams>\nRead-only team summary. Report only the recorded statuses. A finished draft is not an accepted project.\n{}",
        kiana_resources::system_prompt::pmp::instructions(&[
            kiana_resources::system_prompt::pmp::Skill::FlowControl
        ])
    ))
}
