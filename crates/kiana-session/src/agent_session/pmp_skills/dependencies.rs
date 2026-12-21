//! Review uses past accepted runs, never a generation from the new endpoint.
use super::*;
use crate::work_d2::{ContextStrategy, EffectiveThinking};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    pub provider: String,
    pub endpoint: String,
    pub model: String,
    pub release: String,
    pub detailed: bool,
    pub tools: BTreeMap<String, String>,
    pub contract: String,
}
/// Some native PM tools are offered lazily, only after opening a
/// Work or receiving an artifact. Hash their registered schema even on
/// the first turn. The active loadout remains authoritative for regular
/// tools such as task, including their absence and any schema changes.
fn tool_catalog(core: &Core) -> BTreeMap<String, String> {
    let pm_tool = super::super::pm_tools::is_pm_tool;
    let registered = lock(&core.tool_registry)
        .values()
        .filter(|t| pm_tool(&t.name))
        .cloned()
        .collect::<Vec<_>>();
    registered
        .into_iter()
        .chain(core.agent.tools())
        .filter(|t| core.trusted_pm_tool(&t.name) && core.is_allowed_tool(&t.name))
        .map(|t| {
            (
                t.name.clone(),
                digest(&json!([t.name, t.parameters, t.output_schema])),
            )
        })
        .collect()
}

impl Binding {
    pub fn current(core: &Core) -> Option<Self> {
        let model = core.current_model()?;
        let thinking = match core.agent.thinking_level() {
            ModelThinkingLevel::Off => EffectiveThinking::Off,
            ModelThinkingLevel::Minimal => EffectiveThinking::Minimal,
            ModelThinkingLevel::Low => EffectiveThinking::Low,
            ModelThinkingLevel::Medium => EffectiveThinking::Medium,
            ModelThinkingLevel::High => EffectiveThinking::High,
            ModelThinkingLevel::Xhigh | ModelThinkingLevel::Max => EffectiveThinking::Xhigh,
        };
        // Profiles with an admitted higher compression tier can consume the
        // concise form. Never infer capability by matching a model name.
        let detailed = !lock(&core.compiler.tier)
            .as_ref()
            .is_some_and(|(tier, choice)| {
                tier.endpoint.0 == format!("{}/{}", model.provider, model.id)
                    && tier.thinking == thinking
                    && tier.admitted.contains(choice)
                    && !matches!(choice, ContextStrategy::C1Masking)
            });
        let tools = tool_catalog(core);
        let contract = digest(&json!(pmp::instructions(&[
            pmp::Skill::TeamCharter,
            pmp::Skill::WorkPackages,
            pmp::Skill::FlowControl,
            pmp::Skill::ChangeControl,
        ])));
        Some(Self {
            endpoint: digest(&json!([model.provider, model.base_url, model.api])),
            provider: model.provider,
            model: model.id,
            release: env!("CARGO_PKG_VERSION").to_owned(),
            tools,
            detailed,
            contract,
        })
    }
    pub fn label(&self) -> String {
        format!(
            "{}/{} · {} · 端点 {} · Kiana {} · 工具 {}",
            self.provider,
            self.model,
            if self.detailed { "详细" } else { "精简" },
            self.endpoint.chars().take(10).collect::<String>(),
            self.release,
            &digest(&json!(self.tools))[..10]
        )
    }
}

impl Board {
    pub fn invalidate(&mut self, current: &Binding) -> bool {
        let mut changed = false;
        for v in &mut self.versions {
            if v.status == Status::Approved
                && v.binding.detailed == current.detailed
                && v.effective_binding() != current
            {
                v.status = Status::Review;
                v.review = Some("模型、端点、版本或工具表发生变化。复核前使用内置规则。".into());
                changed = true;
            }
        }
        changed
    }

    pub fn replay(
        &mut self,
        id: u64,
        current: &Binding,
        agent_dir: &std::path::Path,
    ) -> Result<String, String> {
        let v = self.edit(id)?;
        if v.status != Status::Review || v.binding.detailed != current.detailed {
            return Err("请选择当前档位中待复核的修订。".into());
        }
        let required = v.entry.tool();
        let incompatible = v.effective_binding().tools.get(required) != current.tools.get(required)
            || v.binding.contract != current.contract
            || !v.evaluated();
        if incompatible {
            let mut reason = format!("依赖冲突，检查 {required} 的接口和内置规则。已退回基线。");
            if current.release != v.effective_binding().release
                && let Some(note) = upgrade_hint(required)
            {
                reason.push_str(&format!(" 升级提示 {note}"));
            }
            v.review = Some(reason.clone());
            v.status = Status::Retired;
            let (entry, origin) = (v.entry, v.origin.clone());
            self.propose(entry, origin, current, Some(reason.clone()));
            return Ok(reason);
        }
        if v.successful.is_empty()
            || v.successful
                .iter()
                .any(|p| !p.passed || p.entry != v.entry || !p.authentic(agent_dir))
        {
            return Err("没有可回放的已验收 Run，继续使用基线。".into());
        }
        // Issued proof digests are local. The offline check only replays
        // structural predicates and never executes a historical command.
        if v.confirmation.as_deref() != Some(v.revision().as_str()) {
            return Err("原审批记录与修订不匹配。".into());
        }
        let last = v.successful.last().expect("nonempty checked above");
        let message = format!(
            "离线复核通过，核对了 {} 次验收，最近一条 {}。",
            v.successful.len(),
            last.receipt
        );
        // Preserve the exact score, endpoint and approval bound to the
        // original trial. An offline review grants only the new binding.
        v.reviewed_binding = Some(current.clone());
        v.review = Some(message.clone());
        v.status = Status::Approved;
        Ok(message)
    }
}

// Release notes are a display hint only. Never interpret them as rules.
fn upgrade_hint(tool: &str) -> Option<String> {
    include_str!("../../../../../CHANGELOG.md")
        .lines()
        .find(|line| {
            line.contains(tool)
                && ["接口", "工具", "rename", "tool", "schema"]
                    .iter()
                    .any(|word| line.contains(word))
        })
        .map(|line| line.chars().take(140).collect())
}
