//! Explicit native desk access. Never scan for a matching ID in other projects.
//! The indexed path only locates the journal. The current profile, binding,
//! journal owner, contract and receipt must all agree.
use super::*;

pub(super) async fn read(
    session: &AgentSession,
    root: &Path,
    ticket: &Ticket,
) -> Result<(String, WorkHeader, Option<ProjectReply>, Option<String>)> {
    with_project(session, root, ticket, false, |manager, _, owner, work| {
        let reply = saved_reply(manager, &ticket.id);
        let failure = protection::failure(manager, &work, ticket);
        Ok((owner.to_owned(), work, reply, failure))
    })
    .await
}

// Run the final receipt check and desk mutation while the original project
// store is still locked. Never substitute a cached display copy.
pub(super) async fn with_project<T>(
    session: &AgentSession,
    root: &Path,
    ticket: &Ticket,
    require_lock: bool,
    inspect: impl FnOnce(&SessionManager, &Path, &str, WorkHeader) -> Result<T>,
) -> Result<T> {
    if session
        .with_session_manager_mut(|m| desk_root(m))
        .as_deref()
        != Some(root)
    {
        return Err(MISSING.into());
    }
    let path = terminal_location(root, &ticket.project)?;
    let home = crate::workspace_home::directory(root, &path).map_err(error)?;
    if !home.symlink_metadata().map_err(error)?.is_dir() || binding(&path)? != ticket.binding {
        return Err(MISSING.into());
    }
    let id = private_bytes(&home.join("session-id"), 256).map_err(error)?;
    let owner = std::str::from_utf8(&id).map_err(error)?.trim_end();
    if !valid_offer(owner) {
        return Err(MISSING.into());
    }
    let journal = home.join("session.jsonl");
    let check = || -> Result<()> {
        drop(private_reader(&journal, u64::MAX).map_err(error)?);
        if private_bytes(&home.join("session-id"), 256).map_err(error)? != id
            || terminal_location(root, &ticket.project)? != path
            || binding(&path)? != ticket.binding
        {
            return Err(MISSING.into());
        }
        Ok(())
    };
    check()?;
    let base = session.durable_work_store().ok_or(MISSING)?;
    let journal_owner = owner.to_owned();
    let snapshot = tokio::task::spawn_blocking(move || {
        crate::work_ops::offline_snapshot(&base, &journal_owner)
    })
    .await
    .map_err(error)?
    .map_err(error)?;
    if require_lock && !snapshot.locked() {
        return Err(MISSING.into());
    }
    let manager = SessionManager::open_read_only(journal.to_str().ok_or(MISSING)?, None, None)
        .map_err(error)?;
    if manager.get_session_id() != owner || Path::new(manager.get_cwd()) != path
        || session_root(&manager).as_deref() != Some(root)
        // WorkspaceHome seeds a stable session id, never a named instance.
        || manager.get_header_json().get("workStorageId").is_some()
    {
        return Err(MISSING.into());
    }
    let receipt = ticket.receipt.as_ref().ok_or(MISSING)?;
    let copy = snapshot.store();
    let work = Box::pin(WorkEngineRecord::read_all(&copy, owner))
        .await
        .map_err(error)?
        .into_iter()
        .filter(|row| !require_lock || confirmation::same_submission(row))
        .find_map(|row| projected(&row, owner, receipt))
        .ok_or(MISSING)?;
    check()?;
    inspect(&manager, &path, owner, work)
}
