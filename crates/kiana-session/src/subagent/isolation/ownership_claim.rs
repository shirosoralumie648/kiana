//! Serializes workspace reclamation with ownership changes.

use std::fs::File;
use std::io;
use std::path::Path;

use super::{
    IsolatedWorkspace, IsolationError, current_process_start_token, load_ownership_record,
    ownership_record_path, reject_symlink, workspace_ownership_candidates, write_ownership_record,
};
use crate::durable_store::try_lock_directory;

pub(super) fn try_lock_ownership(state_dir: &Path) -> Result<Option<File>, IsolationError> {
    if let Some(parent) = state_dir.parent() {
        reject_symlink(parent)?;
    }
    reject_symlink(state_dir)?;
    let directory = state_dir.join("ownership");
    reject_symlink(&directory)?;
    try_lock_directory(&directory).map_err(Into::into)
}

impl IsolatedWorkspace {
    pub(crate) fn claim(&self) -> Result<(), IsolationError> {
        claim_record(&self.ownership.record_path(), &self.ownership.state_dir).map(|_| ())
    }
}

/// 认领已有隔离工作区，刷新进程身份。非隔离路径或已由本进程持有时返回 `false`。
pub fn claim_workspace_ownership(workspace: &Path) -> Result<bool, IsolationError> {
    let Some((state_dir, id)) = workspace_ownership_candidates(workspace)
        .into_iter()
        .find(|(state_dir, id)| ownership_record_path(state_dir, id).is_file())
    else {
        return Ok(false);
    };
    claim_record(&ownership_record_path(&state_dir, &id), &state_dir)
}

fn claim_record(path: &Path, state_dir: &Path) -> Result<bool, IsolationError> {
    let _lock = try_lock_ownership(state_dir)?.ok_or_else(|| {
        io::Error::new(io::ErrorKind::WouldBlock, "workspace ownership is locked")
    })?;
    let mut ownership = load_ownership_record(path, state_dir)?;
    let pid = Some(std::process::id());
    let token = current_process_start_token();
    if ownership.pid == pid && ownership.process_start_token == token {
        return Ok(false);
    }
    if ownership.pid != pid && ownership.owner_is_alive() {
        return Err(
            io::Error::new(io::ErrorKind::WouldBlock, "workspace owner is still live").into(),
        );
    }
    ownership.pid = pid;
    ownership.process_start_token = token;
    write_ownership_record(&ownership)?;
    Ok(true)
}
