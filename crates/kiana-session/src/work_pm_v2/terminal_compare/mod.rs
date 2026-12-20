//! Direct, local Ultra-Work entry point for terminal hosts. Each approved
//! comparison owns a Fleet. Never look up a worker by a user-supplied path.
mod draft;
mod git;
pub use draft::{Candidate, Draft};
pub use git::{Base, Change};

use super::{
    DecisionCard, EarsAcceptance, Exploration, WorkInitiation, WorkPackage, WorkProject,
    WorkProjectError, WorkStrategy, host_authority::session_authority,
};
use crate::agent_session::AgentSession;
use crate::fleet::{AgentId, AgentSnapshot, AgentStatus, CancelPolicy, FleetRead, scope};
use crate::role_charter::{RoleCharter, RoleCharterDeliverable, RoleCharterOverrides};
use crate::work_d0::{
    intent::{GoalContract, IntentChange, IntentEdit, VersionedClause},
    types::{ClauseId, ConfirmationRef, WorkUid},
};
use std::{cell::Cell, rc::Rc};
use uuid::Uuid;

pub struct Progress {
    pub index: Option<usize>,
    pub state: AgentSnapshot,
    pub read: FleetRead,
}

struct Reviewed {
    id: AgentId,
    change: Result<Change, String>,
}

/// The selection is bound to both the approved comparison and the exact
/// candidate tree observed at the end of the review.
pub struct Review {
    owner: Uuid,
    pub decision: DecisionCard,
    entries: Vec<Reviewed>,
}

impl Review {
    pub fn change(&self, index: usize) -> Result<&Change, &str> {
        self.entries
            .get(index)
            .ok_or("候选不存在。")?
            .change
            .as_ref()
            .map_err(String::as_str)
    }
    pub fn preferred(&self) -> Option<usize> {
        let id = self.decision.preferred_agent.as_ref()?;
        self.entries
            .iter()
            .position(|entry| entry.id.to_string() == *id)
    }
}

#[derive(Clone)]
pub struct Comparison {
    id: Uuid,
    project: WorkProject,
    base: Base,
    scope: Vec<String>,
    draft: Draft,
    issuer: String,
    started: Rc<Cell<bool>>,
    adopted: Rc<Cell<bool>>,
}

fn message(error: WorkProjectError) -> String {
    let text = error.to_string();
    if text.to_ascii_lowercase().contains("budget") {
        "预算不足或请求超出分配上限，比较已停止。请核对模型价格、输出上限和总预算。".into()
    } else if text.contains("no candidate completed") {
        "没有候选完成，已停止评审。请查看各方案的执行结果。".into()
    } else if text.contains("reviewer") || text.contains("cross-check") {
        format!("评审未完成或决定卡无效，不会自动采用。{text}")
    } else {
        format!("比较已停止。{text}")
    }
}

impl Comparison {
    /// Called only after confirmation. Re-read model, budget and the local
    /// branch before reserving resources on the actual execution session.
    pub async fn confirmed(
        session: &AgentSession,
        draft: Draft,
        base: Base,
    ) -> Result<Self, String> {
        draft.validate(session)?;
        base.check().await?;
        if Base::at(std::path::Path::new(&session.session_cwd())).await? != base {
            return Err("项目目录变化，请重新确认。".into());
        }
        let issuer = session.session_id();
        let mut authority = session_authority(session, issuer.clone());
        if authority.rules.write_scope.is_empty() {
            return Err("当前权限只读，无法派出实现候选。".into());
        }
        let scope = authority.rules.write_scope.clone();
        let id = Uuid::new_v4();
        let mut goal = GoalContract::default();
        goal.apply_change(IntentChange {
            expected: goal.revision(),
            confirmation: ConfirmationRef(format!("terminal-{id}")),
            edit: IntentEdit::Add {
                clause: VersionedClause::Clause {
                    id: ClauseId("intent".into()),
                    text: draft.goal.clone(),
                },
            },
        })
        .map_err(|e| format!("无法确认项目目标。{e:?}"))?;
        authority.rules.verification_checks.insert("goal".into());
        let project = WorkProject::new(
            session.work_fleet(authority.clone()),
            authority,
            WorkInitiation {
                work: WorkUid(format!("compare-{id}")),
                goal,
                acceptance: vec![EarsAcceptance {
                    id: ClauseId("goal".into()),
                    statement: format!(
                        "At delivery the verifier shall check {:?} against test evidence.",
                        draft.goal
                    ),
                }],
                max_budget_usd: draft.budget,
                strategy: WorkStrategy::UltraWork,
            },
        )
        .map_err(message)?;
        project.freeze_plan(Default::default()).map_err(message)?;
        Ok(Self {
            id,
            project,
            base,
            scope,
            draft,
            issuer,
            started: Default::default(),
            adopted: Default::default(),
        })
    }

