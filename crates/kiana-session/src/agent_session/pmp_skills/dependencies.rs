//! Review uses past accepted runs, never a generation from the new endpoint.
use super::*;
use crate::agent_session::pm_tools;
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
    /// 验证时实际生效的思考档位。旧记录没有该字段，反序列化为 None（未知），
    /// 不能猜成任何档位。序列化时省略 None，旧记录的摘要保持不变。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<EffectiveThinking>,
}

/// 会话的思考档位映射到规则验证使用的有效档位。两个名称落到同一有效档位时
/// （例如 Xhigh 与 Max），切到另一个名称不会反复要求复测。
fn effective_thinking(level: ModelThinkingLevel) -> EffectiveThinking {
    match level {
        ModelThinkingLevel::Off => EffectiveThinking::Off,
        ModelThinkingLevel::Minimal => EffectiveThinking::Minimal,
        ModelThinkingLevel::Low => EffectiveThinking::Low,
        ModelThinkingLevel::Medium => EffectiveThinking::Medium,
        ModelThinkingLevel::High => EffectiveThinking::High,
        ModelThinkingLevel::Xhigh | ModelThinkingLevel::Max => EffectiveThinking::Xhigh,
    }
}
/// Some native PM tools are offered lazily, only after opening a
/// Work or receiving an artifact. Hash their registered schema even on
/// the first turn. The active loadout remains authoritative for regular
/// tools such as task, including their absence and any schema changes.
fn tool_catalog(core: &Core) -> BTreeMap<String, String> {
    let registered = lock(&core.tool_registry)
        .values()
        .filter(|t| pm_tools::is_pm_tool(&t.name))
        .cloned()
        .collect::<Vec<_>>();
    registered
        .into_iter()
        .chain(core.agent.tools())
        // This desk-only reference cannot affect a project rule. Keep the
        // pre-guide binding stable for both registered and active tools.
        .filter(|t| t.name != pm_tools::GUIDE)
        .filter(|t| core.trusted_pm_tool(&t.name) && core.is_allowed_tool(&t.name))
        .map(|mut t| {
            // The request applies this schema dynamically, including before the
            // first PM loadout refresh. Hash the same effective declaration.
            core.apply_dynamic_tool_parameters(&mut t);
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
        let thinking = effective_thinking(core.agent.thinking_level());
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
            thinking: Some(thinking),
        })
    }
    /// 除思考档位外的全部依赖都相同。模型、端点、版本、工具表或规则契约
    /// 任一变化都不算仅档位不同，仍走原来的失效复核流程。
    pub fn same_dependencies(&self, other: &Self) -> bool {
        self.provider == other.provider
            && self.endpoint == other.endpoint
            && self.model == other.model
            && self.release == other.release
            && self.detailed == other.detailed
            && self.tools == other.tools
            && self.contract == other.contract
    }
    /// 只有思考档位不同。旧记录（None）与已记录档位也算档位不同，
    /// 但旧记录本身不会被当作任何档位已验证。
    pub fn differs_only_in_thinking(&self, other: &Self) -> bool {
        self.same_dependencies(other) && self.thinking != other.thinking
    }
    /// 当前档位的显示名；旧记录缺档位时返回 None。
    pub fn tier_name(&self) -> Option<&'static str> {
        self.thinking.as_ref().map(|thinking| match thinking {
            EffectiveThinking::Off => "Off",
            EffectiveThinking::Minimal => "Minimal",
            EffectiveThinking::Low => "Low",
            EffectiveThinking::Medium => "Medium",
            EffectiveThinking::High => "High",
            EffectiveThinking::Xhigh => "Xhigh",
        })
    }
    pub fn tier_label(&self) -> String {
        self.tier_name().unwrap_or("未知（未记录）").to_owned()
    }
    /// 已批准版本旁显示的验证档位。旧记录只标未知，不能显示成已验证。
    pub fn verified_label(&self) -> String {
        match self.tier_name() {
            Some(tier) => format!("已在 {tier} 验证"),
            None => "未知档位（未记录）".to_owned(),
        }
    }
    pub fn label(&self) -> String {
        let tier = match self.tier_name() {
            Some(tier) => format!("档位 {tier}"),
            None => "档位未知（未记录）".to_owned(),
        };
        format!(
            "{}/{} · {} · {tier} · 端点 {} · Kiana {} · 工具 {}",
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
            // 仅思考档位不同不算依赖失效：保留原批准记录，由 prepare
            // 为当前档位准备独立复测候选，切回原档位仍可直接使用。
            if v.status == Status::Approved
                && v.binding.detailed == current.detailed
                && v.effective_binding() != current
                && !v.effective_binding().differs_only_in_thinking(current)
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
        // 已记录档位的版本不能跨档复核；旧记录档位未知，也不能当作
        // 当前档位已验证，按依赖冲突退回基线并提出当前档位候选。
        if v.binding.thinking != current.thinking && v.binding.thinking.is_some() {
            return Err("请选择当前档位中待复核的修订。".into());
        }
        let tier_unknown = v.binding.thinking.is_none() || v.binding.thinking != current.thinking;
        let required = v.entry.tool();
        let incompatible = tier_unknown
            || v.effective_binding().tools.get(required) != current.tools.get(required)
            || v.binding.contract != current.contract
            || !v.evaluated();
        if incompatible {
            let mut reason = if tier_unknown {
                "旧记录未保存思考档位，不能当作当前档位已验证。已退回基线，请独立复测。".to_owned()
            } else {
                format!("依赖冲突，检查 {required} 的接口和内置规则。已退回基线。")
            };
            if !tier_unknown
                && current.release != v.effective_binding().release
                && let Some(note) = upgrade_hint(required)
            {
                reason.push_str(&format!(" 升级提示 {note}"));
            }
            v.review = Some(reason.clone());
            v.status = Status::Retired;
            let (entry, origin, plan) = (v.entry, v.origin.clone(), v.retention.clone());
            if self.propose(entry, origin, current, Some(reason.clone()))
                && let Some(mut plan) = plan
            {
                plan.started = false;
                self.versions
                    .last_mut()
                    .expect("proposal creates a version")
                    .retention = Some(plan);
            }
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

#[cfg(test)]
mod tests {
    mod desk;
    use super::*;
    use std::path::Path;

    fn binding(thinking: Option<EffectiveThinking>) -> Binding {
        // 缺 thinking 的旧 JSON 反序列化为 None（未知）。
        let mut binding: Binding = serde_json::from_value(json!({
            "provider": "fixture", "endpoint": "a".repeat(64), "model": "local",
            "release": "test", "detailed": true, "tools": {}, "contract": "b".repeat(64),
        }))
        .unwrap();
        binding.thinking = thinking;
        binding
    }

    fn proof(entry: Entry, i: u64) -> Proof {
        serde_json::from_value(json!({
            "work": format!("w{i}"), "run": format!("run{i}"), "receipt": format!("r{i}"),
            "workspace_revision": "w".repeat(64), "criteria_hash": "h".repeat(64),
            "sequence": i, "status": "ok", "entry": entry, "passed": false,
            "context": {"workUid": format!("w{i}"), "workId": i, "runId": format!("run{i}"),
                "parentSessionId": "parent", "childSessionId": "child", "workdir": "/tmp",
                "workspaceRevision": "w".repeat(64)},
            "signed": {"receipt_id": format!("r{i}"), "session_id": "child", "tool_name": "task_wait",
                "args_sha256": "a".repeat(64), "output_sha256": "b".repeat(64),
                "decision_digest": "c".repeat(64), "timestamp_ms": i, "signer_key_id": "key",
                "signature_hex": "d".repeat(128)},
        })).unwrap()
    }

    fn score(v: &Version) -> Score {
        serde_json::from_value(json!({
            "fixed": 2, "broken": 0, "tasks": 3, "revision": v.revision(),
            "receipts": ["fixture", "fixture", "fixture"],
        }))
        .unwrap()
    }

    fn approved(board: &mut Board, entry: Entry, binding: &Binding) -> u64 {
        let origin = (1..=3).map(|i| proof(entry, i)).collect();
        assert!(board.propose(entry, origin, binding, None));
        let id = board.versions.last().unwrap().id;
        let v = board.edit(id).unwrap();
        v.score = Some(score(v));
        board.approve(id, binding).unwrap();
        id
    }

    #[test]
    fn thinking_names_merge_into_the_same_effective_tier() {
        let t = effective_thinking;
        assert_eq!(t(ModelThinkingLevel::Xhigh), t(ModelThinkingLevel::Max));
        assert_eq!(t(ModelThinkingLevel::Max), EffectiveThinking::Xhigh);
        assert_ne!(t(ModelThinkingLevel::Low), t(ModelThinkingLevel::High));
    }

    #[test]
    fn switching_tiers_keeps_approved_versions_and_proposes_independent_candidates() {
        let low = binding(Some(EffectiveThinking::Low));
        let high = binding(Some(EffectiveThinking::High));
        let xhigh = binding(Some(EffectiveThinking::Xhigh));
        let mut board = Board::default();
        let low_id = approved(&mut board, Entry::Flow, &low);
        // 切到 High：Low 记录保留已批准，当前档位先用内置规则并提出独立候选。
        assert!(board.prepare(&high));
        assert_eq!(board.get(low_id).unwrap().status, Status::Approved);
        assert!(board.best(Entry::Flow, &low).is_some());
        assert!(board.best(Entry::Flow, &high).is_none());
        let id = board.versions.last().unwrap().id;
        let c = board.get(id).unwrap();
        assert_eq!(c.status, Status::Candidate);
        assert_eq!((c.entry, c.origin.len()), (Entry::Flow, 3));
        assert_eq!(c.binding, high);
        assert!(c.review.as_deref().unwrap().starts_with("High 待验证"));
        assert!(!board.prepare(&high)); // 重复准备不会重复提出候选。
        assert_eq!(board.versions.len(), 2);
        // High 独立通过后两档各自生效，切回 Low 仍命中 Low 已批准版本。
        let v = board.edit(id).unwrap();
        v.score = Some(score(v));
        board.approve(id, &high).unwrap();
        assert_eq!(board.best(Entry::Flow, &low).unwrap().id, low_id);
        assert_eq!(board.best(Entry::Flow, &high).unwrap().id, id);
        assert!(!board.prepare(&low) && !board.prepare(&high));
        // Xhigh 与 Max 名称落到同一有效档位，不要求复测。
        let mut same = Board::default();
        approved(&mut same, Entry::Change, &xhigh);
        assert!(!same.prepare(&xhigh));
    }

    #[test]
    fn legacy_unknown_tier_is_not_active_and_can_seed_a_current_tier_candidate() {
        let (legacy, low) = (binding(None), binding(Some(EffectiveThinking::Low)));
        let mut board = Board::default();
        let old = approved(&mut board, Entry::Flow, &legacy);
        assert!(board.best(Entry::Flow, &legacy).is_some());
        assert!(board.best(Entry::Flow, &low).is_none());
        // 旧记录不当作任何档位已验证，保留原批准状态，并为当前档位提出候选。
        assert!(board.prepare(&low));
        assert_eq!(board.get(old).unwrap().status, Status::Approved);
        let c = board.versions.last().unwrap();
        assert_eq!((&c.binding, c.status), (&low, Status::Candidate));
        assert_eq!(c.origin, board.get(old).unwrap().origin);
        assert!(c.review.as_deref().unwrap().starts_with("Low 待验证"));
        // 旧记录遇到模型变化转入待复核后，复核不会猜测档位，而是退回并给出当前档位候选。
        let mut board2 = Board::default();
        let old = approved(&mut board2, Entry::Flow, &legacy);
        let mut changed = legacy.clone();
        changed.model = "other".into();
        assert!(board2.prepare(&changed));
        assert_eq!(board2.get(old).unwrap().status, Status::Review);
        let note = board2
            .replay(old, &changed, Path::new("/nonexistent"))
            .unwrap();
        assert!(note.contains("思考档位"));
        assert_eq!(board2.get(old).unwrap().status, Status::Retired);
        let c = board2.versions.last().unwrap();
        assert_eq!((c.status, &c.binding), (Status::Candidate, &changed));
    }

    #[test]
    fn other_dependency_changes_still_require_review_and_replay_stays_in_the_same_tier() {
        let low = binding(Some(EffectiveThinking::Low));
        let high = binding(Some(EffectiveThinking::High));
        let mut board = Board::default();
        let id = approved(&mut board, Entry::Flow, &low);
        let mut changed_model = low.clone();
        changed_model.model = "other".into();
        assert!(board.prepare(&changed_model));
        assert_eq!(board.get(id).unwrap().status, Status::Review);
        assert!(board.best(Entry::Flow, &changed_model).is_none());
        // 同一档位下模型变化仍走待复核；不同档位不能离线复核。
        let err = board.replay(id, &high, Path::new("/nonexistent"));
        assert!(err.unwrap_err().contains("当前档位"));
        // 工具表变化同样失效。
        let mut board2 = Board::default();
        let id2 = approved(&mut board2, Entry::Flow, &low);
        let mut changed_tools = low.clone();
        changed_tools.tools = BTreeMap::from([("task_wait".into(), "c".repeat(64))]);
        assert!(board2.prepare(&changed_tools));
        assert_eq!(board2.get(id2).unwrap().status, Status::Review);
        assert!(board2.best(Entry::Flow, &changed_tools).is_none());
        // 仅 thinking 不同不会把原批准版本改成待复核。
        let mut board3 = Board::default();
        let id3 = approved(&mut board3, Entry::Flow, &low);
        assert!(board3.prepare(&high));
        assert_eq!(board3.get(id3).unwrap().status, Status::Approved);
    }
}
