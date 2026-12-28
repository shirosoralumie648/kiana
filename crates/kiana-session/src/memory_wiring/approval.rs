//! 记忆写入的交互式确认（记住 / 改一下再记 / 不记）、密钥拦截与撤销（#289）。

use std::sync::Arc;

use kiana_ext_api::types::ExtensionToolContextApi;
use kiana_ext_api::ui::{
    ASK_USER_DECLINED, AskUserPromptAnswer, AskUserPromptOption, AskUserPromptQuestion,
    AskUserRequest, ExtensionUIDialogOptions, PermissionCardChoice, PermissionCardRequest,
    PermissionScopeKind,
};
use kiana_memory::{
    MemoryEntry, MemoryEntryDraft, MemoryError, MemoryResult, MemoryScope, MemoryType, WriteBatch,
    WriteOperation, WriteSource,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{GateResolution, MemoryToolExecute, SessionMemory, UndoItem, lock};

const NO_UI_REASON: &str = "memory write requires interactive approval, but no UI is available; allow this source via memory.writes.autoApproveSources or disable memory.writes.requireApproval";
const SECRET_MESSAGE: &str = "疑似密钥或密码，拒绝保存到记忆；请先移除敏感信息后再试";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum SaveDecision {
    Approved,
    Edited(String),
}

fn draft_has_secret(draft: &MemoryEntryDraft) -> bool {
    crate::memory_intent::contains_secret(&draft.name)
        || crate::memory_intent::contains_secret(&draft.description)
        || crate::memory_intent::contains_secret(&draft.body)
}

pub(super) fn batch_has_secret(batch: &WriteBatch) -> bool {
    batch.operations.iter().any(|op| match op {
        WriteOperation::Add(draft)
        | WriteOperation::Replace { entry: draft, .. }
        | WriteOperation::ReplaceIfUnchanged { entry: draft, .. } => draft_has_secret(draft),
        WriteOperation::Patch { new_text, .. } => crate::memory_intent::contains_secret(new_text),
        WriteOperation::Remove { .. } => false,
    })
}

pub(super) fn secret_error() -> MemoryError {
    MemoryError::InvalidArgument(SECRET_MESSAGE.to_string())
}

pub(super) fn batch_preview(batch: &WriteBatch) -> (String, Option<usize>) {
    for (index, op) in batch.operations.iter().enumerate() {
        match op {
            WriteOperation::Add(draft) => return (draft.body.clone(), Some(index)),
            WriteOperation::Replace { entry, .. }
            | WriteOperation::ReplaceIfUnchanged { entry, .. } => {
                return (entry.body.clone(), Some(index));
            }
            WriteOperation::Patch { new_text, .. } => return (new_text.clone(), Some(index)),
            WriteOperation::Remove { .. } => {}
        }
    }
    ("（删除/移除操作）".to_string(), None)
}

pub(super) fn batch_label(batch: &WriteBatch) -> String {
    let names: Vec<&str> = batch
        .operations
        .iter()
        .map(|op| match op {
            WriteOperation::Add(draft) => draft.name.as_str(),
            WriteOperation::Replace { entry, .. }
            | WriteOperation::ReplaceIfUnchanged { entry, .. } => entry.name.as_str(),
            WriteOperation::Patch { id, .. } | WriteOperation::Remove { id, .. } => id.as_str(),
        })
        .collect();
    names.join("、")
}

fn with_why_and_how(draft: &mut MemoryEntryDraft, body: &str) {
    let mut text = body.to_string();
    if draft.mtype.requires_why_and_how() {
        if !text.contains("Why:") {
            text.push_str("\n\nWhy: 用户确认保存");
        }
        if !text.contains("How to apply:") {
            text.push_str("\nHow to apply: 按此规则执行");
        }
    }
    draft.body = text;
}

pub(super) fn replace_body_at(batch: &mut WriteBatch, index: usize, body: &str) {
    if let Some(op) = batch.operations.get_mut(index) {
        match op {
            WriteOperation::Add(draft) => with_why_and_how(draft, body),
            WriteOperation::Replace { entry, .. }
            | WriteOperation::ReplaceIfUnchanged { entry, .. } => with_why_and_how(entry, body),
            WriteOperation::Patch { new_text, .. } => *new_text = body.to_string(),
            WriteOperation::Remove { .. } => {}
        }
    }
}

fn scope_label(scope: MemoryScope) -> &'static str {
    match scope {
        MemoryScope::Project => "项目记忆（project）",
        MemoryScope::User => "个人记忆（user）",
    }
}

