//! Branch-local, append-only overlay. No original message is removed from
//! history. These custom entries never project as a user or tool message.
use super::*;
use crate::work_context::{scope_focus, work_branch_rev};
const TYPE: &str = "kiana.pm.context_edit.v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Scope {
    session: String,
    work_uid: String,
    domain: String,
}

impl Scope {
    pub(super) fn new(binding: &Binding) -> Self {
        // The authority includes the focus marker, owner, active run,
        // permission policy and desk. A new marker cannot inherit an old grant.
        let domain = kiana_json::stringify_native(&serde_json::json!([
            binding.authority,
            binding.workspace,
            binding.epoch,
            binding.contract.revision,
            format!("{:?}", binding.controls)
        ]));
        Self {
            session: binding.session.clone(),
            work_uid: binding.work.0.clone(),
            domain: Digest::from_bytes(domain.as_bytes()).0,
        }
    }

    fn matches(&self, manager: &SessionManager) -> bool {
        let (id, uid, legacy) = scope_focus(work_branch_rev(manager));
        !legacy
            && id.is_some()
            && uid == Some(self.work_uid.as_str())
            && manager.get_session_id() == self.session
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Stage {
    Proposed,
    Applied,
    Undo,
    Restored,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Entry {
    pub scope: Scope,
    pub stage: Stage,
    pub turn: String,
    pub prior: Option<String>,
    pub manager: bool,
    pub limit: usize,
    pub changes: Vec<Change>,
    pub diff: Option<EditDiff>,
    pub usage: Option<ManagerUsage>,
}

impl Entry {
    pub(super) fn active(&self) -> bool {
        matches!(self.stage, Stage::Proposed | Stage::Applied)
    }

    pub(super) fn cleared(scope: Scope, stage: Stage, turn: String, id: String) -> Self {
        Self {
            scope,
            stage,
            turn,
            prior: Some(id),
            manager: false,
            limit: 0,
            changes: vec![],
            diff: None,
            usage: None,
        }
    }

    pub(super) fn view(&self, id: String) -> EditStatus {
        EditStatus {
            entry_id: Some(id),
            manager: self.manager,
            enforced: false,
            diff: self.diff.clone(),
            usage: self.usage.clone(),
            status: match self.stage {
                Stage::Proposed => "pending",
                Stage::Applied => "recorded",
                Stage::Undo => "undo",
                Stage::Restored => "restored",
            }
            .into(),
        }
    }
}

pub(super) struct Head {
    leaf: Option<String>,
    pub turn: String,
    pub current: Option<(String, Entry)>,
}

impl Head {
    pub(super) fn read(core: &Core, scope: &Scope) -> Result<Self, String> {
        core.with_session(|manager| {
            if !scope.matches(manager) {
                return Err("当前会话未持有这个 Work 的写入权限。".into());
            }
            let leaf = manager.get_leaf_id().map(str::to_owned);
            let turn = manager.last_user_entry_id().unwrap_or_default().to_owned();
            let current = work_branch_rev(manager)
                .find_map(|entry| {
                    let SessionEntry::Custom(stored) = entry else {
                        return None;
                    };
                    if stored.custom_type != TYPE {
                        return None;
                    }
                    let data = stored.data.as_ref()?;
                    if data["scope"]["session"] != scope.session
                        || data["scope"]["workUid"] != scope.work_uid
                        || data["scope"]["domain"] != scope.domain
                    {
                        return None;
                    }
                    Some(
                        serde_json::from_value::<Entry>(data.clone())
                            .map(|parsed| (stored.id.clone(), parsed)),
                    )
                })
                .transpose()
                .map_err(|_| "上下文编辑记录损坏。")?;
            Ok(Self {
                leaf,
                turn,
                current,
            })
        })
    }

    pub(super) fn check(&self, core: &Core, binding: &Binding) -> Result<(), String> {
        if core.compile_binding(RequestPurpose::MainTurn).as_ref() != Some(binding)
            || !core.with_session(|m| m.get_leaf_id() == self.leaf.as_deref())
        {
            return Err("整理期间 Work、权限或会话分支发生变化。".into());
        }
        Ok(())
    }

    pub(super) fn append(
        &self,
        core: &Core,
        binding: &Binding,
        entry: &Entry,
    ) -> Result<String, String> {
        self.check(core, binding)?;
        let data = serde_json::to_value(entry).map_err(|_| "无法编码上下文编辑记录。")?;
        let appended = core.with_session_mut(|manager| {
            let id = manager
                .append_custom_if(TYPE, data, |m| {
                    self.leaf.as_deref() == m.get_leaf_id() && entry.scope.matches(m)
                })
                .map_err(|e| e.to_string())?
                .ok_or("会话分支已变化，请重新查看。")?;
            manager
                .get_entry(&id)
                .cloned()
                .ok_or_else(|| "找不到上下文编辑记录。".to_owned())
        })?;
        let id = appended.id().to_owned();
        core.emit(AgentSessionEvent::EntryAppended { entry: appended });
        Ok(id)
    }
}
