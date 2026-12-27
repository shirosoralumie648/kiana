//! 主对话与后台工作分开汇总的构建逻辑。

use std::collections::{BTreeMap, BTreeSet};

use crate::fleet::{AgentTree, FleetTask};
use crate::work_d0::WorkUid;
use crate::work_engine::{WorkEngine, WorkEngineError};

use super::super::identity::ExecutionIdentity;
use super::super::types::{
    BackgroundKnowledge, BackgroundProjection, BackgroundWorkItem, WorkflowRunSummary,
};
use super::workflow_summary;

impl WorkEngine {
    /// 将“主对话能否继续聊”和下层仍在运行/等待确认的后台工作分开汇总。
    ///
    /// 独立运行或已脱离本次委托的 Work 不拖住父会话；Fleet 读取失败时返回未知态并保留
    /// 最近一次确认时间，绝不把读不到的任务当作 0 个。
    pub async fn background_projection(
        &self,
        space_id: Option<&str>,
        now_ms: u64,
        last_confirmed_at_ms: Option<u64>,
    ) -> BackgroundProjection {
        let identity = self.execution_identity(space_id);
        let main_turn_active = self.session().is_streaming();
        let include_unscoped_agents = self.visible_in_conversation(None);
        let work_sets = self.background_work_sets().await;
        let observation = match (work_sets, self.fleet()) {
            (Ok((visible_work_uids, detached_work_uids)), Ok(fleet)) => {
                let workflow_runs = self
                    .live_workflow_summaries()
                    .into_iter()
                    .filter_map(|(run_id, status, graph_revision)| {
                        let work = self.workflow_work_uid(&run_id).ok()?;
                        Some(workflow_summary(
                            run_id,
                            work.map(|uid| uid.0),
                            status,
                            graph_revision,
                        ))
                    })
                    .collect();
                BackgroundObservation {
                    now_ms,
                    last_confirmed_at_ms,
                    main_turn_active,
                    include_unscoped_agents,
                    visible_work_uids,
                    detached_work_uids,
                    readable: true,
                    trees: fleet.list(),
                    tasks: fleet.tasks().list(),
                    workflow_runs,
                }
            }
            (work_sets, _) => BackgroundObservation {
                now_ms,
                last_confirmed_at_ms,
                main_turn_active,
                include_unscoped_agents,
                visible_work_uids: work_sets.map(|(visible, _)| visible).unwrap_or_default(),
                detached_work_uids: BTreeSet::new(),
                readable: false,
                trees: Vec::new(),
                tasks: Vec::new(),
                workflow_runs: Vec::new(),
            },
        };
        build_background_projection(identity, &observation)
    }

    async fn background_work_sets(
        &self,
    ) -> Result<(BTreeSet<String>, BTreeSet<String>), WorkEngineError> {
        let mut visible = BTreeSet::new();
        let mut detached = BTreeSet::new();
        let headers = self.list().await?;
        let session_id = self.session().session_id();
        for header in headers {
            if header.detached
                || header.reference_only
                || header.owner_conversation_id != session_id
            {
                detached.insert(header.work_uid);
            } else if self.visible_in_conversation(Some(&WorkUid(header.work_uid.clone()))) {
                visible.insert(header.work_uid);
            }
        }
        Ok((visible, detached))
    }
}

/// 构建 [`BackgroundProjection`] 所需的观测输入。
///
/// `readable` 为 `false` 表示 Fleet 读取失败或断线；此时 `trees`、`tasks` 与
/// `workflow_runs` 不参与计数，结果保留 `last_confirmed_at_ms` 并标记为未知。
#[derive(Debug, Clone, Default)]
pub struct BackgroundObservation {
    pub now_ms: u64,
    pub last_confirmed_at_ms: Option<u64>,
    pub main_turn_active: bool,
    /// Agent 模式下无 Work 归属的 Agent 是否属于当前对话。
    pub include_unscoped_agents: bool,
    /// 当前对话可见且未脱离的 Work uid。
    pub visible_work_uids: BTreeSet<String>,
    /// 已脱离本次委托或只读引用的 Work uid；这些后台工作不拖住父会话。
    pub detached_work_uids: BTreeSet<String>,
    pub readable: bool,
    pub trees: Vec<AgentTree>,
    pub tasks: Vec<FleetTask>,
    pub workflow_runs: Vec<WorkflowRunSummary>,
}