fn dialog_opts(signal: Option<CancellationToken>) -> ExtensionUIDialogOptions {
    ExtensionUIDialogOptions {
        signal,
        timeout: Some(300_000.0),
    }
}

pub(super) fn decision_from_answers(answers: &[AskUserPromptAnswer]) -> Option<SaveDecision> {
    let first = answers.first()?;
    if first.selected_indices.contains(&0) {
        return Some(SaveDecision::Approved);
    }
    if first.selected_indices.contains(&1) {
        let text = first
            .other
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        return Some(SaveDecision::Edited(text.to_string()));
    }
    None
}

fn denied(reason: Option<String>) -> MemoryError {
    MemoryError::PermissionDenied {
        reason: reason.unwrap_or_else(|| "memory approval was cancelled".to_string()),
    }
}

fn build_ask(preview: &str, scope_label: &str) -> AskUserRequest {
    let opt = |label: &str, description: &str| AskUserPromptOption {
        label: label.to_string(),
        description: Some(description.to_string()),
    };
    AskUserRequest {
        questions: vec![AskUserPromptQuestion {
            question: format!("要记入{scope_label}吗？\n内容：{preview}"),
            header: "记忆确认".to_string(),
            options: vec![
                opt("记住", "把上面这条内容保存到记忆"),
                opt("改一下再记", "修改正文后再保存"),
                opt("不记", "不保存这条内容"),
            ],
            multi_select: false,
        }],
        pending: false,
    }
}

impl MemoryToolExecute {
    pub(super) async fn approve_batch(
        &self,
        scope: MemoryScope,
        batch: &mut WriteBatch,
        source: WriteSource,
        ctx: &Arc<dyn ExtensionToolContextApi>,
        signal: Option<CancellationToken>,
    ) -> MemoryResult<()> {
        if batch_has_secret(batch) {
            return Err(secret_error());
        }
        let (request, authorization) = self.memory.write_authorization(scope, batch, source)?;
        match authorization {
            GateResolution::Allowed => return Ok(()),
            GateResolution::Denied { reason } => {
                return Err(MemoryError::PermissionDenied { reason });
            }
            GateResolution::NeedsApproval { .. } => {}
        }
        if !ctx.has_ui() {
            return Err(MemoryError::PermissionDenied {
                reason: NO_UI_REASON.to_string(),
            });
        }
        let (preview, editable) = batch_preview(batch);
        let opts = dialog_opts(signal.clone());
        let ask_ctx = Arc::clone(ctx);
        let scope_text = scope_label(scope).to_string();
        let ask_preview = preview.clone();
        let ask_opts = opts.clone();
        let ask = crate::agent_session::run_on_session_thread(async move {
            ask_ctx
                .ui()
                .ask_user(build_ask(&ask_preview, &scope_text), Some(ask_opts))
                .await
        })
        .await;

        let decision = match ask {
            Some(Ok(answers)) => match decision_from_answers(&answers) {
                Some(SaveDecision::Approved) => SaveDecision::Approved,
                Some(SaveDecision::Edited(prefilled)) => {
                    let initial = if prefilled.trim().is_empty() {
                        preview.clone()
                    } else {
                        prefilled
                    };
                    self.prompt_edit_body(ctx, initial, signal).await?
                }
                None => return Err(denied(None)),
            },
            Some(Err(err)) if err == ASK_USER_DECLINED => return Err(denied(None)),
            _ => {
                let card = self.build_card(
                    scope,
                    source,
                    format!("写入{}：{preview}", scope_label(scope)),
                );
                let choice = Self::fallback_card(ctx, card).await?;
                match choice {
                    Some(PermissionCardChoice::AllowOnce) => SaveDecision::Approved,
                    Some(PermissionCardChoice::AllowAlways(kind)) => {
                        if kind != PermissionScopeKind::Session {
                            kiana_config::logging::log(
                                kiana_config::logging::LogLevel::Warn,
                                "memory",
                                &format!("Limited {kind:?} approval to session"),
                            );
                        }
                        if let Some(gate) = self.memory.scope(scope)?.gate() {
                            gate.record_session_approval(scope, source);
                        }
                        SaveDecision::Approved
                    }
                    Some(PermissionCardChoice::Reject { reason }) => return Err(denied(reason)),
                    None
                    | Some(
                        PermissionCardChoice::AllowSessionPrefix(_)
                        | PermissionCardChoice::AllowReadDirectory,
                    ) => {
                        return Err(MemoryError::PermissionDenied {
                            reason: NO_UI_REASON.to_string(),
                        });
                    }
                }
            }
        };

        match decision {
            SaveDecision::Approved => {
                self.memory.approve_write(&request);
                Ok(())
            }
            SaveDecision::Edited(body) => {
                let index = editable.ok_or_else(|| {
                    MemoryError::InvalidArgument("此删除操作不支持修改正文".to_string())
                })?;
                if body.trim().is_empty() || crate::memory_intent::contains_secret(&body) {
                    return Err(secret_error());
                }
                replace_body_at(batch, index, body.trim());
                let (new_request, gate) = self.memory.write_authorization(scope, batch, source)?;
                if let GateResolution::Denied { reason } = gate {
                    return Err(MemoryError::PermissionDenied { reason });
                }
                self.memory.approve_write(&new_request);
                Ok(())
            }
        }
    }