    fn package(&self, index: Option<usize>, task: String) -> WorkPackage {
        let builder = index.is_some();
        let role = if builder { "builder" } else { "reviewer" };
        let budget = self.draft.budget / (self.draft.candidates.len() + 1) as f64;
        // Round down by one ULP when the combined shares would exceed the
        // ceiling. No candidate can spend the reviewer's reserved share.
        let budget = budget.next_down();
        WorkPackage {
            charter: RoleCharter {
                charter_id: index
                    .map(|i| format!("candidate-{i}"))
                    .unwrap_or_else(|| "review".into()),
                issued_by: self.issuer.clone(),
                base_template: role.into(),
                domain_expertise: "Software engineering and regression testing".into(),
                mission: self.draft.goal.clone(),
                project_standards: vec![],
                watch_outs: vec![],
                frozen_interfaces: vec![],
                deliverable_and_checks: RoleCharterDeliverable {
                    artifacts: vec![],
                    required_checks: vec!["goal".into()],
                },
                overrides: RoleCharterOverrides {
                    write_scope: builder.then(|| self.scope.clone()),
                    ..Default::default()
                },
            },
            task,
            max_budget_usd: budget,
            isolation: None,
        }
    }

    pub async fn run(&self) -> Result<Review, String> {
        if self.started.replace(true) {
            return Err("本次比较已启动。".into());
        }
        self.base.check().await?;
        let alternatives=self.draft.candidates.iter().enumerate().map(|(i,c)|Exploration{
            hypothesis:c.hypothesis.clone(),falsification:c.falsification.clone(),
            package:self.package(Some(i),format!("目标：{}\n方案 {}：{}\n仅修改分配的独立工作树。执行相关验证。最后报告改动文件、测试命令、退出状态和剩余风险。未运行的测试请明确标注。",self.draft.goal,i+1,c.approach))
        }).collect();
        let reviewer = self.package(
            None,
            format!(
                "只读评审以下目标的独立方案，用中文给出理由。目标：{}",
                self.draft.goal
            ),
        );
        let outcome = self
            .project
            .compare_explorations(alternatives, reviewer, &[])
            .await
            .map_err(message)?;
        let mut entries = Vec::new();
        for item in outcome.explorations {
            let change = match (item.agent.status, item.agent.worktree.as_deref()) {
                (AgentStatus::Completed, Some(path)) => {
                    self.base.capture(path).await.and_then(|change| {
                        if !scope::within(&change.files, &self.scope) {
                            return Err("候选包含授权范围外的改动。".into());
                        }
                        Ok(change)
                    })
                }
                _ => Err("候选未完成或没有可用的工作树。".into()),
            };
            entries.push(Reviewed {
                id: item.agent.agent_id,
                change,
            });
        }
        Ok(Review {
            owner: self.id,
            decision: outcome.decision,
            entries,
        })
    }

    pub fn progress(&self) -> Vec<Progress> {
        let fleet = self.project.fleet();
        let mut rows = self
            .project
            .agent_charters()
            .into_iter()
            .filter_map(|(id, charter)| {
                Some(Progress {
                    index: charter
                        .charter_id
                        .strip_prefix("candidate-")
                        .and_then(|s| s.parse().ok()),
                    state: fleet.inspect(id).ok()?,
                    read: fleet.read(id).ok()?,
                })
            })
            .collect::<Vec<_>>();
        rows.sort_by_key(|p| p.index.unwrap_or(usize::MAX));
        rows
    }

    pub async fn adopt(&self, review: &Review, index: usize) -> Result<String, String> {
        if review.owner != self.id || self.adopted.get() {
            return Err("决定卡已过期。".into());
        }
        let change = review.change(index).map_err(str::to_owned)?;
        let snapshot = self
            .project
            .fleet()
            .inspect(review.entries[index].id)
            .map_err(|e| e.to_string())?;
        if snapshot.status != AgentStatus::Completed || snapshot.worktree.is_none() {
            return Err("候选已清理或未完成。".into());
        }
        self.adopted.set(true);
        let result = self.base.adopt(change).await;
        if result.is_err() {
            self.adopted.set(false)
        }
        result
    }

    /// Stop unfinished workers and retain all directories for inspection.
    pub async fn stop(&self) {
        for item in self.progress() {
            if !item.state.status.is_terminal() {
                let _ = self
                    .project
                    .fleet()
                    .cancel(item.state.agent_id, CancelPolicy::Retain)
                    .await;
            }
        }
    }

    /// Fleet checks ownership before deleting a worktree. Do not discard
    /// files subsequently edited by the user after reading the decision.
    pub async fn clean(&self, review: Option<&Review>) -> Result<usize, String> {
        let rows = self.progress();
        if rows.iter().any(|item| !item.state.status.is_terminal()) {
            return Err("请先停止仍在运行的候选。".into());
        }
        if let Some(review) = review {
            if review.owner != self.id {
                return Err("决定卡不属于本次比较。".into());
            }
            for item in &rows {
                if let (Some(i), Some(path)) = (item.index, item.state.worktree.as_deref())
                    && let Ok(change) = review.change(i)
                {
                    let current = self.base.capture(path).await?;
                    if !current.same(change) {
                        return Err(format!("方案 {} 在评审后被修改，已保留工作树。", i + 1));
                    }
                }
            }
        }
        let mut count = 0;
        for item in rows {
            if item.state.worktree.is_some() {
                self.project
                    .fleet()
                    .cancel(item.state.agent_id, CancelPolicy::Cleanup)
                    .await
                    .map_err(|e| format!("清理工作树失败 · {e}"))?;
                count += 1;
            }
        }
        Ok(count)
    }
}
