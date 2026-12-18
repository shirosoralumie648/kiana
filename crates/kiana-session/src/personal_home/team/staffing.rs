//! 将个人 PM 或项目 PM 提出的交付分工转换为扁平流程。模型给出负责人、产物和验收条件，
//! 宿主生成标识、检查依赖和权限，把并行贡献交回原负责人汇总。
//!
//! 对含项目执行的流程，只允许为派工前、需要人审的文字方案补充同级协作者。
//! 现场执行和项目回执仍归项目端，新成员不能通过依赖关系读到已有的执行证据。
use super::*;

const MAX_PACKAGES: usize = 6;
const JOIN: &str = "pmp-join";

const CHECK_MARK: &str = "\n验收标准 · ";

fn generated_id(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix)
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn peer_id(id: &str) -> bool {
    generated_id(id, "peer-")
}

impl Step {
    // Keep the editable, portable v1 instruction as the single source of
    // truth. A deleted or malformed marker never falls back to a role's
    // private standards, documents, or the rest of the step instruction.
    pub(super) fn package_check(&self) -> Option<&str> {
        if !self.project.is_empty() || !(peer_id(&self.id) || generated_id(&self.id, "part-")) {
            return None;
        }
        let (_, check) = self.instruction.split_once(CHECK_MARK)?;
        text(check, 768).then_some(check)
    }
}

impl Run {
    /// Use the running task's frozen direct dependencies for both the
    /// assignee and the user reviewing this handoff.
    pub fn input_checks(&self, step: &Step) -> Vec<String> {
        if !step.project.is_empty() {
            return Vec::new();
        }
        step.after
            .iter()
            .filter_map(|id| {
                let input = self.flow.steps.iter().find(|s| s.id == *id)?;
                Some(format!("{} · {}", input.name, input.package_check()?))
            })
            .collect()
    }
}

impl Flow {
    // An existing mixed flow can accept planning inputs at its human gate.
    // A project receipt must never become a new peer's source material.
    fn project_plan(&self, step: &Step) -> Result<bool> {
        if self.steps.iter().all(|s| s.project.is_empty()) {
            return Ok(false);
        }
        let projects = || self.steps.iter().filter(|s| !s.project.is_empty());
        let upstream = self.upstream(step);
        ensure(
            step.project.is_empty()
                && step.review
                && projects().any(|s| s.after.contains(&step.id))
                && !projects().any(|s| upstream.contains(s.id.as_str())),
            "项目流程只可为派工前须由你确认的文字方案补充协作。现场执行、回执与后续报告保持不变。",
        )?;
        Ok(true)
    }

