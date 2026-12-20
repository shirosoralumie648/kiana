//! Local PM drafts use the target and its acceptance check. They incur no
//! provider usage, create no worktree and can be freely edited before dispatch.
use super::super::{host_authority::session_authority, native_budget::maximum_request_cost};
use crate::agent_session::AgentSession;

#[derive(Clone, Debug)]
pub struct Candidate {
    pub hypothesis: String,
    pub falsification: String,
    pub approach: String,
}

impl Candidate {
    pub fn field(&self, i: usize) -> &str {
        match i {
            0 => &self.hypothesis,
            1 => &self.falsification,
            _ => &self.approach,
        }
    }
    pub fn update(&mut self, i: usize, value: String) -> Result<(), String> {
        let target = match i {
            0 => &mut self.hypothesis,
            1 => &mut self.falsification,
            _ => &mut self.approach,
        };
        *target = valid_text(&value)?;
        Ok(())
    }
}

fn valid_text(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 1024 || text.chars().any(char::is_control) {
        return Err("请填写 1 到 1024 个字符的单行文本。".into());
    }
    Ok(text.into())
}

#[derive(Clone)]
pub struct Draft {
    pub goal: String,
    pub candidates: Vec<Candidate>,
    pub model: String,
    pub budget: f64,
    pub ceiling: Option<f64>,
    pub per_request: f64,
}

impl Draft {
    pub fn new(session: &AgentSession, goal: &str) -> Result<Self, String> {
        let model = session.model().ok_or("请先用 /model 选择模型。")?;
        let per_request = maximum_request_cost(&model, None)
            .map_err(|e| format!("请核对模型计价和上下文上限。{e}"))?;
        let ceiling = session_authority(session, session.session_id())
            .rules
            .max_budget_usd;
        let budget = ceiling.unwrap_or(5.).min(5.);
        let mut draft = Self {
            goal: valid_text(goal)?,
            model: format!("{}/{}", model.provider, model.id),
            candidates: vec![],
            budget,
            ceiling,
            per_request,
        };
        draft.add()?;
        draft.add()?;
        Ok(draft)
    }

    pub fn add(&mut self) -> Result<(), String> {
        if self.candidates.len() >= 4 {
            return Err("最多比较四个方案。".into());
        }
        let short = self.goal.chars().take(90).collect::<String>();
        let task = self.goal.to_lowercase();
        let performance = [
            "性能",
            "延迟",
            "加速",
            "优化",
            "慢",
            "latency",
            "speed",
            "performance",
        ]
        .iter()
        .any(|key| task.contains(key));
        let defect = [
            "修复", "崩溃", "错误", "异常", "失败", "bug", "fix", "crash",
        ]
        .iter()
        .any(|key| task.contains(key));
        let strategies = if performance {
            [
                (
                    "消除重复工作",
                    "相同输入下耗时或资源消耗没有改善",
                    "先测基线，找出重复调用或分配并在原流程中消除，复测相同负载",
                ),
                (
                    "缩短关键路径",
                    "结果与基线不一致，或尾延迟恶化",
                    "检查阻塞与数据结构，调整工作顺序或算法，对照吞吐、延迟和结果",
                ),
            ]
        } else if defect {
            [
                (
                    "在故障点做最小修复",
                    "原始复现仍失败，或相邻的正常输入退化",
                    "先写失败用例，沿报错路径修正最靠近故障的逻辑，回归验证",
                ),
                (
                    "在上游消除根因",
                    "其他入口还能产生相同坏状态，或旧调用无法兼容",
                    "追踪数据来源和生命周期，从共享约束入手，覆盖另一入口与边界值",
                ),
            ]
        } else {
            [
                (
                    "复用已有实现",
                    "必须破坏现有行为才能达到目标",
                    "定位相近功能，用已有接口实现最小增量，验证成功和失败路径",
                ),
                (
                    "分离独立职责",
                    "无法独立验证，或调用方需要同步改造",
                    "先明确输入输出和兼容性，封装独立实现，再接到真实入口并回归",
                ),
            ]
        };
        let strategies = [
            strategies[0],
            strategies[1],
            (
                "从兼容边界处理",
                "历史数据或旧配置在验证时失效",
                "沿旧版本行为构造兼容性用例，验证新旧路径的切换和恢复",
            ),
            (
                "从异常与恢复路径切入",
                "取消、重试或重复执行带来额外副作用",
                "优先验证失败后的状态，设计可重试的实现并重放故障流程",
            ),
        ];
        for (title, check, approach) in strategies {
            let hypothesis = format!("{title}可以实现「{short}」");
            if !self.candidates.iter().any(|c| c.hypothesis == hypothesis) {
                self.candidates.push(Candidate {
                    hypothesis,
                    falsification: check.into(),
                    approach: approach.into(),
                });
                return Ok(());
            }
        }
        Err("没有可用候选。".into())
    }
    pub fn remove(&mut self, index: usize) -> Result<(), String> {
        if self.candidates.len() <= 2 || index >= self.candidates.len() {
            return Err("至少保留两个方案。".into());
        }
        self.candidates.remove(index);
        Ok(())
    }

    pub fn set_budget(&mut self, amount: f64) -> Result<(), String> {
        if !amount.is_finite() || amount <= 0. || self.ceiling.is_some_and(|limit| amount > limit) {
            return Err("预算必须大于零，且不能超过会话剩余额度。".into());
        }
        self.budget = amount;
        Ok(())
    }

    pub fn quote(&self) -> String {
        let n = self.candidates.len();
        let estimate = if self.per_request == 0. {
            "未提供非零单价，费用无法估算".into()
        } else {
            format!(
                "首轮按满窗口估算 ≤ ${:.4}",
                self.per_request * (n + 1) as f64
            )
        };
        format!(
            "{n} 个候选 + 1 名只读评审  ·  {estimate}  ·  预算上限 ${:.4}",
            self.budget
        )
    }

    pub(super) fn validate(&self, session: &AgentSession) -> Result<(), String> {
        valid_text(&self.goal)?;
        if !(2..=4).contains(&self.candidates.len()) {
            return Err("请提供 2 到 4 个候选。".into());
        }
        let mut names = std::collections::BTreeSet::new();
        for c in &self.candidates {
            for i in 0..3 {
                valid_text(c.field(i))?;
            }
            if !names.insert(c.hypothesis.trim()) {
                return Err("每个候选必须有不同的假设。".into());
            }
        }
        let mut current = Self::new(session, &self.goal)?;
        if self.model != current.model || self.per_request != current.per_request {
            return Err("模型或价格已变化，请重新起草。".into());
        }
        current.set_budget(self.budget)
    }
}