    async fn prompt_edit_body(
        &self,
        ctx: &Arc<dyn ExtensionToolContextApi>,
        initial: String,
        signal: Option<CancellationToken>,
    ) -> MemoryResult<SaveDecision> {
        let ctx = Arc::clone(ctx);
        let opts = dialog_opts(signal);
        let title = format!(
            "改一下再记（原文：{}）",
            initial.chars().take(400).collect::<String>()
        );
        let prefill = initial.clone();
        let value = crate::agent_session::run_on_session_thread(async move {
            ctx.ui()
                .input(&title, Some(prefill.as_str()), Some(opts))
                .await
        })
        .await
        .flatten();
        Ok(match value {
            Some(text) if !text.trim().is_empty() => SaveDecision::Edited(text.trim().to_string()),
            _ => SaveDecision::Edited(initial),
        })
    }

    fn build_card(
        &self,
        scope: MemoryScope,
        source: WriteSource,
        reason: String,
    ) -> PermissionCardRequest {
        PermissionCardRequest {
            tool_name: "memory".to_string(),
            builtin: true,
            args: json!({
                "scope": scope.as_str(),
                "source": source.as_str(),
            }),
            cwd: self.memory.cwd.clone(),
            decision_reason: reason,
            always_scopes: if self.memory.writes.remember_approval {
                vec![PermissionScopeKind::Session]
            } else {
                Vec::new()
            },
            dangerous: false,
            read_directory: None,
            read_mentioned: false,
        }
    }

    async fn fallback_card(
        ctx: &Arc<dyn ExtensionToolContextApi>,
        card: PermissionCardRequest,
    ) -> MemoryResult<Option<PermissionCardChoice>> {
        let ctx = Arc::clone(ctx);
        let choice = crate::agent_session::run_on_session_thread(async move {
            ctx.ui().permission_card(card).await
        })
        .await
        .flatten();
        Ok(choice)
    }
}

fn draft_of_entry(entry: &MemoryEntry) -> MemoryEntryDraft {
    let mut draft =
        MemoryEntryDraft::new(&entry.name, &entry.description, entry.mtype, &entry.body);
    draft.derived_from = entry.derived_from.clone();
    draft.source_key = entry.source_key.clone();
    draft
}