    // A split root still needs the document it originally received to
    // integrate the new contributions. No other descendants gain access.
    pub(super) fn gets_reference(&self, s: &Step) -> bool {
        s.after
            .iter()
            .all(|id| peer_id(id) && self.steps.iter().any(|p| p.id == *id && p.after.is_empty()))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub owner: String,
    pub output: String,
    pub check: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub brief: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FlatTeam {
    pub name: String,
    pub goal: String,
    /// One of the contributors, never an extra management node.
    pub lead: String,
    pub packages: Vec<Package>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PlanningScope {
    Create,
    Package { flow: String, step: String },
    Checkpoint { run: String, step: String },
}

fn validate_packages(packages: &[Package], max: usize) -> Result<()> {
    ensure(
        (1..=max).contains(&packages.len()),
        &format!("需要 1 至 {max} 份交付，每份指定一位主责人。"),
    )?;
    let mut people = BTreeSet::new();
    let mut outputs = BTreeSet::new();
    for part in packages {
        ensure(
            label(&part.owner, 96)
                && label(&part.output, 128)
                && text(&part.check, 768)
                && (part.brief.is_empty() || text(&part.brief, 1024)),
            "每份交付都要填写负责人、交付物和可核对的验收标准。",
        )?;
        ensure(
            people.insert(part.owner.to_lowercase()) && outputs.insert(part.output.to_lowercase()),
            "同一组并行交付不能重复指定负责人或交付物，请合并相关工作。",
        )?;
    }
    Ok(())
}

impl Package {
    fn assign(&self, roles: &mut Vec<Role>, after: &[String], peer: bool) -> Result<Step> {
        let duty = if self.brief.is_empty() {
            format!("交付{}", self.output)
        } else {
            self.brief.clone()
        };
        ensure(
            !duty.contains(CHECK_MARK),
            "请把验收标准单独填入验收栏，避免在分工说明里重复标注。",
        )?;
        let role = if let Some(existing) = roles.iter().find(|p| p.name == self.owner) {
            existing.id.clone()
        } else {
            ensure(
                !roles
                    .iter()
                    .any(|r| r.name.to_lowercase() == self.owner.to_lowercase()),
                "成员名称有歧义，请使用已有成员的完整名称。",
            )?;
            let id = new_id("r");
            let role = templates::role(&id, &self.owner, &duty, &self.check);
            role.validate()?;
            roles.push(role);
            id
        };
        let mut step = templates::step(
            &new_id(if peer { "peer" } else { "part" }),
            &self.output,
            &role,
            &format!("{duty}{CHECK_MARK}{}", self.check),
            &[],
        );
        step.after = after.to_vec();
        Ok(step)
    }
}

impl FlatTeam {
    /// This also validates manually specified or imported plans. Even a model
    /// that hallucinates a second PM cannot add one outside the contributors.
    pub fn definition(&self) -> Result<Team> {
        validate_packages(&self.packages, MAX_PACKAGES)?;
        let mut roles = vec![];
        let mut steps = self
            .packages
            .iter()
            .map(|p| p.assign(&mut roles, &[], false))
            .collect::<Result<Vec<_>>>()?;
        let lead = roles
            .iter()
            .find(|r| r.name == self.lead)
            .ok_or("请从交付负责人中选择一位负责汇总。")?;
        if steps.len() > 1 {
            ensure(
                steps.iter().all(|s| s.name != "合并交付"),
                "「合并交付」用于最终汇总，请为并行交付选择具体名称。",
            )?;
            let inputs = steps.iter().map(|s| s.id.as_str()).collect::<Vec<_>>();
            steps.push(templates::step(
                JOIN,
                "合并交付",
                &lead.id,
                "逐项对照验收清单，按本次目标整合所有同级交付，保留已核对的证据，列明冲突、缺口和需要决定的事项。直接交付可用的合并稿。",
                &inputs,
            ));
        }
        let team = Team {
            id: new_id("t"),
            name: self.name.clone(),
            brief: self.goal.clone(),
            projects: vec![],
            roles,
            flows: vec![templates::flow("按交付分工", &self.goal, steps)],
        };
        team.validate()?;
        Ok(team)
    }
}

struct Target<'a> {
    flow: &'a Flow,
    owner: &'a Step,
    inputs: Vec<String>,
    peers: Vec<&'a Step>,
    limit: usize,
    project_plan: bool,
}

impl Target<'_> {
    // Keep downstream reviewers independent. In project flows this also
    // excludes the executing engineer and the reporter of the site verdict.
    fn reserved(&self, role: &str) -> bool {
        self.flow.steps.iter().any(|s| {
            (self.project_plan || !s.return_to.is_empty())
                && s.role == role
                && self.flow.upstream(s).contains(self.owner.id.as_str())
        })
    }
}

impl Team {
    pub(super) fn staffable(&self) -> Vec<Value> {
        self.flows
            .iter()
            .filter_map(|f| {
                let steps = f
                    .steps
                    .iter()
                    .filter(|s| self.check_staffing_target(&f.id, &s.id).is_ok())
                    .map(|s| &s.id)
                    .collect::<Vec<_>>();
                (!steps.is_empty()).then(|| json!({"team":self.id, "flow":f.id, "steps":steps}))
            })
            .collect()
    }

