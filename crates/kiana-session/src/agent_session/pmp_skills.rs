//! Local /work skills operations. No team member receives an approval
//! tool. The only editable material is an entry selected by host code.
use super::{AgentSession, Core, ModelThinkingLevel, lock};
use crate::subagent::{WorkAcceptanceDecision, WorkVerification, work_store::WorkHeader};
use kiana_resources::system_prompt::pmp::{self, Revision};
use serde::{Deserialize, Serialize};
use serde_json::json;

mod board;
mod dependencies;
mod evidence;
mod store;
mod trial;

use board::{Board, Entry, Proof, Score, Status, Version};
use dependencies::Binding;
use store::Repository;

fn digest(value: &serde_json::Value) -> String {
    crate::subagent::result::sha256_json(value)
}

// Shared by live planning and the paired combination diagnostic.
fn planner_rules(mut text: String, active: Vec<(Revision, bool)>) -> String {
    for (revision, detailed) in active {
        let key = revision.skill();
        text = text.replacen(
            &pmp::instructions(&[key]),
            &pmp::instructions_with(&[key], &[(revision, detailed)]),
            1,
        );
    }
    text
}

impl Core {
    // Apply to the request copy only. A rollback must remove the rule
    // even when old system deltas are visible in the same conversation.
    pub(super) fn apply_pm_rules(&self, context: &mut super::AgentContext, model: &super::Model) {
        if !self.is_pm() {
            return;
        }
        let Some(active) = self.active_pm_rules() else {
            return;
        };
        if !self.current_model().is_some_and(|m| {
            m.provider == model.provider
                && m.id == model.id
                && m.base_url == model.base_url
                && m.api == model.api
        }) {
            return;
        }
        for message in &mut context.messages {
            if let super::AgentMessage::Standard(super::Message::System(system)) = message
                && let Some(Some(contract)) = system
                    .sections
                    .as_mut()
                    .and_then(|s| s.get_mut("mode_contract"))
            {
                pmp::apply_pm_rules(contract, &active);
            }
        }
    }
    pub(super) fn active_pm_rules(&self) -> Option<Vec<(Revision, bool)>> {
        if !self.is_pm() {
            return None;
        }
        let repo = Repository::for_core(self);
        if !repo.exists() {
            return None;
        }
        let current = Binding::current(self)?;
        let mut board = repo.read().ok()?;
        if board.prepare(&current) {
            repo.update(|fresh| {
                fresh.prepare(&current);
                Ok(())
            })
            .ok()?;
            board = repo.read().ok()?;
        }
        let rules = board.active(&current);
        (!rules.is_empty()).then_some(rules)
    }
}

impl AgentSession {
    pub(super) fn observe_pmp_acceptance(
        &self,
        header: &WorkHeader,
        decision: &WorkAcceptanceDecision,
        verified: Option<&WorkVerification>,
    ) {
        if let Err(error) = self.record_pmp_verdict(header, decision, verified) {
            self.record_continuity_diagnostic(format!(
                "项目技能记录未更新，验收结果不受影响。{error}"
            ));
        }
    }

    /// Apply only the selected built-in bodies for the planning phase.
    /// No path or arbitrary rule text is accepted by this API.
    pub(crate) fn revise_planner_instructions(&self, text: String) -> String {
        let Some(active) = self.core.active_pm_rules() else {
            return text;
        };
        planner_rules(text, active)
    }

