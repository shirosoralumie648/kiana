//! Resolve Work focus and filter the request transcript.

use super::*;
use crate::work_d0::ledger::WorkLedgerV3;

/// 解析一次请求的作用域（统一检查历史、焦点、所有者与降级策略）。
///
/// - `Applied`：有焦点，且（有账本时）header 存在、owner 匹配、未 detached；
/// - `LegacyChat`：从未出现过 Work/焦点，或用户显式 `legacy on`；
/// - `Degraded`：标记被裁剪/账本不可读/owner 不匹配；只有 `allow_degraded` 才退回
///   完整投影（`focus_applied=false` + `degraded_reason`），否则 typed error；
/// - `WorkFocusRequired`：账本里有用户创建的 Work 但当前无焦点。
pub fn resolve_scope(
    projection: &SessionProjection,
    history: &[SessionEntry],
    input: &WorkScopeInput<'_>,
) -> Result<ScopedProjection, ContextScopeError> {
    resolve_scope_with_current(projection, history, input, None, &[])
}

pub(crate) fn resolve_scope_with_current(
    projection: &SessionProjection,
    history: &[SessionEntry],
    input: &WorkScopeInput<'_>,
    active_uid: Option<&str>,
    current_works: &[WorkLedgerV3],
) -> Result<ScopedProjection, ContextScopeError> {
    let degraded = |reason: String| -> Result<ScopedProjection, ContextScopeError> {
        if !input.allow_degraded {
            return Err(ContextScopeError::ContextScopeUnavailable { reason });
        }
        let mut unscoped = unscoped_projection(projection);
        unscoped.work_id = input.active_work;
        unscoped.status = ScopeStatus::Degraded;
        unscoped.degraded_reason = Some(reason);
        unscoped.marker_found = input.focus_history;
        Ok(unscoped)
    };

    if input.legacy_enabled {
        let mut unscoped = unscoped_projection(projection);
        unscoped.marker_found = input.focus_history;
        return Ok(unscoped);
    }
    if let Some(error) = &input.ledger_error {
        return degraded(format!("work ledger is unreadable: {error}"));
    }
    if let Some(uid) = active_uid.filter(|_| input.active_work.is_none()) {
        let writable = current_works.iter().any(|work| {
            work.work_uid.as_str() == uid && !work.detached && work.owner.0 == input.conversation_id
        });
        if !writable || !input.focus_history {
            return degraded(format!("Work {uid} is unavailable in this conversation"));
        }
        return Ok(scope_projection_with_uid(projection, history, uid));
    }
    let header = |work_id: WorkId| {
        input
            .headers
            .iter()
            .find(|header| header.work_id == work_id)
            .cloned()
    };
    match input.active_work {
        Some(active) => {
            if !input.focus_history {
                return degraded(format!(
                    "focus marker for work {} is missing from the branch history",
                    active.0
                ));
            }
            // 先校验账本 header，再投影：checkpoint 归属需要权威 uid。
            let resolved_header = if input.ledger_present {
                let Some(header) = header(active) else {
                    return degraded(format!(
                        "work {} is not present in this conversation's ledger",
                        active.0
                    ));
                };
                if header.detached {
                    return degraded(format!("work {} is detached", active.0));
                }
                if header.owner_conversation_id != input.conversation_id {
                    return degraded(format!(
                        "work {} is owned by another conversation",
                        active.0
                    ));
                }
                if active_uid.is_some_and(|uid| uid != header.work_uid) {
                    return degraded(format!("work {} has a mismatched focus UID", active.0));
                }
                Some(header)
            } else {
                None
            };
            let work_uid = resolved_header
                .map(|header| header.work_uid)
                .unwrap_or_else(|| {
                    // Focus-only sessions have no ledger UID. Bind their checkpoints to
                    // the conversation as well as the numeric focus to avoid cross-session reuse.
                    format!("focus:{}:{}", input.conversation_id, active.0)
                });
            let mut scoped =
                scope_projection_with_history_for(projection, history, active, Some(&work_uid));
            if !scoped.marker_found {
                return degraded(format!(
                    "focus marker for work {} is missing from the branch history",
                    active.0
                ));
            }
            scoped.work_uid = Some(work_uid);
            scoped.status = ScopeStatus::Applied;
            Ok(scoped)
        }
        None => resolve_unfocused(projection, history, input, current_works),
    }
}

pub(crate) fn scope_projection_with_uid(
    projection: &SessionProjection,
    history: &[SessionEntry],
    uid: &str,
) -> ScopedProjection {
    scope_projection_for_focus(
        projection,
        history,
        Some(FocusIdentity::Uid(uid)),
        Some(uid),
    )
}