    pub fn check_staffing_target(&self, flow: &str, step: &str) -> Result<()> {
        self.staffing_target(flow, step).map(|_| ())
    }

    fn staffing_target(&self, flow: &str, step: &str) -> Result<Target<'_>> {
        let flow = self.flow(flow)?;
        ensure(
            flow.trigger == Trigger::Manual,
            "Sub-PM 只能为手动流程的文字工作包补充分工。请单独核对自动流程。",
        )?;
        let owner = flow
            .steps
            .iter()
            .find(|s| s.id == step)
            .ok_or("请先选择工作包。")?;
        ensure(
            !peer_id(step) && step != JOIN,
            "同级成员和合并步骤不能继续向下派工。请回到原工作包增加并行分工。",
        )?;
        let project_plan = flow.project_plan(owner)?;
        let (peer_ids, inputs): (Vec<_>, Vec<_>) =
            owner.after.iter().cloned().partition(|id| peer_id(id));
        let peers = flow
            .steps
            .iter()
            .filter(|s| peer_ids.contains(&s.id))
            .collect::<Vec<_>>();
        ensure(
            peers.iter().all(|s| s.after == inputs),
            "原有并行项的输入已变更，请在流程编辑器核对交接后再组队。",
        )?;
        let limit = MAX_PACKAGES
            .saturating_sub(peers.len())
            .min(16usize.saturating_sub(flow.steps.len()))
            .min(8usize.saturating_sub(owner.after.len()));
        ensure(limit > 0, "工作包已满，请先合并已有分工。")?;
        Ok(Target {
            flow,
            owner,
            inputs,
            peers,
            limit,
            project_plan,
        })
    }

    /// Existing dependencies still feed the original owner. New siblings share
    /// those inputs without inheriting each other's drafts or approvals.
    pub fn with_peers(&self, flow: &str, step: &str, packages: &[Package]) -> Result<Team> {
        let target = self.staffing_target(flow, step)?;
        validate_packages(packages, target.limit)?;
        let mut team = self.clone();
        let mut new_steps = Vec::new();
        for p in packages {
            let extra = p.assign(&mut team.roles, &target.inputs, true)?;
            ensure(
                !target.reserved(&extra.role),
                "请保留下游执行和评审的独立性，另选协作者准备输入。",
            )?;
            ensure(
                extra.role != target.owner.role
                    && !target.peers.iter().any(|s| s.role == extra.role),
                "同一工作包的主责人或现有协作者不能重复领取并行项。",
            )?;
            ensure(
                !target
                    .flow
                    .steps
                    .iter()
                    .any(|s| s.name.to_lowercase() == extra.name.to_lowercase()),
                "请为新增交付选择不同的名称。",
            )?;
            new_steps.push(extra);
        }
        let steps = &mut team
            .flows
            .iter_mut()
            .find(|f| f.id == flow)
            .ok_or("流程已变更。")?
            .steps;
        let index = steps
            .iter()
            .position(|s| s.id == step)
            .ok_or("步骤已变更。")?;
        steps[index]
            .after
            .extend(new_steps.iter().map(|s| s.id.clone()));
        steps.splice(index..index, new_steps);
        team.validate()?;
        Ok(team)
    }