    pub(crate) async fn pmp_skills_command(&self, parts: &[&str]) -> Result<String, String> {
        if !self.core.is_pm() {
            return Err("请先在 Work 中进入项目或 PM 主页。".into());
        }
        let repository = Repository::for_core(&self.core);
        if let ["audit", rest @ ..] = parts {
            let filter = match rest {
                [] => None,
                [id] => Some(
                    id.trim_start_matches('v')
                        .parse()
                        .map_err(|_| "请输入修订编号。")?,
                ),
                _ => return Err("用法 /work skills audit [编号]".into()),
            };
            return trial::report(&repository, filter);
        }
        let mut board = repository.read()?;
        let Some(binding) = Binding::current(&self.core) else {
            return match parts {
                [] | ["list"] => Ok(format!(
                    "项目技能 · 当前使用四项内置管理规则 · {} 个本地修订。选择 PM 模型后可查看适用版本。",
                    board.versions.len()
                )),
                _ => Err("请先选择 PM 模型。".into()),
            };
        };
        if board.prepare(&binding) {
            repository.update(|b| {
                b.prepare(&binding);
                Ok(())
            })?;
            board = repository.read()?;
        }
        match parts {
            [] | ["list"] => return Ok(list(&board, &binding)),
            [action, raw] => {
                let id = raw
                    .trim_start_matches('v')
                    .parse::<u64>()
                    .map_err(|_| "请输入修订编号。")?;
                let version = board.get(id)?;
                if matches!(*action, "eval" | "together" | "approve" | "review")
                    && (version.origin.len() != 3
                        || !version.origin.iter().all(|p| {
                            !p.passed
                                && p.entry == version.entry
                                && p.authentic(&self.core.settings_manager.agent_dir())
                        }))
                {
                    return Err("无法核验原始来源，已保留内置规则。".into());
                }
                match *action {
                    "diff" => return Ok(diff(version)),
                    "together" => return trial::together(self, &board, version, &binding).await,
                    "eval" => {
                        if version.status != Status::Candidate || version.binding != binding {
                            return Err("请在候选对应的模型、工具和思考档位下验证。".into());
                        }
                        let score = trial::evaluate(self, version).await?;
                        if Binding::current(&self.core).as_ref() != Some(&binding) {
                            return Err("评测期间依赖发生变化，本次结果已丢弃。".into());
                        }
                        return repository.update(|b| {
                            let latest = b.edit(id)?;
                            if latest != version {
                                return Err("候选已更改，请重新确认。".into());
                            }
                            let net = score.fixed as i64 - score.broken as i64;
                            let summary = format!(
                                "v{id} · 留出 {} 项 · 修好 {} · 退化 {} · 净变化 {net:+}",
                                score.tasks, score.fixed, score.broken
                            );
                            latest.score = Some(score);
                            Ok(format!(
                                "{} · {}",
                                summary,
                                if latest.evaluated() {
                                    "等待用户批准"
                                } else {
                                    "不可晋升"
                                }
                            ))
                        });
                    }
                    "approve" => {
                        repository.update(|b| {
                            if b.get(id)? != version {
                                return Err("评测结果已变化，请重新确认。".into());
                            }
                            b.approve(id, &binding)
                        })?;
                        return Ok(format!("已批准 v{id}。下一轮采用已验证净改善最大的版本。"));
                    }
                    "rollback" => {
                        repository.update(|b| b.rollback(id))?;
                        return Ok(format!("已回滚 v{id}，将使用上一最佳版本或内置规则。"));
                    }
                    "review" => {
                        return repository.update(|b| {
                            b.replay(id, &binding, &self.core.settings_manager.agent_dir())
                        });
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        Err("用法 /work skills [list | audit [编号] | diff 编号 | eval 编号 | together 编号 | approve 编号 | rollback 编号 | review 编号]".into())
    }
}

fn verification_label(v: &Version) -> String {
    match v.status {
        Status::Approved | Status::Review => v.effective_binding().verified_label(),
        Status::Candidate | Status::Retired => format!("档位 {}", v.binding.tier_label()),
    }
}

fn diff(v: &Version) -> String {
    let skill = v.entry.update().skill();
    let mut rows = vec![
        format!(
            "v{} {} · 规则 1 · {} · {}",
            v.id,
            skill.name(),
            verification_label(v),
            v.binding.label()
        ),
        format!("- {}\n+ {}", skill.rule(), v.rule()),
    ];
    for p in &v.origin {
        rows.push(format!(
            "Work {} · Run {} · 回执 {}",
            p.work, p.run, p.receipt
        ));
    }
    if let Some(s) = &v.score {
        rows.push(format!(
            "留出 {} 项 · 修好 {} · 退化 {}",
            s.tasks, s.fixed, s.broken
        ));
        rows.extend(s.receipts.iter().map(|r| format!("验证回执 {r}")));
    }
    if let Some(note) = &v.review {
        rows.push(note.clone());
    }
    rows.join("\n")
}

fn list(board: &Board, current: &Binding) -> String {
    let mut rows = vec![format!(
        "项目技能 · {} · {} 条已核验记录",
        current.label(),
        board.observations.len()
    )];
    for v in &board.versions {
        let status = match v.status {
            Status::Candidate if v.evaluated() => "待批准",
            Status::Candidate => "候选",
            Status::Approved
                if board
                    .best(v.entry, current)
                    .is_some_and(|active| active.id == v.id) =>
            {
                "生效"
            }
            Status::Approved => "已批准",
            Status::Review => "待复核",
            Status::Retired => "已停用",
        };
        rows.push(format!(
            "v{} {} · {} · {} · {} · {}",
            v.id,
            v.entry.update().skill().name(),
            status,
            verification_label(v),
            v.effective_binding().label(),
            v.review.as_deref().unwrap_or("未复核")
        ));
    }
    for entry in [Entry::Team, Entry::Package, Entry::Flow, Entry::Change] {
        if board.best(entry, current).is_some() {
            continue;
        }
        let Some(source) = board.tier_source(entry, current) else {
            continue;
        };
        let origin = match source.effective_binding().tier_name() {
            Some(tier) => format!("v{} 已在 {tier} 验证", source.id),
            None => format!("v{} 档位未知（未记录）", source.id),
        };
        let candidate = board
            .versions
            .iter()
            .find(|v| v.entry == entry && v.binding == *current && v.status == Status::Candidate);
        let action = match candidate {
            Some(v) => format!("用 /work skills eval {} 在当前档位独立复测", v.id),
            None => "用 /work skills eval <编号> 在当前档位独立复测".to_owned(),
        };
        rows.push(format!(
            "{} 待验证：{origin}，当前先用内置规则。{action}。",
            current.tier_label()
        ));
    }
    if board.versions.is_empty() {
        rows.push("当前使用四项内置管理规则，暂无修订。".into());
    }
    rows.push(
        "/work skills diff|eval|approve|rollback|review <编号> · eval 将调用当前模型进行独立对照\n/work skills audit [编号] · 本机重算每次试验"
            .into(),
    );
    rows.join("\n")
}