pub(super) fn capture_undo(
    memory: &SessionMemory,
    scope: MemoryScope,
    batch: &WriteBatch,
) -> Vec<UndoItem> {
    let mut items = Vec::new();
    for op in &batch.operations {
        let target_id = match op {
            WriteOperation::Add(draft) => {
                items.push(UndoItem {
                    scope,
                    id: None,
                    name: draft.name.clone(),
                    previous: None,
                });
                continue;
            }
            WriteOperation::Replace { id, .. }
            | WriteOperation::Remove { id }
            | WriteOperation::Patch { id, .. }
            | WriteOperation::ReplaceIfUnchanged { id, .. } => id.as_str(),
        };
        let previous = memory
            .scope(scope)
            .ok()
            .and_then(|s| s.service.store().read_entry(target_id).ok());
        items.push(UndoItem {
            scope,
            id: Some(target_id.to_string()),
            name: previous
                .as_ref()
                .map(|e| e.name.clone())
                .unwrap_or_else(|| target_id.to_string()),
            previous: previous.map(|e| draft_of_entry(&e)),
        });
    }
    items
}

fn undo_items(items: &[UndoItem], memory: &SessionMemory) -> MemoryResult<usize> {
    let mut restored = 0usize;
    for item in items.iter().rev() {
        let s = memory.scope(item.scope)?;
        match (&item.previous, &item.id) {
            (Some(draft), Some(id)) => {
                s.service.apply(
                    WriteBatch::new().replace(id.clone(), draft.clone()),
                    WriteSource::Approval,
                )?;
                restored += 1;
            }
            (None, _) => {
                let entries = s.service.store().list_entries()?;
                let target = entries
                    .iter()
                    .find(|e| Some(&e.id) == item.id.as_ref() || e.name == item.name);
                if let Some(entry) = target {
                    s.service
                        .apply(WriteBatch::new().remove(&entry.id), WriteSource::Approval)?;
                    restored += 1;
                }
            }
            _ => {}
        }
    }
    Ok(restored)
}

impl SessionMemory {
    /// 宿主识别到用户明说“记住……”后直接保存（用户意图本身即为授权，不再二次弹卡）。
    pub(crate) fn save_explicit(&self, body: &str) -> MemoryResult<String> {
        let body = body.trim();
        if body.is_empty() {
            return Err(MemoryError::InvalidArgument("要记住的内容为空".to_string()));
        }
        if crate::memory_intent::contains_secret(body) {
            return Err(secret_error());
        }
        let prefers_user = ["所有项目", "个人偏好", "跨项目", "user"]
            .iter()
            .any(|hint| body.contains(hint));
        let scope = if prefers_user && self.has_scope(MemoryScope::User) {
            MemoryScope::User
        } else {
            MemoryScope::Project
        };
        if !self.has_scope(scope) {
            return Err(MemoryError::InvalidArgument(format!(
                "{} 范围在当前会话不可用",
                scope.as_str()
            )));
        }
        let name = crate::memory_intent::memory_title(body);
        let existing = self
            .list_entries(scope)?
            .into_iter()
            .find(|e| e.name == name);
        let draft = MemoryEntryDraft::new(name.clone(), name.clone(), MemoryType::User, body);
        draft.validate()?;
        let batch = match existing {
            Some(entry) => WriteBatch::new().replace(&entry.id, draft),
            None => WriteBatch::new().add(draft),
        };
        self.apply(scope, batch, WriteSource::Approval)?;
        Ok(format!(
            "已记住：{body}（{}）。输入 /memory undo 可撤销。",
            scope_label(scope)
        ))
    }

    /// `/memory undo`：撤销最近一次宿主/工具保存，并刷新快照使下一次请求立即生效。
    pub(crate) fn undo_last_save(&self) -> MemoryResult<String> {
        let record = lock(&self.last_saved).take().ok_or_else(|| {
            MemoryError::InvalidArgument("当前会话没有可撤销的记忆保存。".to_string())
        })?;
        undo_items(&record.items, self)?;
        self.reset_recall();
        let _ = self.after_compaction();
        Ok(format!("已撤销上次记忆保存：{}。", record.label))
    }

    /// 最近召回用到的记忆名称（供 `/memory` 首页展示）。
    pub(crate) fn recently_used_names(&self) -> Vec<String> {
        lock(&self.recently_used).clone()
    }
}

#[cfg(test)]
#[path = "approval_tests.rs"]
mod tests;