fn resolve_unfocused(
    projection: &SessionProjection,
    history: &[SessionEntry],
    input: &WorkScopeInput<'_>,
    current_works: &[WorkLedgerV3],
) -> Result<ScopedProjection, ContextScopeError> {
    if personal_home(history.iter().rev()) {
        let uid = home_checkpoint_uid(input.conversation_id);
        return Ok(scope_projection_for_focus(
            projection,
            history,
            Some(FocusIdentity::Home),
            Some(&uid),
        ));
    }
    if engine_unfocused(history) {
        let uid = unfocused_checkpoint_uid(input.conversation_id);
        return Ok(scope_projection_for_focus(
            projection,
            history,
            None,
            Some(&uid),
        ));
    }
    let has_user_work = input
        .headers
        .iter()
        .any(|header| header.created_by != "delegate" && !header.detached);
    if input.work_enabled || has_user_work || current_works.iter().any(|work| !work.detached) {
        let mut work_ids: Vec<String> = input
            .headers
            .iter()
            .filter(|header| header.created_by != "delegate")
            .map(|header| header.work_id.0.to_string())
            .collect();
        work_ids.extend(
            current_works
                .iter()
                .filter(|work| !work.detached)
                .map(|work| work.work_uid.0.clone()),
        );
        work_ids.sort();
        work_ids.dedup();
        return Err(ContextScopeError::WorkFocusRequired { work_ids });
    }
    let mut unscoped = unscoped_projection(projection);
    unscoped.marker_found = input.focus_history;
    Ok(unscoped)
}

/// 按 `branch` 历史给投影条目归属，过滤掉其它 Work 的片段。
///
/// 即使 focus 标记被压缩裁剪出**投影**，只要它还在
/// 分支历史里，就能按条目 id 恢复归属，不会退回全量。
pub fn scope_projection_with_history(
    projection: &SessionProjection,
    history: &[SessionEntry],
    active: WorkId,
) -> ScopedProjection {
    scope_projection_with_history_for(projection, history, active, None)
}