/// Pure builder for [`BackgroundProjection`].
///
/// 汇总只统计非终态 Agent；同一 `agent_id` 无论出现在几层只计一次。终态（完成、失败、
/// 取消、交接）不计入，因此完成后数字下降，取消或拒绝审批后不会留下幽灵计数。
/// 独立运行或已脱离的 Work 不参与计数，也不拖住父会话。
pub fn build_background_projection(
    identity: ExecutionIdentity,
    observation: &BackgroundObservation,
) -> BackgroundProjection {
    let can_continue = !observation.main_turn_active;
    if !observation.readable {
        return BackgroundProjection {
            identity,
            observed_at_ms: observation.now_ms,
            last_confirmed_at_ms: observation.last_confirmed_at_ms,
            knowledge: BackgroundKnowledge::Unknown,
            can_continue,
            main_turn_active: observation.main_turn_active,
            keep_in_list: true,
            running: None,
            waiting_approval: None,
            items: Vec::new(),
            workflow_runs: Vec::new(),
            summary: background_summary(
                can_continue,
                BackgroundKnowledge::Unknown,
                0,
                0,
                observation.last_confirmed_at_ms,
            ),
        };
    }

    let mut task_by_agent = BTreeMap::new();
    for task in &observation.tasks {
        if task.completed {
            continue;
        }
        if let Some(owner) = task.owner {
            task_by_agent
                .entry(owner.to_string())
                .or_insert_with(|| task.spec.id.clone());
        }
    }
    let mut seen_agents = BTreeSet::new();
    let mut items = Vec::new();
    for branch in &observation.trees {
        collect_background_items(
            branch,
            0,
            observation,
            &task_by_agent,
            &mut seen_agents,
            &mut items,
        );
    }
    let running = items.iter().filter(|item| !item.needs_approval).count() as u32;
    let waiting = items.iter().filter(|item| item.needs_approval).count() as u32;
    let workflow_runs = observation
        .workflow_runs
        .iter()
        .filter(|run| background_work_visible(run.work_uid.as_deref(), observation))
        .cloned()
        .collect();
    BackgroundProjection {
        identity,
        observed_at_ms: observation.now_ms,
        last_confirmed_at_ms: Some(observation.now_ms),
        knowledge: BackgroundKnowledge::Known,
        can_continue,
        main_turn_active: observation.main_turn_active,
        keep_in_list: observation.main_turn_active || running > 0 || waiting > 0,
        running: Some(running),
        waiting_approval: Some(waiting),
        items,
        workflow_runs,
        summary: background_summary(
            can_continue,
            BackgroundKnowledge::Known,
            running,
            waiting,
            Some(observation.now_ms),
        ),
    }
}

fn background_work_visible(work_uid: Option<&str>, observation: &BackgroundObservation) -> bool {
    match work_uid {
        Some(uid) => {
            observation.visible_work_uids.contains(uid)
                && !observation.detached_work_uids.contains(uid)
        }
        None => observation.include_unscoped_agents,
    }
}

fn collect_background_items(
    branch: &AgentTree,
    depth: u32,
    observation: &BackgroundObservation,
    task_by_agent: &BTreeMap<String, String>,
    seen_agents: &mut BTreeSet<String>,
    items: &mut Vec<BackgroundWorkItem>,
) {
    let agent = &branch.agent;
    let work_uid = agent.work_uid.as_ref().map(|uid| uid.0.as_str());
    if !background_work_visible(work_uid, observation) {
        return;
    }
    let agent_id = agent.agent_id.to_string();
    if !agent.status.is_terminal() && seen_agents.insert(agent_id.clone()) {
        let waiting = agent.needs_approval;
        items.push(BackgroundWorkItem {
            agent_id: agent_id.clone(),
            parent_id: agent.parent_id.map(|id| id.to_string()),
            task_id: task_by_agent.get(&agent_id).cloned(),
            work_uid: work_uid.map(str::to_owned),
            role: agent.role.clone(),
            status: agent.status,
            needs_approval: waiting,
            current_tool: agent.current_tool.clone(),
            elapsed_ms: agent.elapsed_ms,
            depth,
        });
    }
    for child in &branch.children {
        collect_background_items(
            child,
            depth.saturating_add(1),
            observation,
            task_by_agent,
            seen_agents,
            items,
        );
    }
}

fn background_summary(
    can_continue: bool,
    knowledge: BackgroundKnowledge,
    running: u32,
    waiting: u32,
    last_confirmed_at_ms: Option<u64>,
) -> String {
    let mut parts = vec![if can_continue {
        "可继续聊".to_owned()
    } else {
        "主对话进行中".to_owned()
    }];
    match knowledge {
        BackgroundKnowledge::Known => {
            if running > 0 {
                parts.push(format!("{running} 个助手在跑"));
            }
            if waiting > 0 {
                parts.push(format!("{waiting} 个等你确认"));
            }
            if running == 0 && waiting == 0 {
                parts.push("没有后台任务".to_owned());
            }
        }
        BackgroundKnowledge::Unknown => {
            parts.push("后台状态未知".to_owned());
            match last_confirmed_at_ms {
                Some(at) => parts.push(format!("最后确认 {}", format_timestamp_ms(at))),
                None => parts.push("尚未确认".to_owned()),
            }
        }
    }
    parts.join(" · ")
}

fn format_timestamp_ms(ms: u64) -> String {
    let seconds = ms / 1000;
    let days = (seconds / 86_400) as i64;
    let day_seconds = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        day_seconds / 3600,
        (day_seconds % 3600) / 60,
        day_seconds % 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if month <= 2 { year + 1 } else { year },
        month as u32,
        day as u32,
    )
}

#[cfg(test)]
mod tests;