    /// Never send the rest of the team's flows, member knowledge, grants,
    /// history, task contents or project bindings to a package planner.
    pub(super) fn package_context(
        &self,
        flow: &str,
        step: &str,
        load: &BTreeMap<&str, usize>,
    ) -> Result<Value> {
        let t = self.staffing_target(flow, step)?;
        let owner = self.role(&t.owner.role)?;
        let available = self
            .roles
            .iter()
            .filter(|r| {
                r.id != owner.id && !t.peers.iter().any(|s| s.role == r.id) && !t.reserved(&r.id)
            })
            .map(|r| {
                json!({"name":r.name,"duty":short(&r.duty,240),
                "active":load.get(r.id.as_str()).copied().unwrap_or(0),
                "assignedHere":t.flow.steps.iter().filter(|s|s.role==r.id).count()})
            })
            .collect::<Vec<_>>();
        Ok(json!({
            "objective":t.flow.goal,
            "owner":owner.name,"standard":owner.standard,"output":t.owner.name,
            "instruction":t.owner.instruction,"requiresApproval":t.owner.review,
            "beforeProjectHandoff":t.project_plan,
            "inputs":t.flow.steps.iter().filter(|s|t.inputs.contains(&s.id)).map(|s|&s.name).collect::<Vec<_>>(),
            "existingPeerOutputs":t.peers.iter().map(|s|&s.name).collect::<Vec<_>>(),
            "available":available,"maxPackages":t.limit,"maxNewMembers":16usize.saturating_sub(self.roles.len())
        }))
    }
}

impl Board {
    /// Present the same focused review on the terminal and in the browser.
    /// Omit unchanged steps and the contents of linked resources.
    pub fn staffing_preview(&self, turn: &Turn) -> Result<Vec<String>> {
        let scope = turn.planning.as_ref().ok_or("请选择一份分工建议。")?;
        let plan = turn.proposal.as_ref().ok_or("没有待确认的分工。")?;
        ensure(
            self.turn_key(turn)? == turn.key,
            "配置已更新，请重新生成分工。",
        )?;
        let (flow, lead, old, mut lines) = match scope {
            PlanningScope::Checkpoint { .. } => return Err("工作包简报不能修改分工。".into()),
            PlanningScope::Create => {
                let f = plan.flow("main")?;
                let last = f.steps.last().ok_or("缺少交付步骤。")?;
                (
                    f,
                    last,
                    None,
                    vec![format!("{} · {}", plan.name, plan.brief)],
                )
            }
            PlanningScope::Package { flow, step } => {
                let old = self.team(&turn.team)?;
                let f = plan.flow(flow)?;
                let lead = f
                    .steps
                    .iter()
                    .find(|s| s.id == *step)
                    .ok_or("工作包已变更。")?;
                (
                    f,
                    lead,
                    Some(old),
                    vec![format!(
                        "{} / {} · 只补充「{}」",
                        plan.name, f.name, lead.name
                    )],
                )
            }
        };
        let load = self.commitments(&turn.team);
        for step in &flow.steps {
            if step.id == JOIN
                || old.is_some_and(|t| {
                    t.flow(&flow.id)
                        .is_ok_and(|f| f.steps.iter().any(|s| s.id == step.id))
                })
            {
                continue;
            }
            let role = plan.role(&step.role)?;
            let badge = match old.and_then(|t| t.role(&role.id).ok()) {
                Some(p) if !p.knowledge.is_empty() => {
                    format!("复用，执行时带入 {} 份资料", p.knowledge.len())
                }
                Some(_) => "复用".into(),
                None => "新增".into(),
            };
            let active = load.get(role.id.as_str()).copied().unwrap_or(0);
            let badge = if active > 0 {
                format!("{badge}，当前在手 {active} 项")
            } else {
                badge
            };
            lines.push(format!(
                "{}（{badge}） → {}\n{}",
                role.name, step.name, step.instruction
            ));
        }
        let lead_name = &plan.role(&lead.role)?.name;
        if old.is_some() {
            let boundary = if flow.project_plan(lead)? {
                "仅补充文字方案。你确认方案后才能派工，现场权限和检查项保持不变。"
            } else {
                "协作者会收到相同的输入。只影响新任务。"
            };
            lines.push(format!(
                "由 {lead_name} 继续负责「{}」，保留原验收和下游。{boundary}",
                lead.name
            ));
        } else if flow.steps.len() > 1 {
            lines.push(format!("由 {lead_name} 汇总并交给你验收。"));
        } else {
            lines.push(format!("由 {lead_name} 直接交付给你验收。"));
        }
        Ok(lines)
    }
}