/// [`scope_projection_with_history`] 的完整形态：带 Work uid 时只应用匹配的 checkpoint。
pub fn scope_projection_with_history_for(
    projection: &SessionProjection,
    history: &[SessionEntry],
    active: WorkId,
    work_uid: Option<&str>,
) -> ScopedProjection {
    scope_projection_for_focus(
        projection,
        history,
        Some(FocusIdentity::Legacy(active)),
        work_uid,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FocusIdentity<'a> {
    Home,
    Legacy(WorkId),
    Uid(&'a str),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryOwner<'a> {
    /// Entry recorded before any focus marker appeared in branch history (shared baseline).
    Baseline,
    /// Entry recorded while a specific Work was focused.
    Work(FocusIdentity<'a>),
    /// Entry recorded after focus was explicitly cleared (Agents / unfocused mode).
    Unfocused,
}

fn history_owners(
    history: &[SessionEntry],
) -> (
    std::collections::HashMap<String, EntryOwner<'_>>,
    bool,
    bool,
) {
    let mut owners = std::collections::HashMap::new();
    let mut current: Option<FocusIdentity<'_>> = None;
    let mut marker_found = false;
    let mut separate_agent_history = false;
    for entry in history {
        if let Some(marker) = focus_work_id(entry) {
            separate_agent_history |= home_marker(entry)
                || matches!(entry,
                SessionEntry::Custom(custom) if custom.data.as_ref()
                    .and_then(|data| data.get("productScope")).and_then(|value| value.as_bool()) == Some(true));
            marker_found = true;
            current = marker
                .map(FocusIdentity::Legacy)
                .or_else(|| focus_work_uid(entry).map(FocusIdentity::Uid))
                .or_else(|| home_marker(entry).then_some(FocusIdentity::Home));
            continue;
        }
        let owner = if !marker_found {
            EntryOwner::Baseline
        } else if let Some(identity) = current {
            EntryOwner::Work(identity)
        } else {
            EntryOwner::Unfocused
        };
        owners.insert(entry.id().to_string(), owner);
    }
    (owners, marker_found, separate_agent_history)
}

fn belongs(
    owner: Option<EntryOwner<'_>>,
    active: Option<FocusIdentity<'_>>,
    separate_agent_history: bool,
) -> bool {
    match (owner, active) {
        (Some(EntryOwner::Baseline), Some(FocusIdentity::Home)) => false,
        (Some(EntryOwner::Baseline), Some(_)) if separate_agent_history => false,
        (Some(EntryOwner::Baseline), _) => true,
        (Some(EntryOwner::Work(identity)), Some(active)) => identity == active,
        (Some(EntryOwner::Unfocused), None) => true,
        _ => false,
    }
}

/// Original branch entries authorized for this scope, including entries covered by a checkpoint.
pub(crate) fn scoped_history(
    history: &[SessionEntry],
    scope: &ScopedProjection,
) -> Vec<SessionEntry> {
    let active = match scope.status {
        ScopeStatus::LegacyChat | ScopeStatus::Degraded => return history.to_vec(),
        ScopeStatus::PersonalHome => Some(FocusIdentity::Home),
        ScopeStatus::Unfocused => None,
        ScopeStatus::Applied => scope
            .work_id
            .map(FocusIdentity::Legacy)
            .or_else(|| scope.work_uid.as_deref().map(FocusIdentity::Uid)),
    };
    let (owners, _, separate) = history_owners(history);
    history
        .iter()
        .filter(|entry| belongs(owners.get(entry.id()).copied(), active, separate))
        .cloned()
        .collect()
}

fn scope_projection_for_focus(
    projection: &SessionProjection,
    history: &[SessionEntry],
    active: Option<FocusIdentity<'_>>,
    work_uid: Option<&str>,
) -> ScopedProjection {
    let (owners, mut marker_found, separate_agent_history) = history_owners(history);
    let legacy_id = active.and_then(|identity| match identity {
        FocusIdentity::Legacy(id) => Some(id),
        FocusIdentity::Uid(_) | FocusIdentity::Home => None,
    });
    let checkpoint = latest_work_checkpoint(
        history,
        legacy_id.unwrap_or(UNFOCUSED_CHECKPOINT_ID),
        work_uid,
    );
    let covered: std::collections::HashSet<&str> = checkpoint
        .as_ref()
        .map(|(_, checkpoint)| {
            checkpoint
                .covered_entry_ids
                .iter()
                .map(String::as_str)
                .collect()
        })
        .unwrap_or_default();
    let mut messages = Vec::new();
    let mut included_entry_ids = Vec::new();
    let mut excluded_entries = 0usize;
    if let Some((checkpoint_id, checkpoint_value)) = &checkpoint {
        messages.push(checkpoint_message(checkpoint_value));
        included_entry_ids.push(checkpoint_id.clone());
    }
    for projected in &projection.entries {
        if focus_work_id(&projected.source_entry).is_some() {
            marker_found = true;
            continue;
        }
        if projected.messages.is_empty() {
            continue;
        }
        let entry_id = projected.source_entry.id().to_string();
        if covered.contains(entry_id.as_str()) {
            excluded_entries = excluded_entries.saturating_add(1);
            continue;
        }
        // checkpoint 已吸收旧压缩摘要，避免与基线重复。
        if checkpoint.is_some() && matches!(&projected.source_entry, SessionEntry::Compaction(_)) {
            excluded_entries = excluded_entries.saturating_add(1);
            continue;
        }
        // The legacy set_active_work API shared a pre-focus baseline. Product
        // navigation assigns that baseline to the original Agent conversation.
        let owner = owners.get(&entry_id).copied();
        let include = belongs(owner, active, separate_agent_history);
        if include {
            messages.extend(projected.messages.iter().cloned());
            included_entry_ids.push(entry_id);
        } else {
            excluded_entries = excluded_entries.saturating_add(1);
        }
    }
    let home = active == Some(FocusIdentity::Home);
    if home {
        remove_home_project_sections(&mut messages);
    }
    ScopedProjection {
        messages,
        included_entry_ids,
        excluded_entries,
        focus_applied: active.is_some() && !home,
        work_id: legacy_id,
        status: match active {
            Some(FocusIdentity::Home) => ScopeStatus::PersonalHome,
            Some(_) => ScopeStatus::Applied,
            None => ScopeStatus::Unfocused,
        },
        work_uid: active.filter(|_| !home).and(work_uid).map(str::to_owned),
        degraded_reason: None,
        marker_found,
    }
}

// Old Home transcripts can carry execution facts even after a newer snapshot
// omits them. Only edit the scoped copy, including during checkpoint replay.
pub(crate) fn remove_home_project_sections(messages: &mut [AgentMessage]) {
    for message in messages {
        if let AgentMessage::Standard(kiana_ai::types::Message::System(system)) = message
            && let Some(sections) = &mut system.sections
        {
            if let Some(Some(cwd)) = sections.get("cwd")
                && !matches!(
                    cwd.as_str(),
                    "<cwd>\nProject PM Home\n</cwd>" | "<cwd>\nPersonal PM Home\n</cwd>"
                )
            {
                sections.shift_remove("cwd");
            }
            for key in [
                "environment",
                "project_environment",
                "project_context",
                "git_status",
                "memory",
                "skills",
            ] {
                sections.shift_remove(key);
            }
        }
    }
}
