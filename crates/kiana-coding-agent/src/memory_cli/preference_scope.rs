use super::*;

pub(super) fn terminal_scope(
    session: &kiana_session::AgentSession,
    args: &str,
) -> Result<String, String> {
    let mut fields = args.splitn(4, ' ');
    let action = fields.next().unwrap_or_default();
    let scope = match fields.next() {
        Some("project") if session.settings_manager().is_project_trusted() => MemoryScope::Project,
        Some("user") => MemoryScope::User,
        _ => return Err("请选择 user 或受信的 project。".into()),
    };
    let id = fields
        .next()
        .filter(|id| !id.is_empty())
        .ok_or("请提供记忆编号。")?;
    let value = fields.next().unwrap_or_default();
    let admin = session.memory_admin();
    let entry = admin.show(scope, id).map_err(|error| error.to_string())?;
    if action == "scope-check" {
        let Some(rule) = entry.preference_scope else {
            return Ok(format!("{} r{} · 沿用普通召回", entry.name, entry.revision));
        };
        let original = kiana_session_core::work_protocol::sanitize::sanitize_multiline_text(
            &rule.original,
            &[],
        );
        return Ok(format!(
            "{} r{} · 条件判断 {:?}\n用户原话：{original}\n仍需满足原有有效期、来源复核及预算条件。",
            entry.name,
            entry.revision,
            rule.evaluate(value)
        ));
    }
    if session.permission_mode() == Some(kiana_policy::PermissionMode::ReadOnly) {
        return Err("只读模式不能修改偏好范围。".into());
    }
    let applicability = if value == "clear" {
        None
    } else {
        Some(serde_json::from_str(value).map_err(|error| format!("偏好范围 JSON 无效：{error}"))?)
    };
    let entry = admin
        .set_preference_scope(scope, id, entry.revision, applicability)
        .map_err(|error| error.to_string())?;
    session.refresh_memory();
    Ok(format!(
        "{} r{} · 已修订偏好范围。",
        entry.name, entry.revision
    ))
}
